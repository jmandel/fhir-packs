"""Rust and JS FHIR terminology server staging, readiness polling, and shutdown."""

from __future__ import annotations

import hashlib
import http.client
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

from . import paths

# Exact 16-edition aligned matrix shared by 3-way IG sweeps and IG Publisher dual runs.
# Tuple: (rust_and_v2_filename, is_default, rust_id_override)
MATCHED_V2_EDITIONS: list[tuple[str, bool, str | None]] = [
    ("sct-intl-20260701.db", True, None),
    ("sct-intl-20250201.db", False, None),
    ("sct-us-20250901.db", False, None),
    ("sct-nl-20260930.db", False, None),
    ("sct-uk-20261021.db", False, None),
    ("sct-test-20250909.db", False, None),
    ("loinc-2.83.db", True, None),
    ("loinc-2.82.db", False, None),
    ("rxnorm-03022026.db", True, None),
    ("cpt-2023-t1.db", False, None),
    ("ndc-20261117-t1.db", False, "x-ndc"),
    ("icd11-mms-2026-01-t1.db", False, None),
    ("icd11-icf-2026-01-t1.db", False, None),
    ("icd11-foundation-2026-01-t1.db", False, None),
    ("omop-20240716.db", False, None),
    ("unii-2024-06-22.db", False, None),
]

ALL_EDITIONS_DEFAULTS = frozenset(
    {
        "sct-intl-20260701.db",
        "loinc-2.83.db",
        "rxnorm-03022026.db",
    }
)
ALL_EDITIONS_ID_OVERRIDES: dict[str, str] = {
    "ndc-20261117-t1.db": "x-ndc",
}

# Built-ins: deliberately omit `hgvs` so Rust & JS servers match cleanly offline
JS_INTERNAL_SOURCES: list[str] = [
    "lang",
    "country",
    "currency",
    "areacode",
    "mimetypes",
    "usstates",
    "urls",
]


def resolve_v2_editions(
    editions_dir: Path, edition_set: str
) -> list[tuple[str, bool, str | None]]:
    if edition_set == "matched16":
        return list(MATCHED_V2_EDITIONS)
    if edition_set == "all":
        dbs = [p for p in editions_dir.glob("*.db") if p.stat().st_size > 0]
        defaults = sorted(
            (p for p in dbs if p.name in ALL_EDITIONS_DEFAULTS), key=lambda p: p.name
        )
        others = sorted(
            (p for p in dbs if p.name not in ALL_EDITIONS_DEFAULTS),
            key=lambda p: p.name,
            reverse=True,
        )
        out: list[tuple[str, bool, str | None]] = [
            (
                p.name,
                p.name in ALL_EDITIONS_DEFAULTS,
                ALL_EDITIONS_ID_OVERRIDES.get(p.name),
            )
            for p in [*defaults, *others]
        ]
        if not out:
            raise FileNotFoundError(f"No non-empty *.db editions found in {editions_dir}")
        return out
    raise ValueError(f"Unknown edition_set: {edition_set}")


def matched_classic_sources(
    *,
    classic_cache_dir: Path | None = None,
    fn_scratch: Path | None = None,
    agent_scratch: Path | None = None,
) -> list[tuple[str, bool, bool, Path]]:
    """Classic JS `origin/main` counterparts: `(source_type, is_default, copy_rw, path)`."""
    cdir = classic_cache_dir or paths.classic_dir()
    fn = fn_scratch or paths.fhirsmith_scratch()
    scratch = agent_scratch or paths.agent_scratch_root()
    return [
        ("snomed", True, False, cdir / "sct_intl_20260701-21.cache"),
        ("snomed", False, False, cdir / "sct_intl_20250201-21.cache"),
        ("snomed", False, False, cdir / "sct_us_20250901-21.cache"),
        ("snomed", False, False, cdir / "sct_nl_20260930-21.cache"),
        (
            "snomed",
            False,
            False,
            fn / "downloads/uk-20261021/sct_uk_20261021-21.cache",
        ),
        (
            "snomed",
            False,
            False,
            scratch
            / "engine-pr-fixes/display-count/data/terminology-cache/sct_test_20250909-21.cache",
        ),
        (
            "loinc",
            True,
            False,
            scratch
            / "engine-pr-fixes/display-count/data/terminology-cache/Loinc_2.83f.db",
        ),
        ("loinc", False, False, scratch / "chaos-data/tc/Loinc_2.82.db"),
        (
            "rxnorm-v2",
            True,
            False,
            scratch / "roaring-wasm-eval/v4/editions/rxnorm-03022026.db",
        ),
        ("cpt", False, True, scratch / "chaos-data/tc/CodeSystem-cpt-2023.db"),
        (
            "ndc",
            False,
            True,
            scratch
            / "engine-pr-fixes/display-count/data/terminology-cache/ndc-20261117.db",
        ),
        (
            "icd11",
            False,
            True,
            scratch
            / "engine-pr-fixes/display-count/data/terminology-cache/icd11-2026-01-c.db",
        ),
        ("omop", False, True, scratch / "chaos-data/tc/omop_v20250227.db"),
        ("unii", False, True, scratch / "chaos-data/tc/unii_20240622.db"),
    ]


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_sha_cache(cache_path: Path | None = None) -> dict[str, str]:
    target = cache_path or (paths.gate_out_dir() / "sha-cache.json")
    if target.is_file():
        try:
            return json.loads(target.read_text(encoding="utf-8"))
        except Exception:
            pass
    return {}


def cached_sha256(path: Path, cache: dict[str, str]) -> str:
    real = path.resolve()
    st = real.stat()
    key = f"{real}|{st.st_size}|{st.st_mtime_ns}"
    if key in cache:
        return cache[key]
    val = sha256_file(real)
    cache[key] = val
    return val


def copy_reflink(src: Path, dst: Path) -> None:
    subprocess.run(["cp", "--reflink=auto", "-a", str(src), str(dst)], check=True)


def wait_ready(
    port: int,
    release: str,
    proc: subprocess.Popen[Any],
    log_path: Path | None = None,
    timeout_s: int = 300,
) -> None:
    """Poll `GET /{release}/metadata` until HTTP 200, or raise on early exit / timeout."""
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            tail = (
                log_path.read_text(errors="replace")[-2500:]
                if log_path is not None and log_path.is_file()
                else ""
            )
            log_desc = f" ({log_path})" if log_path is not None else ""
            raise RuntimeError(
                f"Server exited early (rc={proc.returncode}) before /{release}/metadata ready.\n"
                f"Log tail{log_desc}:\n{tail}"
            )
        try:
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
            conn.request("GET", f"/{release}/metadata")
            resp = conn.getresponse()
            resp.read()
            conn.close()
            if resp.status == 200:
                return
        except OSError:
            pass
        time.sleep(0.25)
    tail = (
        log_path.read_text(errors="replace")[-2500:]
        if log_path is not None and log_path.is_file()
        else ""
    )
    raise TimeoutError(
        f"Server on port {port} /{release}/metadata not ready within {timeout_s}s.\nLog tail:\n{tail}"
    )


def stop_proc_group(
    proc: subprocess.Popen[Any] | None, *, terminate_timeout: float = 15.0
) -> None:
    """Gracefully stop a process group (SIGTERM -> SIGKILL fallback)."""
    if proc is None or proc.poll() is not None:
        return
    try:
        os.killpg(os.getpgid(proc.pid), signal.SIGTERM)
    except ProcessLookupError:
        return
    except PermissionError:
        proc.terminate()
    try:
        proc.wait(timeout=terminate_timeout)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        except ProcessLookupError:
            pass
        except PermissionError:
            proc.kill()
        proc.wait(timeout=5)


def start_rust_server(
    rust_bin: Path, manifest_path: Path, pstore_dir: Path, work_dir: Path
) -> tuple[subprocess.Popen[Any], Path]:
    log_path = work_dir / "rust-server.log"
    env = dict(os.environ, FHIRSMITH_PACKAGE_STORE_DIR=str(pstore_dir))
    log_fh = log_path.open("w")
    try:
        proc = subprocess.Popen(
            [str(rust_bin), "--manifest", str(manifest_path)],
            stdout=log_fh,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            env=env,
            start_new_session=True,
        )
    finally:
        log_fh.close()
    return proc, log_path


def release_fhir_ver_short(release: str) -> str:
    return {"r3": "3.0", "r4": "4.0", "r5": "5.0"}[release]


def release_core_and_tho(release: str) -> tuple[str, str]:
    return {
        "r3": ("hl7.fhir.r3.core#3.0.2", "hl7.terminology.r3#6.2.0"),
        "r4": ("hl7.fhir.r4.core#4.0.1", "hl7.terminology#7.5.0"),
        "r5": ("hl7.fhir.r5.core#5.0.0", "hl7.terminology.r5#7.5.0"),
    }[release]


def resolve_replay_resources(
    base_cfg: dict[str, Any],
    config_dir: Path,
    pkg_dir: Path,
    *,
    include_r3: bool = True,
) -> dict[str, list[Any]]:
    """Resolve R4, R5 (and optionally R3) resource lists from `config/replay.t1.local.json`."""

    def fix_path_str(p_str: str) -> str:
        p = (config_dir / p_str).resolve()
        if (
            not p.exists()
            and "us.nlm.vsac#" in p_str
            and p.name == "CodeSystem-CDCREC.json"
        ):
            for cand in sorted(
                pkg_dir.glob("us.nlm.vsac#*/package/CodeSystem-CDCREC.json"),
                reverse=True,
            ):
                return str(cand.resolve())
        return str(p)

    def resolve_entry(entry: Any) -> Any:
        if isinstance(entry, str):
            return fix_path_str(entry)
        if isinstance(entry, dict):
            return {
                k: resolve_entry(v) if k in ("path", "source", "receipt") else v
                for k, v in entry.items()
            }
        return entry

    r4_res = [resolve_entry(e) for e in base_cfg.get("resources", [])]
    r5_res = [resolve_entry(e) for e in base_cfg.get("r5_resources", [])]
    out: dict[str, list[Any]] = {"r4": r4_res, "r5": r5_res}

    if include_r3:
        r3_res: list[Any] = []
        r3_core = (pkg_dir / "hl7.fhir.r3.core#3.0.2").resolve()
        r3_tho = (pkg_dir / "hl7.terminology.r3#6.2.0").resolve()
        r3_ucum = (r3_core / "package/ValueSet-ucum-common.json").resolve()
        if r3_core.is_dir():
            r3_res.append(str(r3_core))
        if r3_tho.is_dir():
            r3_res.append({"source": str(r3_tho), "space": "tho"})
        if r3_ucum.is_file():
            r3_res.append(str(r3_ucum))
        for entry in r4_res:
            inner = (
                entry["source"]
                if isinstance(entry, dict) and "source" in entry
                else entry
            )
            p = Path(inner["path"] if isinstance(inner, dict) else inner)
            if p.is_dir() or p.name == "ValueSet-ucum-common.json":
                continue
            if p.is_file():
                r3_res.append(str(p))
        out["r3"] = r3_res

    return out


def extract_file_resources(entries: list[Any]) -> list[str]:
    files: list[str] = []
    for entry in entries:
        inner = (
            entry["source"]
            if isinstance(entry, dict) and "source" in entry
            else entry
        )
        p = Path(inner["path"] if isinstance(inner, dict) else inner)
        if p.is_file():
            files.append(str(p.resolve()))
    return files


def _default_config_dir() -> Path:
    env_cfg = os.environ.get("CONFIG_ROOT", "").strip()
    if env_cfg:
        return (Path(env_cfg) / "config").resolve()
    main_cfg = Path.home() / "hobby/fhirsmith-next/config"
    if main_cfg.is_dir():
        return main_cfg.resolve()
    return (paths.repo_root() / "config").resolve()


def prepare_aligned_rust_manifest(
    work_dir: Path,
    rust_port: int,
    editions_dir: Path,
    pkg_dir: Path,
    *,
    edition_set: str = "matched16",
    include_r3: bool = True,
    manifest_name: str = "manifest-aligned.json",
    default_loinc: str | None = "2.83",
) -> tuple[Path, dict[str, list[Any]]]:
    """Generate a Rust server manifest aligned with the 16-edition or full-edition set."""
    config_dir = _default_config_dir()
    base_cfg = json.loads(
        (paths.repo_root() / "config/replay.t1.local.json").read_text(encoding="utf-8")
    )
    sha_cache = load_sha_cache()

    editions: list[dict[str, Any]] = []
    for fname, _is_def, id_override in resolve_v2_editions(editions_dir, edition_set):
        p = (editions_dir / fname).resolve()
        if not p.is_file():
            raise FileNotFoundError(f"Missing required edition file: {p}")
        entry: dict[str, Any] = {
            "path": str(p),
            "sha256": cached_sha256(p, sha_cache),
        }
        if id_override:
            entry["id"] = id_override
        editions.append(entry)

    res_by_rel = resolve_replay_resources(
        base_cfg, config_dir, pkg_dir, include_r3=include_r3
    )

    def resolve_single(val: Any) -> Any:
        if isinstance(val, dict) and "path" in val:
            d = dict(val)
            d["path"] = str((config_dir / val["path"]).resolve())
            return d
        return val

    default_cs_versions = dict(base_cfg.get("default_code_system_versions", {}))
    if default_loinc is not None:
        default_cs_versions.setdefault("http://loinc.org", default_loinc)

    manifest: dict[str, Any] = {
        "listen": f"127.0.0.1:{rust_port}",
        "fhirsmith_expansion_order": True,
        "session_db": ":memory:",
        "hgvs_validation_url": None,
        "ucum_common_enumeration": resolve_single(base_cfg["ucum_common_enumeration"]),
        "language_registry": resolve_single(base_cfg["language_registry"]),
        "media_type_registry": resolve_single(base_cfg["media_type_registry"]),
        "ucum_essence": resolve_single(base_cfg["ucum_essence"]),
        "supplement_index_dir": str(paths.supplements_dir().resolve()),
        "global_supplements": list(base_cfg.get("global_supplements", [])),
        "default_code_system_versions": default_cs_versions,
        "editions": editions,
    }
    if include_r3 and "r3" in res_by_rel:
        manifest["r3_resources"] = res_by_rel["r3"]
    manifest["resources"] = res_by_rel["r4"]
    manifest["r5_resources"] = res_by_rel["r5"]

    manifest_path = work_dir / manifest_name
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return manifest_path, res_by_rel


def prepare_t1_manifest(
    work_dir: Path, rust_port: int, editions_dir: Path, pkg_dir: Path
) -> Path:
    """Build a replay manifest via `tools/gate/t1_manifest.py` with CDCREC fallback."""
    manifest_path = work_dir / "manifest.json"
    repo_root = paths.repo_root()
    env = dict(
        os.environ,
        CONFIG_ROOT=str(repo_root),
        FHIRSMITH_EDITIONS=str(editions_dir),
    )
    subprocess.run(
        [
            sys.executable,
            str(repo_root / "tools/gate/t1_manifest.py"),
            str(manifest_path),
            str(rust_port),
            str(work_dir),
            "replay",
        ],
        check=True,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    m = json.loads(manifest_path.read_text(encoding="utf-8"))

    def fix_resource_entry(entry: Any) -> Any:
        if isinstance(entry, dict):
            if "source" in entry:
                entry = dict(entry)
                entry["source"] = fix_resource_entry(entry["source"])
                return entry
            p_str = entry.get("path")
            if p_str:
                p = Path(p_str)
                if (
                    not p.exists()
                    and "us.nlm.vsac#" in p_str
                    and p.name == "CodeSystem-CDCREC.json"
                ):
                    want_sha = entry.get("sha256", "")
                    for cand in sorted(
                        pkg_dir.glob("us.nlm.vsac#*/package/CodeSystem-CDCREC.json"),
                        reverse=True,
                    ):
                        if not want_sha or sha256_file(cand) == want_sha:
                            entry = dict(entry)
                            entry["path"] = str(cand)
                            return entry
        return entry

    for key in ("resources", "r5_resources"):
        if key in m:
            m[key] = [fix_resource_entry(e) for e in m[key]]

    manifest_path.write_text(json.dumps(m, indent=2), encoding="utf-8")
    return manifest_path


def prepare_js_pkgcache(
    work_dir: Path, pkg_dir: Path, *, pkgcache_src: Path | None = None
) -> Path:
    """Seed a per-run JS package cache directory with symlinks to R4/R5 core + THO."""
    cache_dir = work_dir / "js-pkgcache"
    cache_dir.mkdir(parents=True, exist_ok=True)
    seed_src = pkgcache_src or paths.js_pkgcache_src()
    if seed_src.is_dir():
        for entry in seed_src.iterdir():
            dst = cache_dir / entry.name
            if not dst.exists():
                dst.symlink_to(entry.resolve())
    for pkg in (
        "hl7.fhir.r4.core#4.0.1",
        "hl7.fhir.r5.core#5.0.0",
        "hl7.terminology#7.5.0",
        "hl7.terminology.r5#7.5.0",
    ):
        dst = cache_dir / pkg
        src = pkg_dir / pkg
        if not dst.exists() and src.is_dir():
            dst.symlink_to(src.resolve())
    return cache_dir


def seed_js_terminology_cache(
    cache_dir: Path,
    release: str,
    pkg_dir: Path,
    *,
    pkgcache_src: Path | None = None,
) -> tuple[str, str]:
    """Populate a JS `terminology-cache` dir with helper symlinks and core+THO copies."""
    cache_dir.mkdir(parents=True, exist_ok=True)
    seed_src = pkgcache_src or paths.js_pkgcache_src()
    if seed_src.is_dir():
        for entry in seed_src.iterdir():
            if (
                entry.is_symlink()
                and entry.exists()
                and entry.is_file()
                and entry.suffix not in {".db", ".cache", ".words", ".ordinals"}
                and not entry.name.endswith(("-wal", "-shm"))
            ):
                dst = cache_dir / entry.name
                if not dst.exists():
                    dst.symlink_to(entry.resolve())

    core_pkg, tho_pkg = release_core_and_tho(release)
    for pkg in (core_pkg, tho_pkg):
        src = (pkg_dir / pkg).resolve()
        if not src.is_dir():
            raise FileNotFoundError(
                f"Required FHIR package not found in {pkg_dir}: {src}"
            )
        dst = cache_dir / pkg
        if not dst.exists():
            copy_reflink(src, dst)
    return core_pkg, tho_pkg


def start_aligned_js_server(
    kind: str,  # "classic" or "sqlite_v2"
    release: str,
    port: int,
    checkout: Path,
    editions_dir: Path,
    pkg_dir: Path,
    res_by_rel: dict[str, list[Any]],
    work_dir: Path,
    *,
    edition_set: str = "matched16",
    offline_preload: Path | None = None,
    max_old_space_mb: int = 8192,
) -> tuple[subprocess.Popen[Any], Path, Path]:
    """Stage and launch a Classic or sqlite-v2 JS FHIRsmith server using the shared offline preload."""
    out_dir = work_dir / f"js-{kind}-{release}"
    shutil.rmtree(out_dir, ignore_errors=True)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "home").mkdir()
    cache_dir = out_dir / "terminology-cache"

    _core_pkg, tho_pkg = seed_js_terminology_cache(cache_dir, release, pkg_dir)

    sources: list[str] = [f"internal:{n}" for n in JS_INTERNAL_SOURCES] + [
        "ucum:tx/data/ucum-essence.xml"
    ]

    if kind == "classic":
        for idx, (src_type, is_def, copy_rw, src_path) in enumerate(
            matched_classic_sources()
        ):
            real = src_path.resolve()
            if not real.is_file():
                raise FileNotFoundError(f"Missing classic terminology file: {real}")
            local_name = f"{idx:02d}-{real.name}"
            dst = cache_dir / local_name
            if copy_rw:
                copy_reflink(real, dst)
            else:
                dst.symlink_to(real)
            bang = "!" if is_def else ""
            sources.append(f"{src_type}{bang}:{local_name}")
    elif kind == "sqlite_v2":
        for idx, (fname, is_def, _id_override) in enumerate(
            resolve_v2_editions(editions_dir, edition_set)
        ):
            real = (editions_dir / fname).resolve()
            if not real.is_file():
                raise FileNotFoundError(f"Missing sqlite-v2 edition file: {real}")
            local_name = f"{idx:02d}-{real.name}"
            (cache_dir / local_name).symlink_to(real)
            bang = "!" if is_def else ""
            sources.append(f"sqlite-v2{bang}:{local_name}")
    else:
        raise ValueError(f"Unknown JS kind: {kind}")

    sources.append(f"npm:{tho_pkg}=tho")
    for fpath in extract_file_resources(res_by_rel[release]):
        sources.append(f"file:{fpath}")

    library_yml = out_dir / "library.yml"
    library_yml.write_text(
        "base:\n  url: http://127.0.0.1:9\nsources:\n"
        + "".join(f"  - {s}\n" for s in sources),
        encoding="utf-8",
    )

    tx_cfg: dict[str, Any] = {
        "enabled": True,
        "librarySource": str(library_yml),
        "closure": {"enabled": False},
        "endpoints": [
            {
                "path": f"/{release}",
                "fhirVersion": release_fhir_ver_short(release),
                "context": None,
            }
        ],
    }
    if kind == "classic":
        tx_cfg["snomed"] = {"load": "mmap"}

    config_json = out_dir / "config.json"
    config_json.write_text(
        json.dumps(
            {
                "server": {"port": port, "administratorEmail": "test@example.com"},
                "stats": {"enabled": False},
                "npmAudit": {"enabled": False},
                "modules": {"tx": tx_cfg},
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    preload = offline_preload or paths.offline_core_preload()
    harness_common = paths.harness_common_dir()
    env = dict(os.environ)
    env["FHIRSMITH_DATA_DIR"] = str(out_dir)
    env["HOME"] = str(out_dir / "home")
    env["NODE_ENV"] = "production"
    env["FHIRSMITH_NET_BLOCK_LOG"] = str(out_dir / "net-block.log")
    env["NODE_OPTIONS"] = " ".join(
        f"--require {p}"
        for p in (
            harness_common / "loopback-only.cjs",
            preload,
            harness_common / "loopback-bind.cjs",
        )
    )

    log_path = work_dir / f"js-{kind}-{release}.log"
    log_fh = log_path.open("w")
    try:
        proc = subprocess.Popen(
            [str(paths.node_bin()), f"--max-old-space-size={max_old_space_mb}", "server.js"],
            cwd=str(checkout),
            env=env,
            stdout=log_fh,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            start_new_session=True,
        )
    finally:
        log_fh.close()
    return proc, log_path, out_dir


def start_js405_server(
    release: str,
    js_port: int,
    manifest_path: Path,
    js_checkout: Path,
    js_pkgcache: Path,
    work_dir: Path,
) -> tuple[subprocess.Popen[Any], Path, Path]:
    """Launch a sqlite-v2 JS server via `tools/gate/js405.py`."""
    js_out = work_dir / f"js-{release}"
    shutil.rmtree(js_out, ignore_errors=True)
    log_path = work_dir / f"js-{release}-server.log"
    env = dict(
        os.environ,
        JS_RELEASE=release,
        JS_PACKAGE_CACHE=str(js_pkgcache),
    )
    log_fh = log_path.open("w")
    try:
        proc = subprocess.Popen(
            [
                sys.executable,
                str(paths.repo_root() / "tools/gate/js405.py"),
                str(js_port),
                str(js_out),
                str(manifest_path),
                str(js_checkout),
            ],
            stdout=log_fh,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            env=env,
            start_new_session=True,
        )
    finally:
        log_fh.close()
    return proc, log_path, js_out
