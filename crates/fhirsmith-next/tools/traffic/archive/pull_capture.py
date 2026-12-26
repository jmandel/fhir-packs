#!/usr/bin/env python3
"""
Read-only incremental puller for tx.fhir.org nginx capture snapshots.

Pulls rotating capture JSONL segments, body index segments, deduplicated
gzipped request bodies, rotated nginx logs, FHIRsmith daily server logs,
event-loop stall dumps, systemd journals, and optional static config files
from a production VM into a local owner-only snapshot directory (`umask 077`).

Design guarantees:
- Strictly read-only on the remote VM (`stat`, `head`, `tail`, `gzip`, `tar`,
  `journalctl` only — never modifies, truncates, signals, or restarts anything).
- Pins exact remote byte sizes via `stat` before streaming slices.
- Deduplicates unchanged immutable segments, stall dumps, rotated logs, and
  body blobs via same-filesystem hardlinks when `--prev-snapshot` is given.
- Verifies 128 KiB byte-for-byte overlap on incrementally extended files and
  transparently falls back to a full fetch if a live log rotated across midnight.
- Decompresses and verifies exact byte length + SHA-256 on every newly fetched
  request body blob before writing it locally.
"""

from __future__ import annotations

import argparse
from datetime import date, datetime, timedelta, timezone
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tarfile

try:
    import orjson
except ImportError:
    orjson = None  # type: ignore[assignment]

SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
SEG_NUM_RE = re.compile(r"(\d{8})$")
DATE_RE = re.compile(r"(\d{4}-\d{2}-\d{2})")
OVERLAP_BYTES = 131_072


class OverlapMismatchError(RuntimeError):
    """Raised when a live file rotated or changed before the previous snapshot EOF."""


def _loads(raw: bytes | str) -> dict:
    if orjson is not None:
        return orjson.loads(raw)
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8")
    return json.loads(raw)


class RemoteRunner:
    """Thin wrapper around SSH command execution."""

    def __init__(
        self,
        *,
        ssh_cmd: list[str] | None,
        ssh_host: str | None,
        ssh_opts: list[str],
        use_sudo: bool,
    ) -> None:
        self.use_sudo = use_sudo
        if ssh_cmd:
            self.base_cmd = list(ssh_cmd)
        elif ssh_host:
            self.base_cmd = [
                "ssh",
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=12",
                *ssh_opts,
                ssh_host,
                "--",
            ]
        else:
            raise ValueError("Either --ssh-cmd or --ssh-host must be provided")

    def _wrap_remote_sh(self, sh_script: str) -> str:
        quoted = shlex.quote(sh_script)
        if self.use_sudo:
            return f"sudo -n sh -c {quoted}"
        return f"sh -c {quoted}"

    def run_sh(self, sh_script: str) -> bytes:
        cmd = [*self.base_cmd, self._wrap_remote_sh(sh_script)]
        return subprocess.check_output(cmd)

    def run_raw(self, remote_cmd: str) -> bytes:
        if self.use_sudo:
            remote_cmd = f"sudo -n {remote_cmd}"
        cmd = [*self.base_cmd, remote_cmd]
        return subprocess.check_output(cmd)

    def popen_sh_gzip(self, sh_script: str) -> subprocess.Popen[bytes]:
        remote_cmd = f"{self._wrap_remote_sh(sh_script)} | gzip -1"
        return subprocess.Popen(
            [*self.base_cmd, remote_cmd],
            stdout=subprocess.PIPE,
        )

    def popen_raw(
        self, remote_cmd: str, *, stdin=None, stdout=subprocess.PIPE
    ) -> subprocess.Popen[bytes]:
        if self.use_sudo:
            remote_cmd = f"sudo -n {remote_cmd}"
        return subprocess.Popen(
            [*self.base_cmd, remote_cmd],
            stdin=stdin,
            stdout=stdout,
        )


def parse_utc_date(spec: str) -> date:
    m = DATE_RE.search(spec.strip())
    if not m:
        raise ValueError(f"Could not parse YYYY-MM-DD date from {spec!r}")
    return date.fromisoformat(m.group(1))


def normalize_journal_since(spec: str) -> str:
    s = spec.strip()
    if re.fullmatch(r"\d{4}-\d{2}-\d{2}", s):
        return f"{s} 00:00:00 UTC"
    if s.endswith("Z") and "T" in s:
        dt = datetime.fromisoformat(s.replace("Z", "+00:00")).astimezone(timezone.utc)
        return dt.strftime("%Y-%m-%d %H:%M:%S UTC")
    return s


def date_range_inclusive(start: date, end: date) -> list[str]:
    if end < start:
        start, end = end, start
    out: list[str] = []
    cur = start
    while cur <= end:
        out.append(cur.isoformat())
        cur += timedelta(days=1)
    return out


def remote_stat_patterns(runner: RemoteRunner, patterns: list[str]) -> dict[str, int]:
    """Safely `stat -c '%s %n'` a list of shell glob patterns on the VM."""
    # Note: patterns intentionally contain unquoted globs (`*`) with quoted prefixes.
    loop_items = " ".join(patterns)
    script = f'for p in {loop_items}; do [ -f "$p" ] && stat -c "%s %n" "$p"; done'
    data = runner.run_sh(script).decode("utf-8", errors="replace")
    sizes: dict[str, int] = {}
    for line in data.splitlines():
        line = line.strip()
        if not line:
            continue
        size_s, path = line.split(" ", 1)
        sizes[path] = int(size_s)
    return sizes


def seg_num_of(path: Path) -> int | None:
    m = SEG_NUM_RE.search(path.stem)
    return int(m.group(1)) if m else None


def map_remote_to_local(
    remote_path: str,
    *,
    capture_dir: str,
    nginx_log_dir: str,
) -> Path:
    p = Path(remote_path)
    cap_prefix = capture_dir.rstrip("/") + "/"
    nginx_prefix = nginx_log_dir.rstrip("/") + "/"
    if remote_path.startswith(cap_prefix):
        return Path("capture") / p.name
    if remote_path.startswith(nginx_prefix):
        return Path("nginx") / p.name
    return Path("fhirsmith") / p.name


def stream_files(
    runner: RemoteRunner,
    jobs: list[tuple[str, int, int, Path, Path | None, bool]],
) -> list[tuple[str, int, Path, bool]]:
    """
    Stream `(remote_path, remote_size, offset, dest_path, prev_path, trim_partial_line)`
    in a single gzipped SSH pipeline.

    Returns a list of rotated live-log jobs `(remote_path, remote_size, dest_path, trim_partial_line)`
    whose overlap check failed and should be retried from offset 0.
    """
    if not jobs:
        return []

    cmds = [
        f"head -c {n} {shlex.quote(rpath)} | tail -c +{offset + 1}"
        for rpath, n, offset, _dst, _prev, _trim in jobs
    ]
    sh_script = "; ".join(cmds)
    proc = runner.popen_sh_gzip(sh_script)
    assert proc.stdout is not None

    retry_full: list[tuple[str, int, Path, bool]] = []
    try:
        with gzip.GzipFile(fileobj=proc.stdout) as stream:
            for rpath, n, offset, dst, prev, trim_partial in jobs:
                expected = n - offset
                chunks: list[bytes] = []
                remaining = expected
                while remaining > 0:
                    chunk = stream.read(min(remaining, 1024 * 1024))
                    if not chunk:
                        raise RuntimeError(
                            f"Truncated stream for {rpath}: expected {expected} bytes, "
                            f"short by {remaining} bytes"
                        )
                    chunks.append(chunk)
                    remaining -= len(chunk)
                payload = b"".join(chunks)

                if offset > 0:
                    assert prev is not None
                    with prev.open("rb") as h:
                        h.seek(offset)
                        orig_tail = h.read()
                    if not payload.startswith(orig_tail):
                        # Immutable capture segments must never silently rotate.
                        if dst.parent.name == "capture":
                            raise OverlapMismatchError(
                                f"Overlap verification failed on capture file {rpath} "
                                f"(offset={offset}, prev={prev})"
                            )
                        print(
                            f"[pull] Detected rotation on {rpath}; scheduling full fetch from offset 0",
                            flush=True,
                        )
                        retry_full.append((rpath, n, dst, trim_partial))
                        continue
                    payload = payload[len(orig_tail) :]

                if trim_partial and payload and not payload.endswith(b"\n"):
                    cut = payload.rfind(b"\n")
                    payload = payload[: cut + 1] if cut != -1 else b""

                tmp = dst.with_name(dst.name + ".part")
                with tmp.open("wb") as out:
                    if offset > 0:
                        assert prev is not None
                        with prev.open("rb") as h:
                            shutil.copyfileobj(h, out, length=1024 * 1024)
                    out.write(payload)
                tmp.replace(dst)

            trailing = stream.read()
            if trailing:
                raise RuntimeError(
                    f"Unexpected {len(trailing)} trailing bytes after gzip stream"
                )
    finally:
        rc = proc.wait()
    if rc != 0:
        raise RuntimeError(f"Remote file stream exited with status {rc}")
    return retry_full


def detect_capture_date_span(cap_dir: Path) -> tuple[date, date] | None:
    segs = sorted(cap_dir.glob("capture-*.jsonl"))
    if not segs:
        return None

    first_msec: float | None = None
    with segs[0].open("rb") as f:
        for line in f:
            if line.strip():
                first_msec = float(_loads(line)["msec"])
                break

    last_msec: float | None = None
    with segs[-1].open("rb") as f:
        for line in f:
            if line.strip():
                last_msec = float(_loads(line)["msec"])

    if first_msec is None or last_msec is None:
        return None
    d1 = datetime.fromtimestamp(first_msec, tz=timezone.utc).date()
    d2 = datetime.fromtimestamp(last_msec, tz=timezone.utc).date()
    return (d1, d2)


def sync_file_group(
    runner: RemoteRunner,
    sizes: dict[str, int],
    *,
    out_dir: Path,
    prev_snapshot: Path | None,
    capture_dir: str,
    nginx_log_dir: str,
    prev_last_seg: int | None,
) -> tuple[int, int]:
    """Sync a dict of `{remote_path: remote_size}`. Returns `(linked_count, fetched_count)`."""
    linked = 0
    jobs: list[tuple[str, int, int, Path, Path | None, bool]] = []

    for rpath, rsize in sorted(sizes.items()):
        rel = map_remote_to_local(
            rpath, capture_dir=capture_dir, nginx_log_dir=nginx_log_dir
        )
        dst = out_dir / rel
        if dst.exists():
            continue

        prev = (prev_snapshot / rel) if prev_snapshot is not None else None
        is_cap = rel.parts[0] == "capture"
        is_seg = is_cap and (
            dst.name.startswith("capture-") or dst.name.startswith("bodies-index-")
        )
        is_log = (
            dst.suffix in (".log", ".jsonl") or ".log." in dst.name
        ) and dst.suffix != ".gz"

        if prev is not None and prev.exists():
            prev_size = prev.stat().st_size
            seg_num = seg_num_of(dst) if is_seg else None

            # 1. Immutable closed capture segments before the prior snapshot's last segment
            if is_seg and prev_last_seg is not None and seg_num is not None and seg_num < prev_last_seg:
                if prev_size != rsize:
                    raise RuntimeError(
                        f"Closed capture segment size changed for {rpath}: "
                        f"prev={prev_size}, remote={rsize}"
                    )
                os.link(prev, dst)
                linked += 1
                continue

            # 2. Exact-size unchanged files (stalls, deadline, closed, rotated logs, idle logs)
            if prev_size == rsize and not is_seg:
                os.link(prev, dst)
                linked += 1
                continue

            # 3. Grown file -> incremental overlap fetch if remote_size >= prev_size
            if rsize >= prev_size and prev_size > 0:
                offset = max(0, prev_size - OVERLAP_BYTES)
                jobs.append((rpath, rsize, offset, dst, prev, is_log))
                continue

        # Full fetch from offset 0
        jobs.append((rpath, rsize, 0, dst, None, is_log))

    fetched = 0
    if jobs:
        retries = stream_files(runner, jobs)
        fetched += len(jobs) - len(retries)
        if retries:
            retry_jobs = [
                (rpath, rsize, 0, dst, None, trim_partial)
                for rpath, rsize, dst, trim_partial in retries
            ]
            second = stream_files(runner, retry_jobs)
            if second:
                raise RuntimeError(f"Retry failed for {len(second)} files")
            fetched += len(retry_jobs)

    return linked, fetched


def sync_bodies(
    runner: RemoteRunner,
    *,
    out_dir: Path,
    prev_snapshot: Path | None,
    capture_dir: str,
) -> dict[str, int]:
    cap_dir = out_dir / "capture"
    bodies_dir = cap_dir / "bodies"
    bodies_dir.mkdir(parents=True, exist_ok=True)

    hashes: dict[str, int] = {}
    seen_ids: set[str] = set()
    for idx_file in sorted(cap_dir.glob("bodies-index-*.jsonl")):
        with idx_file.open("rb") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = _loads(line)
                sha = rec["body_sha256"]
                if not SHA256_RE.fullmatch(sha):
                    raise ValueError(f"Invalid body_sha256 {sha!r} in {idx_file.name}")
                bbytes = int(rec["body_bytes"])
                prev_bytes = hashes.setdefault(sha, bbytes)
                if prev_bytes != bbytes:
                    raise ValueError(
                        f"Conflicting body_bytes for {sha}: {prev_bytes} vs {bbytes}"
                    )
                rid = rec["request_id"]
                if rid in seen_ids:
                    raise ValueError(f"Duplicate request_id {rid} in {idx_file.name}")
                seen_ids.add(rid)

    prev_bodies_dir = (
        (prev_snapshot / "capture" / "bodies") if prev_snapshot is not None else None
    )
    existing_prev: set[str] = set()
    if prev_bodies_dir is not None and prev_bodies_dir.is_dir():
        existing_prev = {
            e.name[:-3] for e in os.scandir(prev_bodies_dir) if e.name.endswith(".gz")
        }

    missing_from_prev = set(hashes) - existing_prev
    todo = {h for h in missing_from_prev if not (bodies_dir / f"{h}.gz").exists()}
    print(
        f"[bodies] {len(seen_ids):,} index entries, {len(hashes):,} unique hashes, "
        f"{len(todo):,} to fetch ({len(hashes) - len(missing_from_prev):,} reusable from prev)",
        flush=True,
    )

    fetched_count = 0
    if todo:
        needed_path = out_dir / "needed.txt"
        needed_path.write_text(
            "".join(f"{h}.gz\n" for h in sorted(todo)), encoding="utf-8"
        )
        remote_bodies = shlex.quote(f"{capture_dir.rstrip('/')}/bodies")
        with needed_path.open("rb") as src_list:
            proc = runner.popen_raw(
                f"tar -C {remote_bodies} -cf - -T -",
                stdin=src_list,
                stdout=subprocess.PIPE,
            )
            assert proc.stdout is not None
            with tarfile.open(fileobj=proc.stdout, mode="r|", bufsize=1024 * 1024) as tf:
                for member in tf:
                    h = member.name[:-3]
                    if not member.isfile() or member.name != f"{h}.gz" or h not in todo:
                        raise RuntimeError(f"Unexpected tar member {member.name!r}")
                    extracted = tf.extractfile(member)
                    assert extracted is not None
                    data = extracted.read()
                    plain = gzip.decompress(data)
                    if len(plain) != hashes[h]:
                        raise ValueError(
                            f"Length mismatch for {h}: got {len(plain)}, expected {hashes[h]}"
                        )
                    actual_sha = hashlib.sha256(plain).hexdigest()
                    if actual_sha != h:
                        raise ValueError(
                            f"SHA-256 mismatch for {h}: got {actual_sha}"
                        )
                    tmp = bodies_dir / f"{h}.gz.part"
                    tmp.write_bytes(data)
                    tmp.replace(bodies_dir / f"{h}.gz")
                    todo.remove(h)
                    fetched_count += 1
                    if fetched_count % 10_000 == 0:
                        print(
                            f"[bodies]   verified {fetched_count:,} new blobs...",
                            flush=True,
                        )
            while proc.stdout.read(65536):
                pass
            rc = proc.wait()
            if rc != 0:
                raise RuntimeError(f"Remote tar stream exited with status {rc}")
            if todo:
                raise RuntimeError(f"{len(todo)} requested body blobs were not returned")
        print(f"[bodies] Verified {fetched_count:,} newly fetched body blobs", flush=True)

    linked_count = 0
    if prev_bodies_dir is not None and prev_bodies_dir.is_dir():
        # Sort by inode for sequential HDD locality when linking tens of thousands of files.
        entries = sorted(
            (e for e in os.scandir(prev_bodies_dir) if e.name.endswith(".gz")),
            key=lambda e: e.inode(),
        )
        for e in entries:
            if e.name[:-3] in hashes:
                dst = bodies_dir / e.name
                try:
                    os.link(e.path, dst)
                    linked_count += 1
                except FileExistsError:
                    if not os.path.samefile(e.path, dst):
                        raise

    present = {name for name in os.listdir(bodies_dir) if not name.endswith(".part")}
    expected = {f"{h}.gz" for h in hashes}
    if present != expected:
        missing = len(expected - present)
        extra = len(present - expected)
        raise RuntimeError(
            f"Body directory mismatch: {missing} missing, {extra} unexpected files"
        )

    print(
        f"[bodies] Complete: {len(expected):,} blobs ({linked_count:,} hardlinked, "
        f"{fetched_count:,} fetched)",
        flush=True,
    )
    return {
        "index_entries": len(seen_ids),
        "unique_hashes": len(hashes),
        "fetched": fetched_count,
        "hardlinked": linked_count,
    }


def sync_configs(
    runner: RemoteRunner,
    *,
    out_dir: Path,
    prev_snapshot: Path | None,
    config_paths: list[str],
) -> None:
    cfg_dir = out_dir / "config"
    cfg_dir.mkdir(parents=True, exist_ok=True)

    if prev_snapshot is not None and (prev_snapshot / "config").is_dir():
        for p in sorted((prev_snapshot / "config").iterdir()):
            if p.name.startswith("journal-"):
                continue
            dst = cfg_dir / p.name
            if not dst.exists() and not dst.is_symlink():
                dst.symlink_to(p.resolve() if p.is_symlink() else p)

    for remote_cfg in config_paths:
        rp = remote_cfg.rstrip("/")
        parent = str(Path(rp).parent)
        name = Path(rp).name
        dst = cfg_dir / name
        if dst.exists() or dst.is_symlink():
            continue
        proc = runner.popen_raw(
            f"tar -C {shlex.quote(parent)} -cf - {shlex.quote(name)}",
            stdout=subprocess.PIPE,
        )
        assert proc.stdout is not None
        with tarfile.open(fileobj=proc.stdout, mode="r|") as tf:
            tf.extractall(path=cfg_dir, filter="data")
        rc = proc.wait()
        if rc != 0:
            raise RuntimeError(f"Failed pulling config path {remote_cfg} (rc={rc})")
        print(f"[config] Pulled {remote_cfg} -> {dst}", flush=True)


def verify_snapshot(out_dir: Path, *, check_bodies: bool) -> dict[str, int]:
    cap_dir = out_dir / "capture"
    cap_files = sorted(cap_dir.glob("capture-*.jsonl"))
    idx_files = sorted(cap_dir.glob("bodies-index-*.jsonl"))

    idx_map: dict[str, tuple[str, int]] = {}
    for p in idx_files:
        with p.open("rb") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = _loads(line)
                rid = rec["request_id"]
                if rid in idx_map:
                    raise RuntimeError(f"Duplicate request_id {rid} in {p.name}")
                idx_map[rid] = (rec["body_sha256"], int(rec["body_bytes"]))

    req_ids: set[str] = set()
    body_refs = 0
    unindexed = 0
    for p in cap_files:
        with p.open("rb") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = _loads(line)
                rid = rec["request_id"]
                if rid in req_ids:
                    raise RuntimeError(f"Duplicate request_id {rid} in {p.name}")
                req_ids.add(rid)
                if rec.get("request_body_file") is not None:
                    body_refs += 1
                    if rid not in idx_map:
                        unindexed += 1

    orphan_idx = len(set(idx_map) - req_ids)
    if unindexed != 0:
        raise RuntimeError(f"Found {unindexed} capture rows with unindexed request_body_file")
    if orphan_idx != 0:
        raise RuntimeError(f"Found {orphan_idx} orphan bodies-index rows not in capture")

    unique_shas = {sha for sha, _ in idx_map.values()}
    if check_bodies:
        bodies_dir = cap_dir / "bodies"
        present = {e.name[:-3] for e in os.scandir(bodies_dir) if e.name.endswith(".gz")}
        if present != unique_shas:
            raise RuntimeError(
                f"Bodies mismatch: missing={len(unique_shas - present)}, "
                f"extra={len(present - unique_shas)}"
            )

    # Cross-check capture request_ids against nginx/access.log* if present
    nginx_matched = 0
    nginx_logs = sorted((out_dir / "nginx").glob("access.log*"))
    if nginx_logs:
        matched_ids: set[str] = set()
        for acc in nginx_logs:
            if not acc.is_file():
                continue
            with acc.open("rb") as f:
                for line in f:
                    parts = line.rsplit(b" ", 4)
                    if len(parts) == 5:
                        rid = parts[1].decode("utf-8", errors="replace")
                        if rid in req_ids:
                            matched_ids.add(rid)
        nginx_matched = len(matched_ids)

    print(
        f"[verify] PASS: {len(cap_files)} segments, {len(req_ids):,} unique requests, "
        f"{body_refs:,} indexed bodies ({len(unique_shas):,} unique hashes), "
        f"0 orphan index rows, 0 unindexed bodies"
        + (
            f", {nginx_matched:,}/{len(req_ids):,} ({100.0 * nginx_matched / max(1, len(req_ids)):.2f}%) in nginx access.log*"
            if nginx_logs
            else ""
        ),
        flush=True,
    )
    return {
        "segments": len(cap_files),
        "requests": len(req_ids),
        "indexed_bodies": body_refs,
        "unique_body_hashes": len(unique_shas),
        "nginx_matched": nginx_matched,
    }


def main() -> int:
    os.umask(0o077)

    ap = argparse.ArgumentParser(
        description="Read-only incremental VM puller for tx.fhir.org traffic captures."
    )
    transport = ap.add_mutually_exclusive_group(required=True)
    transport.add_argument(
        "--ssh-cmd",
        help="Path to executable SSH wrapper script (or command string) accepting a remote command arg.",
    )
    transport.add_argument(
        "--ssh-host",
        help="SSH destination (e.g. user@203.0.113.10) invoked with ssh -T -o BatchMode=yes.",
    )
    ap.add_argument(
        "--ssh-opt",
        action="append",
        default=[],
        help="Extra option(s) forwarded to ssh when using --ssh-host (repeatable, e.g. --ssh-opt '-i ~/.ssh/key').",
    )
    ap.add_argument(
        "--out-dir",
        type=Path,
        required=True,
        help="Local destination snapshot directory (created with umask 077).",
    )
    ap.add_argument(
        "--prev-snapshot",
        type=Path,
        default=None,
        help="Optional prior snapshot directory on the same filesystem for hardlink deduplication.",
    )
    ap.add_argument(
        "--since-utc",
        default=None,
        help="Start UTC date or timestamp (e.g. YYYY-MM-DD or 'YYYY-MM-DD 00:00:00 UTC') for journals and daily logs. Auto-detected from capture segments if omitted.",
    )
    ap.add_argument(
        "--until-utc",
        default=None,
        help="Optional inclusive end UTC date (YYYY-MM-DD) for daily server logs and stall dumps.",
    )
    ap.add_argument(
        "--capture-dir",
        default="/var/lib/private/tx-nginx-capture",
        help="Remote nginx capture directory on VM (default: %(default)s).",
    )
    ap.add_argument(
        "--log-dir",
        default="/opt/NodeServer/data/logs",
        help="Remote FHIRsmith daily log & stall dump directory on VM (default: %(default)s).",
    )
    ap.add_argument(
        "--nginx-log-dir",
        default="/var/log/nginx",
        help="Remote nginx log directory on VM (default: %(default)s).",
    )
    ap.add_argument(
        "--fhirsmith-error-log",
        default="/var/log/fhirsmith_error.log",
        help="Remote FHIRsmith error log path on VM (default: %(default)s).",
    )
    ap.add_argument(
        "--app-unit",
        default="fhirsmith",
        help="Systemd service base name for application journal (default: %(default)s).",
    )
    ap.add_argument(
        "--capture-unit",
        default="tx-nginx-capture",
        help="Systemd unit base name for capture service/socket journal (default: %(default)s).",
    )
    ap.add_argument(
        "--config-path",
        action="append",
        default=[],
        help="Optional remote config file or directory to pull read-only into config/ (repeatable).",
    )
    ap.add_argument(
        "--no-sudo",
        action="store_true",
        help="Run remote commands directly without `sudo -n`.",
    )
    ap.add_argument(
        "--skip-bodies",
        action="store_true",
        help="Skip pulling capture/bodies/*.gz blobs.",
    )
    ap.add_argument(
        "--verify",
        action="store_true",
        help="Run full post-pull JSONL, body index, blob set, and nginx access.log cross-check.",
    )
    args = ap.parse_args()

    ssh_opts: list[str] = []
    for opt in args.ssh_opt:
        ssh_opts.extend(shlex.split(opt))

    runner = RemoteRunner(
        ssh_cmd=shlex.split(args.ssh_cmd) if args.ssh_cmd else None,
        ssh_host=args.ssh_host,
        ssh_opts=ssh_opts,
        use_sudo=not args.no_sudo,
    )

    out_dir: Path = args.out_dir
    for sub in ("capture", "nginx", "fhirsmith", "config"):
        (out_dir / sub).mkdir(parents=True, exist_ok=True)

    prev_last_seg: int | None = None
    if args.prev_snapshot is not None:
        prev_segs = sorted((args.prev_snapshot / "capture").glob("capture-*.jsonl"))
        if prev_segs:
            prev_last_seg = seg_num_of(prev_segs[-1])

    # Phase 1: stat & pull capture segments, body indexes, deadline/closed markers
    cap_q = shlex.quote(args.capture_dir.rstrip("/"))
    cap_patterns = [
        f"{cap_q}/capture-*.jsonl",
        f"{cap_q}/bodies-index-*.jsonl",
        f"{cap_q}/deadline",
        f"{cap_q}/closed",
    ]
    print(f"[pull] Pinning remote capture sizes in {args.capture_dir}...", flush=True)
    cap_sizes = remote_stat_patterns(runner, cap_patterns)
    if not cap_sizes:
        raise RuntimeError(f"No capture files found in {args.capture_dir} on VM")

    cap_linked, cap_fetched = sync_file_group(
        runner,
        cap_sizes,
        out_dir=out_dir,
        prev_snapshot=args.prev_snapshot,
        capture_dir=args.capture_dir,
        nginx_log_dir=args.nginx_log_dir,
        prev_last_seg=prev_last_seg,
    )
    print(
        f"[pull] Capture files synced: {cap_linked} hardlinked, {cap_fetched} fetched",
        flush=True,
    )

    # Determine UTC date range from CLI flags or auto-detected capture segment timestamps
    span = detect_capture_date_span(out_dir / "capture")
    today_utc = datetime.now(timezone.utc).date()
    if args.since_utc:
        start_date = parse_utc_date(args.since_utc)
        journal_since = normalize_journal_since(args.since_utc)
    elif span is not None:
        start_date = span[0]
        journal_since = f"{start_date.isoformat()} 00:00:00 UTC"
    else:
        start_date = today_utc
        journal_since = f"{start_date.isoformat()} 00:00:00 UTC"

    if args.until_utc:
        end_date = parse_utc_date(args.until_utc)
    elif span is not None:
        end_date = max(span[1], start_date)
        # Include today UTC if capture ended within the last 24h (captures post-window stalls)
        if 0 <= (today_utc - end_date).days <= 1:
            end_date = today_utc
    else:
        end_date = today_utc

    dates = date_range_inclusive(start_date, end_date)
    print(
        f"[pull] Companion log UTC dates: {dates[0]}..{dates[-1]} (journalctl --since {journal_since!r})",
        flush=True,
    )

    # Phase 2: stat & pull daily server logs, stall dumps, rotated+active nginx logs, error log
    log_q = shlex.quote(args.log_dir.rstrip("/"))
    nginx_q = shlex.quote(args.nginx_log_dir.rstrip("/"))
    log_patterns: list[str] = []
    for d in dates:
        log_patterns.append(f"{log_q}/server-{d}.log")
        log_patterns.append(f"{log_q}/stall-*-{d}*.txt")
    log_patterns.extend(
        [
            f"{nginx_q}/access.log.1",
            f"{nginx_q}/access.log",
            f"{nginx_q}/error.log.1",
            f"{nginx_q}/error.log",
            shlex.quote(args.fhirsmith_error_log),
        ]
    )
    # If the capture started 2+ days ago, logrotate has already gzipped older daily nginx logs (.2.gz, .3.gz, ...)
    days_since_start = (today_utc - start_date).days
    rotated_gz_names: list[str] = []
    for rot_n in range(2, max(2, days_since_start + 1)):
        log_patterns.append(f"{nginx_q}/access.log.{rot_n}.gz")
        log_patterns.append(f"{nginx_q}/error.log.{rot_n}.gz")
        rotated_gz_names.append(f"access.log.{rot_n}.gz")
        rotated_gz_names.append(f"error.log.{rot_n}.gz")
    log_sizes = remote_stat_patterns(runner, log_patterns)
    all_sizes = {**cap_sizes, **log_sizes}
    (out_dir / "sizes").write_text(
        "".join(f"{n} {p}\n" for p, n in sorted(all_sizes.items())),
        encoding="utf-8",
    )

    log_linked, log_fetched = sync_file_group(
        runner,
        log_sizes,
        out_dir=out_dir,
        prev_snapshot=args.prev_snapshot,
        capture_dir=args.capture_dir,
        nginx_log_dir=args.nginx_log_dir,
        prev_last_seg=prev_last_seg,
    )
    print(
        f"[pull] Companion logs & stalls synced: {log_linked} hardlinked, {log_fetched} fetched",
        flush=True,
    )
    # Decompress any pulled rotated nginx .N.gz logs into plain .N files so --verify & build_clean_archive cover them
    nginx_out = out_dir / "nginx"
    for gz_name in rotated_gz_names:
        gz_path = nginx_out / gz_name
        if gz_path.is_file():
            plain_path = nginx_out / gz_name[:-3]
            tmp_plain = plain_path.with_name(plain_path.name + ".part")
            with gzip.open(gz_path, "rb") as fin, tmp_plain.open("wb") as fout:
                shutil.copyfileobj(fin, fout, length=1024 * 1024)
            tmp_plain.replace(plain_path)
            gz_path.unlink()
            print(
                f"[pull] Decompressed nginx/{gz_name} -> nginx/{plain_path.name} ({plain_path.stat().st_size:,} B)",
                flush=True,
            )

    # Pull systemd journals
    since_q = shlex.quote(journal_since)
    journals = [
        (
            f"journalctl --no-pager --utc --since {since_q} -u {shlex.quote(args.app_unit + '.service')}",
            out_dir / "fhirsmith" / f"journal-{args.app_unit}.log",
        ),
        (
            f"journalctl --no-pager --utc --since {since_q} "
            f"-u {shlex.quote(args.capture_unit + '.service')} "
            f"-u {shlex.quote(args.capture_unit + '.socket')}",
            out_dir / "config" / f"journal-{args.capture_unit}.log",
        ),
    ]
    for jcmd, jdst in journals:
        jdst.write_bytes(runner.run_raw(jcmd))
        print(f"[pull] Wrote {jdst.relative_to(out_dir)} ({jdst.stat().st_size:,} B)", flush=True)

    # Static configs (inherited symlinks from prev_snapshot + any explicit --config-path)
    sync_configs(
        runner,
        out_dir=out_dir,
        prev_snapshot=args.prev_snapshot,
        config_paths=args.config_path,
    )

    # Phase 3: body blobs with SHA-256 + byte-length verification
    if not args.skip_bodies:
        sync_bodies(
            runner,
            out_dir=out_dir,
            prev_snapshot=args.prev_snapshot,
            capture_dir=args.capture_dir,
        )

    # Phase 4: optional full integrity cross-check
    if args.verify:
        verify_snapshot(out_dir, check_bodies=not args.skip_bodies)

    print(f"[done] Snapshot ready at {out_dir}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
