#!/usr/bin/env python3
"""
Post-packaging security, integrity, and README snippet verification suite for
sanitized tx.fhir.org traffic capture archives.

Supports three modes:
1. Full staged + zip audit (recommended right after build_clean_archive.py --keep-staging):
     audit_clean_archive.py --staged-root /path/to/staged/tx-fhir-org-24h-YYYY-MM-DD \
                            --zip /path/to/tx-fhir-org-24h-YYYY-MM-DD.zip \
                            --server-ip <PUBLIC_IP>
2. Zip-only fast dry check (unzip -tq + zip layout + sidecar/README checks, zero extraction):
     audit_clean_archive.py --zip /path/to/tx-fhir-org-24h-YYYY-MM-DD.zip \
                            --server-ip <PUBLIC_IP>
3. Full audit from a .zip extracted onto a disk-backed directory:
     audit_clean_archive.py --zip /path/to/tx-fhir-org-24h-YYYY-MM-DD.zip \
                            --extract-dir /disk/tmp/audit \
                            --server-ip <PUBLIC_IP>
"""

from __future__ import annotations

import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import zipfile

try:
    import orjson
except ImportError:
    orjson = None  # type: ignore[assignment]

PRESERVED_IPS = {"127.0.0.1", "0.0.0.0", "::1", "::"}
IPV4_RE = re.compile(
    r"(?<![0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?![0-9.])"
)
SENSITIVE_HDR_NAMES = {
    "cookie",
    "set-cookie",
    "authorization",
    "proxy-authorization",
    "x-proxy-authorization",
    "x-api-key",
    "api-key",
    "x-auth-token",
    "x-access-token",
    "x-csrf-token",
    "x-xsrf-token",
    "postman-token",
    "x-aggregate-auth",
    "signature",
    "msisdn",
    "x-msisdn",
    "imsi",
    "x-imsi",
    "imei",
    "imeisv",
    "x-nokia-msisdn",
    "x-nokia-msisdn-nocc",
    "x-nokia-imsi",
    "x-nokia-user-location",
    "charging-id",
    "x-charging-id",
    "x-ms-workflow-subscription-id",
    "x-ms-workflow-resourcegroup-name",
}
IP_HDR_NAMES = {
    "x-forwarded-for",
    "z-forwarded-for",
    "x-real-ip",
    "forwarded",
    "cf-connecting-ip",
    "true-client-ip",
    "client-ip",
    "x-client-ip",
    "x-proxyuser-ip",
    "subscriber-ip-address",
    "ip-address",
    "sgsnip",
    "msip",
    "x-cluster-client-ip",
    "fastly-client-ip",
    "x-via",
    "via",
}
REDACT_TOKEN_RE = re.compile(r"^redacted_tok_[0-9a-f]{12}$")
IP_TOKEN_RE = re.compile(r"^ip_[0-9a-f]{12}$")
PRIVKEY_RE = re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----")


def _json_loads(raw: bytes | str):
    if orjson is not None:
        return orjson.loads(raw)
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8")
    return json.loads(raw)


def parse_server_ips(raw_values: list[str] | None) -> set[str]:
    ips: set[str] = set()
    for item in raw_values or []:
        for part in item.split(","):
            s = part.strip()
            if not s:
                continue
            ips.add(str(ipaddress.ip_address(s)))
    return ips


def build_server_ip_regex(server_ips: set[str]) -> re.Pattern[str] | None:
    if not server_ips:
        return None
    parts = [re.escape(ip) for ip in sorted(server_ips)]
    return re.compile(r"(?<![0-9A-Fa-f.:])(?:" + "|".join(parts) + r")(?![0-9A-Fa-f.:])")


def is_raw_client_ip(val: str) -> bool:
    try:
        addr = ipaddress.ip_address(val)
    except ValueError:
        return False
    return (
        str(addr) not in PRESERVED_IPS
        and not addr.is_loopback
        and not addr.is_unspecified
    )


def find_sqlite_db(root_dir: Path, db_name: str | None) -> Path:
    if db_name:
        p = root_dir / db_name
        if not p.is_file():
            raise FileNotFoundError(f"Expected SQLite database not found: {p}")
        return p
    default_db = root_dir / "tx-capture-24h.sqlite"
    if default_db.is_file():
        return default_db
    candidates = sorted(root_dir.glob("*.sqlite"))
    if len(candidates) == 1:
        return candidates[0]
    raise FileNotFoundError(
        f"Could not uniquely locate *.sqlite in {root_dir} (found {len(candidates)}); pass --db-name"
    )


def audit_sqlite(db_path: Path, *, server_ips: set[str]) -> dict:
    print(f"[audit:sqlite] Checking {db_path}...", flush=True)
    server_ip_re = build_server_ip_regex(server_ips)

    for suffix in ("-wal", "-shm", "-journal"):
        sidecar = Path(str(db_path) + suffix)
        if sidecar.exists():
            raise AssertionError(f"Unexpected SQLite sidecar exists: {sidecar}")

    conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    try:
        jm = conn.execute("PRAGMA journal_mode;").fetchone()[0]
        if jm.lower() != "delete":
            raise AssertionError(f"Expected journal_mode=delete, got {jm}")
        ps = conn.execute("PRAGMA page_size;").fetchone()[0]
        if ps != 4096:
            raise AssertionError(f"Expected page_size=4096, got {ps}")
        ic = conn.execute("PRAGMA integrity_check;").fetchall()
        if ic != [("ok",)]:
            raise AssertionError(f"PRAGMA integrity_check failed: {ic}")

        req_count = conn.execute("SELECT COUNT(*) FROM requests").fetchone()[0]
        body_count = conn.execute("SELECT COUNT(*) FROM bodies").fetchone()[0]
        stall_count = conn.execute("SELECT COUNT(*) FROM stalls").fetchone()[0]

        missing_bodies = conn.execute(
            """
            SELECT COUNT(*) FROM requests r
            LEFT JOIN bodies b ON r.req_body_sha256 = b.sha256
            WHERE r.req_body_sha256 IS NOT NULL AND b.sha256 IS NULL
            """
        ).fetchone()[0]
        if missing_bodies != 0:
            raise AssertionError(f"Found {missing_bodies} missing body references!")

        orphan_bodies = conn.execute(
            """
            SELECT COUNT(*) FROM bodies b
            LEFT JOIN requests r ON b.sha256 = r.req_body_sha256
            WHERE r.req_body_sha256 IS NULL
            """
        ).fetchone()[0]
        if orphan_bodies != 0:
            raise AssertionError(f"Found {orphan_bodies} orphan body rows!")

        # Verify client_ip_tok contains 0 raw client IPs
        bad_client_ips = 0
        for (tok,) in conn.execute("SELECT DISTINCT client_ip_tok FROM requests"):
            if (
                not IP_TOKEN_RE.match(tok)
                and tok not in PRESERVED_IPS
                and tok != "<tx-server-ip>"
            ):
                bad_client_ips += 1
                print(f"  ERROR bad client_ip_tok: {tok!r}")
        if bad_client_ips != 0:
            raise AssertionError(
                f"Found {bad_client_ips} un-tokenized client_ip_tok values!"
            )

        # Verify host contains 0 raw non-loopback IPs (or server IPs)
        bad_hosts = 0
        for (h,) in conn.execute(
            "SELECT DISTINCT host FROM requests WHERE host IS NOT NULL"
        ):
            if server_ip_re and server_ip_re.search(h):
                bad_hosts += 1
                print(f"  ERROR raw server IP in host: {h!r}")
                continue
            for m in IPV4_RE.findall(h):
                if is_raw_client_ip(m):
                    bad_hosts += 1
                    print(f"  ERROR raw IP in host: {h!r}")
        if bad_hosts != 0:
            raise AssertionError(f"Found {bad_hosts} raw IPs in requests.host!")

        # Sweep ALL request & response headers and queries for leaks
        bad_sens_hdrs = 0
        bad_ip_hdrs = 0
        bad_bearer_hdrs = 0
        bad_auth_queries = 0
        bad_ip_queries = 0
        bad_server_ips = 0

        cur = conn.execute(
            "SELECT seq, path, query, req_headers_json, resp_headers_json FROM requests"
        )
        for seq, path, query, req_hj, resp_hj in cur:
            if server_ip_re:
                for field_name, field_val in (
                    ("query", query),
                    ("req_headers_json", req_hj),
                    ("resp_headers_json", resp_hj),
                ):
                    if field_val and server_ip_re.search(field_val):
                        bad_server_ips += 1
                        if bad_server_ips <= 5:
                            print(
                                f"  ERROR raw server IP in {field_name} seq={seq}"
                            )

            if path and path.lower().startswith("/auth") and query:
                for part in query.split("&"):
                    if "=" in part:
                        k, v = part.split("=", 1)
                        if k.lower() != "return" and v and not REDACT_TOKEN_RE.match(v):
                            bad_auth_queries += 1
                            if bad_auth_queries <= 5:
                                print(
                                    f"  ERROR unredacted /auth query seq={seq}: {k}={v[:40]!r}"
                                )
            if query and (
                "://" in query or "%3A%2F%2F" in query or "%3a%2f%2f" in query
            ):
                for m in IPV4_RE.findall(query):
                    if is_raw_client_ip(m):
                        bad_ip_queries += 1
                        if bad_ip_queries <= 5:
                            print(
                                f"  ERROR raw IP in query seq={seq}: {query[:100]!r}"
                            )

            for hdr_json in (req_hj, resp_hj):
                for name, val in _json_loads(hdr_json):
                    nl = name.lower()
                    if nl in SENSITIVE_HDR_NAMES:
                        if not REDACT_TOKEN_RE.match(val):
                            bad_sens_hdrs += 1
                            if bad_sens_hdrs <= 5:
                                print(
                                    f"  ERROR unredacted sensitive header seq={seq}: {name}={val[:40]!r}"
                                )
                    elif nl in IP_HDR_NAMES:
                        for m in IPV4_RE.findall(val):
                            if is_raw_client_ip(m):
                                bad_ip_hdrs += 1
                                if bad_ip_hdrs <= 5:
                                    print(
                                        f"  ERROR raw IP in {name} seq={seq}: {val[:60]!r}"
                                    )
                    elif nl != "www-authenticate" and (
                        val.startswith("Bearer ") or val.startswith("Basic ")
                    ):
                        bad_bearer_hdrs += 1
                        if bad_bearer_hdrs <= 5:
                            print(f"  ERROR raw Bearer/Basic in {name} seq={seq}")

        if bad_sens_hdrs != 0:
            raise AssertionError(
                f"Found {bad_sens_hdrs} unredacted sensitive headers!"
            )
        if bad_ip_hdrs != 0:
            raise AssertionError(f"Found {bad_ip_hdrs} raw client IPs in IP headers!")
        if bad_bearer_hdrs != 0:
            raise AssertionError(
                f"Found {bad_bearer_hdrs} raw Bearer/Basic headers!"
            )
        if bad_auth_queries != 0:
            raise AssertionError(
                f"Found {bad_auth_queries} unredacted /auth query params!"
            )
        if bad_ip_queries != 0:
            raise AssertionError(
                f"Found {bad_ip_queries} raw IPs in query strings!"
            )
        if bad_server_ips != 0:
            raise AssertionError(
                f"Found {bad_server_ips} raw server IP occurrences in requests!"
            )

        # Check stalls table for raw client/server IPs & private keys
        bad_stalls = 0
        for fname, content in conn.execute("SELECT filename, content FROM stalls"):
            if PRIVKEY_RE.search(content):
                bad_stalls += 1
                print(f"  ERROR private key in stall {fname}")
            if server_ip_re and server_ip_re.search(content):
                bad_stalls += 1
                print(f"  ERROR raw server IP in stall {fname}")
            for m in IPV4_RE.finditer(content):
                prefix = content[max(0, m.start() - 10) : m.start()].lower()
                if "oid:" in prefix or prefix.endswith("oid/") or prefix.endswith("oid="):
                    continue
                if is_raw_client_ip(m.group(0)):
                    bad_stalls += 1
                    print(f"  ERROR raw IP in stall {fname}: {m.group(0)}")
        if bad_stalls != 0:
            raise AssertionError(f"Found {bad_stalls} leaks in stalls table!")
    finally:
        conn.close()

    print(
        f"[audit:sqlite] PASS: {req_count:,} requests, {body_count:,} bodies, "
        f"{stall_count} stalls, 0 leaks, 0 missing refs",
        flush=True,
    )
    return {
        "requests": req_count,
        "bodies": body_count,
        "stalls": stall_count,
        "integrity_check": "ok",
    }


def audit_files(root_dir: Path, *, server_ips: set[str]) -> dict:
    print(f"[audit:files] Sweeping logs/, config/, and README.md in {root_dir}...", flush=True)
    server_ip_re = build_server_ip_regex(server_ips)
    leaks = 0
    checked_files = 0
    hdr_leak_re = re.compile(
        r"(?:^|\s)(?:Cookie|Set-Cookie|Authorization:\s*(?:Bearer|Basic)|Proxy-Authorization):\s*\S+",
        re.IGNORECASE,
    )

    files_to_check: list[Path] = []
    readme = root_dir / "README.md"
    if readme.is_file():
        files_to_check.append(readme)
    for subdir in ("logs", "config"):
        d = root_dir / subdir
        if d.exists():
            files_to_check.extend(p for p in sorted(d.rglob("*")) if p.is_file())

    for p in files_to_check:
        checked_files += 1
        rel = p.relative_to(root_dir).as_posix()
        with p.open("r", encoding="utf-8", errors="replace") as f:
            for lineno, line in enumerate(f, 1):
                if PRIVKEY_RE.search(line):
                    leaks += 1
                    print(f"  LEAK private key in {rel}:{lineno}")
                if server_ip_re and server_ip_re.search(line):
                    leaks += 1
                    if leaks <= 10:
                        print(f"  LEAK raw server IP in {rel}:{lineno}: {line[:120]!r}")
                if rel != "README.md" and hdr_leak_re.search(line):
                    leaks += 1
                    print(f"  LEAK auth/cookie header in {rel}:{lineno}: {line[:100]!r}")

                if rel.startswith("logs/nginx/access.log"):
                    first = line.split(" ", 1)[0]
                    if is_raw_client_ip(first):
                        leaks += 1
                        if leaks <= 5:
                            print(f"  LEAK raw client IP in {rel}:{lineno}: {first}")
                elif (
                    rel.startswith("logs/nginx/error.log")
                    or rel.startswith("logs/stalls/")
                    or rel.startswith("logs/journal-")
                    or rel == "logs/fhirsmith_error.log"
                    or (rel.startswith("config/") and rel.endswith(".conf"))
                ):
                    for m in IPV4_RE.finditer(line):
                        prefix = line[max(0, m.start() - 10) : m.start()].lower()
                        if "oid:" in prefix or prefix.endswith("oid/") or prefix.endswith("oid="):
                            continue
                        if is_raw_client_ip(m.group(0)):
                            leaks += 1
                            if leaks <= 10:
                                print(
                                    f"  LEAK raw IP in {rel}:{lineno}: {m.group(0)} | {line[:120]!r}"
                                )
                elif rel.startswith("logs/server-"):
                    if "{email}:" in line and "@" in line:
                        leaks += 1
                        print(f"  LEAK email in {rel}:{lineno}: {line[:120]!r}")
                    if "{auth}:" in line:
                        for m in IPV4_RE.findall(line):
                            if is_raw_client_ip(m):
                                leaks += 1
                                print(f"  LEAK auth IP in {rel}:{lineno}: {m}")
                    if "%3A%2F%2F" in line or "://" in line:
                        for m in IPV4_RE.finditer(line):
                            prefix = line[max(0, m.start() - 10) : m.start()].lower()
                            if "oid:" in prefix or prefix.endswith("oid/") or prefix.endswith("oid="):
                                continue
                            if is_raw_client_ip(m.group(0)):
                                leaks += 1
                                if leaks <= 10:
                                    print(
                                        f"  LEAK URL IP in {rel}:{lineno}: {m.group(0)} | {line[:120]!r}"
                                    )

    if leaks != 0:
        raise AssertionError(f"Found {leaks} sanitization leaks in logs/config/README!")
    print(
        f"[audit:files] PASS: {checked_files} log/config/README files swept, 0 leaks",
        flush=True,
    )
    return {"checked_files": checked_files, "leaks": leaks}


def audit_readme_snippets(
    root_dir: Path, *, db_name: str, node_bin: str = "node"
) -> dict:
    readme = (root_dir / "README.md").read_text(encoding="utf-8")
    blocks = re.findall(r"```(sql|python|javascript)\n(.*?)```", readme, re.DOTALL)
    if not blocks:
        raise AssertionError("No runnable code blocks found in README.md!")
    print(f"[audit:readme] Executing {len(blocks)} README code snippets...", flush=True)

    counts = {"sql": 0, "python": 0, "javascript": 0}
    for i, (lang, code) in enumerate(blocks, 1):
        counts[lang] += 1
        if lang == "sql":
            res = subprocess.run(
                ["sqlite3", "-header", "-column", db_name],
                input=code,
                text=True,
                capture_output=True,
                cwd=str(root_dir),
                check=False,
            )
        elif lang == "python":
            res = subprocess.run(
                [sys.executable, "-c", code],
                text=True,
                capture_output=True,
                cwd=str(root_dir),
                check=False,
            )
        elif lang == "javascript":
            res = subprocess.run(
                [node_bin, "-e", code],
                text=True,
                capture_output=True,
                cwd=str(root_dir),
                check=False,
            )
        else:
            continue

        if res.returncode != 0:
            print(
                f"  FAIL snippet #{i} ({lang}):\nSTDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}"
            )
            raise RuntimeError(
                f"README snippet #{i} ({lang}) failed with rc={res.returncode}"
            )
        first_line = (res.stdout.strip().splitlines() or ["(empty)"])[0]
        print(f"  PASS snippet #{i} ({lang}): {first_line[:100]}", flush=True)

    return counts


def audit_manifest(root_dir: Path) -> int:
    print("[audit:manifest] Checking sha256sum -c MANIFEST.sha256...", flush=True)
    res = subprocess.run(
        ["sha256sum", "-c", "--quiet", "MANIFEST.sha256"],
        cwd=str(root_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise RuntimeError(
            f"MANIFEST.sha256 verification failed:\n{res.stdout}\n{res.stderr}"
        )
    entries = [
        line
        for line in (root_dir / "MANIFEST.sha256").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    print(f"[audit:manifest] PASS ({len(entries)} files verified)", flush=True)
    return len(entries)


def audit_zip(
    zip_path: Path,
    *,
    staged_root: Path | None,
    server_ips: set[str],
) -> dict:
    print(f"[audit:zip] Testing {zip_path} with unzip -tq...", flush=True)
    res = subprocess.run(
        ["unzip", "-tq", str(zip_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise RuntimeError(f"unzip -tq failed:\n{res.stdout}\n{res.stderr}")

    server_ip_re = build_server_ip_regex(server_ips)
    with zipfile.ZipFile(zip_path, "r") as zf:
        file_members = [m for m in zf.namelist() if not m.endswith("/")]
        if not file_members:
            raise AssertionError(f"Zip archive {zip_path} contains no files!")

        top_dirs = {m.split("/", 1)[0] for m in file_members if "/" in m}
        bare_files = [m for m in file_members if "/" not in m]
        if bare_files or len(top_dirs) != 1:
            raise AssertionError(
                f"Expected single top-level directory inside zip; got top_dirs={sorted(top_dirs)}, bare_files={bare_files[:5]}"
            )
        top_dir = next(iter(top_dirs))
        rel_members = {m.split("/", 1)[1] for m in file_members}

        for required in ("README.md", "MANIFEST.sha256"):
            if required not in rel_members:
                raise AssertionError(f"Missing required {required} inside {zip_path}")

        sqlite_members = [m for m in rel_members if "/" not in m and m.endswith(".sqlite")]
        if len(sqlite_members) != 1:
            raise AssertionError(
                f"Expected exactly 1 top-level *.sqlite inside zip, found {sqlite_members}"
            )

        bad_sidecars = [
            m
            for m in rel_members
            if m.endswith(("-wal", "-shm", "-journal"))
        ]
        if bad_sidecars:
            raise AssertionError(f"Unexpected SQLite sidecars inside zip: {bad_sidecars}")

        # Verify MANIFEST.sha256 file list matches zip contents exactly
        manifest_text = zf.read(f"{top_dir}/MANIFEST.sha256").decode("utf-8")
        manifest_files = {
            line.split("  ", 1)[1]
            for line in manifest_text.splitlines()
            if line.strip()
        }
        expected_zip_files = manifest_files | {"MANIFEST.sha256"}
        if rel_members != expected_zip_files:
            missing = sorted(expected_zip_files - rel_members)
            extra = sorted(rel_members - expected_zip_files)
            raise AssertionError(
                f"Zip member set differs from MANIFEST.sha256: missing={missing[:5]}, extra={extra[:5]}"
            )

        # Quick check of README.md inside the zip (catches server IP leaks even in zip-only dry check)
        readme_text = zf.read(f"{top_dir}/README.md").decode("utf-8")
        if PRIVKEY_RE.search(readme_text):
            raise AssertionError("Private key marker found in zip README.md!")
        if server_ip_re and server_ip_re.search(readme_text):
            raise AssertionError("Raw --server-ip found in zip README.md!")
        snippet_count = len(
            re.findall(r"```(sql|python|javascript)\n(.*?)```", readme_text, re.DOTALL)
        )
        if snippet_count == 0:
            raise AssertionError("No runnable SQL/Python/JS snippets found in zip README.md!")

        if staged_root is not None:
            staged_manifest_files = {
                line.split("  ", 1)[1]
                for line in (staged_root / "MANIFEST.sha256")
                .read_text(encoding="utf-8")
                .splitlines()
                if line.strip()
            }
            if staged_manifest_files != manifest_files:
                raise AssertionError("Zip MANIFEST.sha256 differs from staged MANIFEST.sha256!")

    size_bytes = zip_path.stat().st_size
    print(
        f"[audit:zip] PASS ({size_bytes:,} bytes, top_dir={top_dir!r}, "
        f"{len(rel_members)} files, {snippet_count} README snippets)",
        flush=True,
    )
    return {
        "zip_bytes": size_bytes,
        "top_dir": top_dir,
        "file_count": len(rel_members),
        "sqlite_db": sqlite_members[0],
        "readme_snippets_detected": snippet_count,
    }


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Audit sanitized tx.fhir.org traffic capture archive for integrity and leaks."
    )
    ap.add_argument(
        "--staged-root",
        type=Path,
        default=None,
        help="Path to staged archive root directory (e.g. staging/tx-fhir-org-24h-YYYY-MM-DD).",
    )
    ap.add_argument(
        "--zip",
        type=Path,
        default=None,
        help="Path to packaged .zip archive.",
    )
    ap.add_argument(
        "--extract-dir",
        type=Path,
        default=None,
        help="Optional disk-backed directory to unpack --zip into when auditing a .zip without --staged-root.",
    )
    ap.add_argument(
        "--db-name",
        default=None,
        help="Optional SQLite filename inside staged root (auto-detected if omitted).",
    )
    ap.add_argument(
        "--server-ip",
        action="append",
        default=[],
        help="Capture server public IP(s) that must have 0 raw occurrences anywhere in the archive (repeatable or comma-separated; also reads TX_CAPTURE_SERVER_IP).",
    )
    ap.add_argument(
        "--node-bin",
        default="node",
        help="Node.js binary used to execute README JavaScript snippets (default: %(default)s).",
    )
    ap.add_argument(
        "--skip-readme",
        action="store_true",
        help="Skip executing README SQL/Python/Node snippets.",
    )
    args = ap.parse_args()

    if args.staged_root is None and args.zip is None:
        ap.error("At least one of --staged-root or --zip must be provided.")
    if args.extract_dir is not None and args.zip is None:
        ap.error("--extract-dir requires --zip.")
    if args.extract_dir is not None and args.staged_root is not None:
        ap.error("Specify either --staged-root or --extract-dir, not both.")

    server_ip_inputs = list(args.server_ip)
    env_server_ip = os.environ.get("TX_CAPTURE_SERVER_IP")
    if env_server_ip:
        server_ip_inputs.append(env_server_ip)
    server_ips = parse_server_ips(server_ip_inputs)

    summary: dict = {}
    staged_root = args.staged_root

    if args.zip is not None:
        z_res = audit_zip(args.zip, staged_root=staged_root, server_ips=server_ips)
        summary["zip"] = z_res
        if staged_root is None and args.extract_dir is not None:
            args.extract_dir.mkdir(parents=True, exist_ok=True)
            print(
                f"[audit:extract] Unpacking {args.zip} into {args.extract_dir}...",
                flush=True,
            )
            subprocess.run(
                ["unzip", "-qo", str(args.zip), "-d", str(args.extract_dir)],
                check=True,
            )
            staged_root = args.extract_dir / z_res["top_dir"]

    if staged_root is not None:
        db_path = find_sqlite_db(staged_root, args.db_name)
        summary["sqlite"] = audit_sqlite(db_path, server_ips=server_ips)
        summary["files"] = audit_files(staged_root, server_ips=server_ips)
        if not args.skip_readme:
            summary["readme_snippets"] = audit_readme_snippets(
                staged_root, db_name=db_path.name, node_bin=args.node_bin
            )
        summary["manifest_entries"] = audit_manifest(staged_root)
    else:
        print(
            "[audit:note] Zip-only check passed. Pass --staged-root (or --extract-dir on disk) "
            "for full SQLite/log leak sweep and README snippet execution.",
            flush=True,
        )

    print("[audit:ALL PASS]", json.dumps(summary), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
