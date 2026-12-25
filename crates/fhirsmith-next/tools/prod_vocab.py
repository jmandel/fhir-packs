#!/usr/bin/env python3
"""Sync, hydrate, and verify a tx.fhir.org-aligned production vocabulary root for Rust and JS.

Replaces the ad-hoc capture-directory scripts with a reusable CLI backed by
`/media/barracuda/tx-vocab` (or `--vocab-root` / `$TX_VOCAB_ROOT`) and a two-tier
file-level SHA-256 CAS (cold archive `/media/barracuda/tx-cas`, hot SSD `~/hobby/.tx-cas`):

    python3 tools/prod_vocab.py sync [OPTIONS]
    python3 tools/prod_vocab.py hydrate [prod|gate|<manifest>] [OPTIONS]
    python3 tools/prod_vocab.py status [OPTIONS]
    python3 tools/prod_vocab.py evict <view...> | --all [--dry-run] [OPTIONS]
    python3 tools/prod_vocab.py gc [--dry-run] [OPTIONS]
    python3 tools/prod_vocab.py verify [OPTIONS]

Layout under `<vocab-root>`:
    editions/            Bucket sqlite-v2 DBs + Rust tx-terminology/1 conversions
    native/              JS native DBs (ndc, unii, omop, icd11, local CPT)
    packages/            Extra FHIR npm packages not in ~/.fhir/packages
    registries/          Pinned IANA media-types-YYYYMMDD.xml files
    vsac/                Resumable NLM VSAC snapshots (tools/vsac_snapshot.py)
    manifests/           tx-fhir-org-<date>.json, .audit.json, current.json symlink
    ref/                 Saved tx.fhir.org TerminologyCapabilities snapshots
    supplements/         Rust supplement index cache
    rust-package-store/  Rust package store cache
    js-pkgcache/         Seeded JS terminology-cache (media-types.xml + pre-warmed pkgs)

Two-tier CAS (`0444` read-only blobs at `<cas>/sha256/<aa>/<sha256>`):
    Cold tier: `/media/barracuda/tx-cas` (`FHIRSMITH_COLD_CAS`, populated by `sync`)
    Hot SSD:   `~/hobby/.tx-cas` (`FHIRSMITH_SSD_CAS`, materialized views under `views/<stem>/`)
"""
from __future__ import annotations

import argparse
import base64
import datetime
import hashlib
import http.client
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

TOOLS = Path(__file__).resolve().parent
REPO = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness import paths as harness_paths  # noqa: E402
from tx_harness.proxy import free_port  # noqa: E402
from tx_harness.servers import stop_proc_group, wait_ready  # noqa: E402

DEFAULT_VOCAB_ROOT = Path(os.environ.get("TX_VOCAB_ROOT", "/media/barracuda/tx-vocab"))
DEFAULT_COLD_CAS = Path(os.environ.get("FHIRSMITH_COLD_CAS", "/media/barracuda/tx-cas"))
DEFAULT_SSD_CAS = Path(
    os.environ.get("FHIRSMITH_SSD_CAS", str(Path.home() / "hobby/.tx-cas"))
)
DEFAULT_JS_CHECKOUT = Path(
    os.environ.get(
        "JS_CHECKOUT",
        str(harness_paths.fhirsmith_scratch() / "js-main"),
    )
)
DEFAULT_GLOBAL_SUPPLEMENTS = [
    "https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz|2.82"
]

SQLITE_V2_KINDS = {
    "sqlite-v2",
    "loinc-v2",
    "loinc",
    "rxnorm-v2",
    "rxnorm",
    "snomed-v2",
    "snomed",
    "ndc-v2",
    "unii-v2",
    "cpt-v2",
}
NATIVE_KINDS = {"ndc", "unii", "omop", "icd11", "cpt"}
NATIVE_EXPECTED_SYSTEMS = {
    "ndc": ["http://hl7.org/fhir/sid/ndc"],
    "unii": ["http://fdasis.nlm.nih.gov"],
    "omop": ["https://fhir-terminology.ohdsi.org"],
    "cpt": ["http://www.ama-assn.org/go/cpt"],
    "icd11": [
        "http://id.who.int/icd/release/11/mms",
        "http://id.who.int/icd/release/11/icf",
        "http://id.who.int/icd/entity",
    ],
}
NATIVE_EXPLICIT_IDS = {
    "ndc": "x-ndc",
}

KEY_SYSTEMS = [
    "http://www.ama-assn.org/go/cpt",
    "http://loinc.org",
    "http://www.nlm.nih.gov/research/umls/rxnorm",
    "http://snomed.info/sct",
    "http://hl7.org/fhir/sid/ndc",
    "http://fdasis.nlm.nih.gov",
    "https://fhir-terminology.ohdsi.org",
    "http://id.who.int/icd/release/11/mms",
    "http://id.who.int/icd/release/11/icf",
    "http://id.who.int/icd/entity",
    "urn:iso:std:iso:3166",
    "urn:iso:std:iso:3166:-2",
    "http://hl7.org/fhir/sid/icd-10-cm",
]

PROBES: list[tuple[str, str, dict[str, str]]] = [
    ("cpt-2023", "CodeSystem/$lookup", {"system": "http://www.ama-assn.org/go/cpt", "code": "99213"}),
    ("loinc-default-2.83", "CodeSystem/$lookup", {"system": "http://loinc.org", "code": "2093-3"}),
    ("loinc-2.77", "CodeSystem/$lookup", {"system": "http://loinc.org", "version": "2.77", "code": "2093-3"}),
    ("rxnorm-11022026", "CodeSystem/$lookup", {"system": "http://www.nlm.nih.gov/research/umls/rxnorm", "code": "161"}),
    ("sct-intl-20260701", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "code": "73211009"}),
    ("sct-intl-20250201", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/sct/900000000000207008/version/20250201", "code": "73211009"}),
    ("sct-us-20260901", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/sct/731000124108/version/20260901", "code": "73211009"}),
    ("sct-us-20250901", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/sct/731000124108/version/20250901", "code": "73211009"}),
    ("sct-uk-20261021", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/sct/83821000000107/version/20261021", "code": "73211009"}),
    ("sct-nl-20260930", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/sct/11000146104/version/20260930", "code": "73211009"}),
    ("sct-loinc-20261021", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/sct/11010000107/version/20261021", "code": "120801009"}),
    ("sct-test-20250909", "CodeSystem/$lookup", {"system": "http://snomed.info/sct", "version": "http://snomed.info/xsct/31000003106/version/20250909", "code": "138875005"}),
    ("ndc-20261117", "CodeSystem/$lookup", {"system": "http://hl7.org/fhir/sid/ndc", "code": "0002-1433-80"}),
    ("unii-2024-06-22", "CodeSystem/$lookup", {"system": "http://fdasis.nlm.nih.gov", "code": "R16CO5Y76E"}),
    ("omop-20240716", "CodeSystem/$lookup", {"system": "https://fhir-terminology.ohdsi.org", "code": "2"}),
    ("icd11-mms", "CodeSystem/$lookup", {"system": "http://id.who.int/icd/release/11/mms", "code": "1A00"}),
    ("icd11-icf", "CodeSystem/$lookup", {"system": "http://id.who.int/icd/release/11/icf", "code": "b110"}),
    ("icd11-entity", "CodeSystem/$lookup", {"system": "http://id.who.int/icd/entity", "code": "http://id.who.int/icd/entity/1435254666"}),
    ("iso3166-2018", "CodeSystem/$lookup", {"system": "urn:iso:std:iso:3166", "code": "US"}),
    ("iso3166-ignored-20210120", "CodeSystem/$validate-code", {"url": "urn:iso:std:iso:3166", "version": "20210120", "code": "US"}),
    ("ucum", "CodeSystem/$lookup", {"system": "http://unitsofmeasure.org", "code": "mg/dL"}),
    ("bcp47", "CodeSystem/$lookup", {"system": "urn:ietf:bcp:47", "code": "en-US"}),
    ("bcp13", "CodeSystem/$lookup", {"system": "urn:ietf:bcp:13", "code": "application/fhir+json"}),
    ("m49", "CodeSystem/$lookup", {"system": "http://unstats.un.org/unsd/methods/m49/m49.htm", "code": "001"}),
    ("usps", "CodeSystem/$lookup", {"system": "https://www.usps.com/", "code": "CA"}),
    ("currency", "CodeSystem/$lookup", {"system": "urn:iso:std:iso:4217", "code": "USD"}),
    ("pkg-tho", "CodeSystem/$lookup", {"system": "http://terminology.hl7.org/CodeSystem/v3-ActCode", "code": "AMB"}),
    ("pkg-tx-icd10cm", "CodeSystem/$lookup", {"system": "http://hl7.org/fhir/sid/icd-10-cm", "code": "E11.9"}),
    ("pkg-ihe", "CodeSystem/$lookup", {"system": "http://ihe.net/fhir/ihe.formatcode.fhir/CodeSystem/formatcode", "code": "urn:ihe:iti:xds:2017:mimeTypeSufficient"}),
    ("pkg-dicom", "CodeSystem/$lookup", {"system": "http://dicom.nema.org/resources/ontology/DCM", "code": "CT"}),
    ("pkg-uscore", "CodeSystem/$lookup", {"system": "http://hl7.org/fhir/us/core/CodeSystem/us-core-category", "code": "sdoh"}),
    ("pkg-sdc", "CodeSystem/$lookup", {"system": "http://hl7.org/fhir/uv/sdc/CodeSystem/temp", "code": "complete-questionnaire"}),
    ("pkg-phinvads-vs", "ValueSet/$validate-code", {"url": "http://phinvads.cdc.gov/fhir/ValueSet/2.16.840.1.114222.4.11.837", "system": "urn:oid:2.16.840.1.113883.6.238", "code": "2135-2"}),
    ("pkg-ips-vs", "ValueSet/$validate-code", {"url": "http://hl7.org/fhir/uv/ips/ValueSet/current-smoking-status-uv-ips", "system": "http://snomed.info/sct", "code": "449868002"}),
]


def atomic_write_text(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    tmp.write_text(text)
    os.replace(tmp, path)


def atomic_symlink(link_path: Path, target: str | Path) -> None:
    link_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = link_path.with_name(f".{link_path.name}.{os.getpid()}.tmp")
    if tmp.exists() or tmp.is_symlink():
        tmp.unlink()
    tmp.symlink_to(target)
    os.replace(tmp, link_path)


def format_bytes(n: int) -> str:
    units = ("B", "KiB", "MiB", "GiB", "TiB")
    val = float(n)
    for u in units:
        if val < 1024.0 or u == units[-1]:
            return f"{val:.1f} {u}" if u != "B" else f"{int(val)} B"
        val /= 1024.0
    return f"{n} B"


def cas_blob_path(cas_root: Path, sha256: str) -> Path:
    sha = sha256.lower()
    if len(sha) != 64:
        raise ValueError(f"Expected 64-char hex sha256, got {sha256!r}")
    return cas_root / "sha256" / sha[:2] / sha


def cas_ingest(
    sources: list[Path],
    expected_sha256: str,
    cas_root: Path,
    *,
    allow_hardlink_roots: tuple[Path, ...] = (),
    verify_existing: bool = False,
    already_verified: set[Path] | None = None,
) -> tuple[Path, str, int]:
    """Ensure `<cas_root>/sha256/<aa>/<sha256>` holds a verified 0444 blob.

    Returns `(blob_path, action, bytes_copied)` where `action` is one of
    `'cached'`, `'hardlinked'`, or `'copied'`.
    """
    sha = expected_sha256.lower()
    blob = cas_blob_path(cas_root, sha)
    if blob.is_file():
        if verify_existing:
            _, _, actual = file_hashes(blob)
            if actual != sha:
                raise ValueError(f"Corrupt CAS blob {blob}: sha256 {actual} != {sha}")
        if (blob.stat().st_mode & 0o777) != 0o444:
            os.chmod(blob, 0o444)
        return blob, "cached", 0

    blob.parent.mkdir(parents=True, exist_ok=True)
    cas_dev = os.stat(blob.parent).st_dev

    available: list[Path] = []
    for cand in sources:
        try:
            if cand.is_file():
                available.append(cand.resolve())
        except OSError:
            continue
    if not available:
        raise FileNotFoundError(
            f"Cannot ingest sha256:{sha[:12]} into {cas_root}: no source exists among {[str(s) for s in sources]}"
        )

    # Prefer a source on the same filesystem (either hardlinkable or fast local copy)
    same_fs = [p for p in available if os.stat(p).st_dev == cas_dev]
    chosen = same_fs[0] if same_fs else available[0]

    hardlink_roots = tuple(r.resolve() for r in allow_hardlink_roots)
    can_hardlink = os.stat(chosen).st_dev == cas_dev and any(
        chosen.is_relative_to(root) for root in hardlink_roots
    )
    tmp = blob.with_name(f".{sha}.{os.getpid()}.tmp")
    if tmp.exists() or tmp.is_symlink():
        tmp.unlink()

    if can_hardlink:
        if not (already_verified and chosen in already_verified):
            _, _, actual = file_hashes(chosen)
            if actual != sha:
                raise ValueError(f"{chosen}: sha256 {actual} != expected {sha}")
        os.link(chosen, tmp)
        os.chmod(tmp, 0o444)
        os.replace(tmp, blob)
        return blob, "hardlinked", 0

    h_sha = hashlib.sha256()
    nbytes = 0
    try:
        with chosen.open("rb") as src_f, tmp.open("wb") as dst_f:
            while chunk := src_f.read(4 * 1024 * 1024):
                dst_f.write(chunk)
                h_sha.update(chunk)
                nbytes += len(chunk)
        actual = h_sha.hexdigest()
        if actual != sha:
            raise ValueError(f"{chosen}: sha256 {actual} != expected {sha}")
        os.chmod(tmp, 0o444)
        os.replace(tmp, blob)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    return blob, "copied", nbytes


def link_into_view(blob: Path, dst: Path) -> None:
    """Hardlink a CAS blob into a view directory at `dst` atomically."""
    dst.parent.mkdir(parents=True, exist_ok=True)
    if dst.exists() and not dst.is_symlink():
        st_b = os.stat(blob)
        st_d = os.stat(dst)
        if st_b.st_ino == st_d.st_ino and st_b.st_dev == st_d.st_dev:
            return
    tmp = dst.with_name(f".{dst.name}.{os.getpid()}.tmp")
    if tmp.exists() or tmp.is_symlink():
        tmp.unlink()
    os.link(blob, tmp)
    os.replace(tmp, dst)


def dir_size_bytes(path: Path) -> int:
    total = 0
    for root, _dirs, files in os.walk(path):
        for fname in files:
            p = Path(root) / fname
            try:
                if not p.is_symlink():
                    total += p.stat().st_size
            except OSError:
                pass
    return total


def js_vsac_db_matches(db_path: Path, expected_package_sha256: str) -> bool:
    if not db_path.is_file():
        return False
    try:
        with sqlite3.connect(f"file:{db_path.resolve()}?mode=ro", uri=True) as db:
            row = db.execute(
                "SELECT value FROM vsac_settings WHERE key = 'snapshot_package_sha256'"
            ).fetchone()
            return bool(row and row[0] == expected_package_sha256)
    except sqlite3.Error:
        return False


def build_js_vsac_db(snapshot_dir: Path, out_db: Path) -> tuple[bool, int]:
    """Build a read-only JS `VSACValueSetProvider` SQLite DB (`vsac-valuesets.db`)
    from a `fhirsmith-next-vsac-snapshot/1` directory.

    Matches `tx/vs/vs-database.js` `create()` + `upsertValueSet()` + `_checkFinal()`
    so JS loads `internal:vsac=vsac` in `cluster: "follower"` mode (read-only,
    <0.1s startup, 64 MB LRU cache, zero network, exact prod search/precedence).

    Returns `(was_built, bytes_size)`.
    """
    snap = snapshot_dir.resolve()
    receipt = json.loads((snap / "snapshot.json").read_text())
    pkg_sha = receipt["package_sha256"]
    if js_vsac_db_matches(out_db, pkg_sha):
        return False, out_db.stat().st_size

    out_db.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_db.with_name(f".{out_db.name}.{os.getpid()}.tmp")
    tmp.unlink(missing_ok=True)
    pkg_dir = snap / "package"
    now_s = int(time.time())

    try:
        conn = sqlite3.connect(str(tmp))
        try:
            conn.executescript(
                """
                PRAGMA journal_mode = OFF;
                PRAGMA synchronous = OFF;
                PRAGMA temp_store = MEMORY;
                CREATE TABLE valuesets (
                    id TEXT PRIMARY KEY,
                    url TEXT,
                    version TEXT,
                    date TEXT,
                    description TEXT,
                    effectivePeriod_start TEXT,
                    effectivePeriod_end TEXT,
                    expansion_identifier TEXT,
                    name TEXT,
                    publisher TEXT,
                    status TEXT,
                    title TEXT,
                    content TEXT NOT NULL,
                    content_hash TEXT,
                    last_seen INTEGER DEFAULT (strftime('%s', 'now')),
                    date_first_seen INTEGER DEFAULT (strftime('%s', 'now'))
                );
                CREATE TABLE valueset_identifiers (
                    valueset_id TEXT,
                    system TEXT,
                    value TEXT,
                    use_code TEXT,
                    type_system TEXT,
                    type_code TEXT,
                    FOREIGN KEY (valueset_id) REFERENCES valuesets(url)
                );
                CREATE TABLE valueset_jurisdictions (
                    valueset_id TEXT,
                    system TEXT,
                    code TEXT,
                    display TEXT,
                    FOREIGN KEY (valueset_id) REFERENCES valuesets(url)
                );
                CREATE TABLE valueset_systems (
                    valueset_id TEXT,
                    system TEXT,
                    version TEXT,
                    FOREIGN KEY (valueset_id) REFERENCES valuesets(url)
                );
                CREATE TABLE vsac_runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    started_at INTEGER NOT NULL,
                    finished_at INTEGER,
                    status TEXT NOT NULL DEFAULT 'running',
                    error_message TEXT,
                    total_fetched INTEGER,
                    total_new INTEGER,
                    total_updated INTEGER
                );
                CREATE TABLE vsac_settings (
                    key TEXT PRIMARY KEY,
                    value TEXT
                );
                CREATE TABLE vsac_events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    timestamp INTEGER NOT NULL,
                    event_type TEXT NOT NULL,
                    url TEXT NOT NULL,
                    version TEXT,
                    detail TEXT
                );
                """
            )

            vs_rows: list[tuple[Any, ...]] = []
            id_rows: list[tuple[Any, ...]] = []
            jur_rows: list[tuple[Any, ...]] = []
            sys_rows: list[tuple[Any, ...]] = []

            def flush_batches() -> None:
                if vs_rows:
                    conn.executemany(
                        """
                        INSERT OR REPLACE INTO valuesets (
                            id, url, version, date, description,
                            effectivePeriod_start, effectivePeriod_end,
                            expansion_identifier, name, publisher, status, title,
                            content, content_hash, last_seen, date_first_seen
                        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        vs_rows,
                    )
                    vs_rows.clear()
                if id_rows:
                    conn.executemany(
                        """
                        INSERT INTO valueset_identifiers (
                            valueset_id, system, value, use_code, type_system, type_code
                        ) VALUES (?, ?, ?, ?, ?, ?)
                        """,
                        id_rows,
                    )
                    id_rows.clear()
                if jur_rows:
                    conn.executemany(
                        """
                        INSERT INTO valueset_jurisdictions (
                            valueset_id, system, code, display
                        ) VALUES (?, ?, ?, ?)
                        """,
                        jur_rows,
                    )
                    jur_rows.clear()
                if sys_rows:
                    conn.executemany(
                        """
                        INSERT INTO valueset_systems (valueset_id, system, version)
                        VALUES (?, ?, ?)
                        """,
                        sys_rows,
                    )
                    sys_rows.clear()

            conn.execute("BEGIN")
            count = 0
            for entry in sorted(pkg_dir.iterdir(), key=lambda p: p.name):
                if not (entry.name.startswith("ValueSet-") and entry.name.endswith(".json")):
                    continue
                raw = entry.read_bytes()
                vs = json.loads(raw)
                vs_id = vs.get("id")
                vs_url = vs.get("url")
                if not vs_id or not vs_url:
                    continue
                content = raw.decode("utf-8").strip()
                content_hash = hashlib.sha256(content.encode("utf-8")).hexdigest()
                eff = vs.get("effectivePeriod") or {}
                exp = vs.get("expansion") or {}
                vs_rows.append(
                    (
                        vs_id,
                        vs_url,
                        vs.get("version"),
                        vs.get("date"),
                        vs.get("description"),
                        eff.get("start"),
                        eff.get("end"),
                        exp.get("identifier"),
                        vs.get("name"),
                        vs.get("publisher"),
                        vs.get("status"),
                        vs.get("title"),
                        content,
                        content_hash,
                        now_s,
                        now_s,
                    )
                )
                idents = vs.get("identifier")
                if idents:
                    if not isinstance(idents, list):
                        idents = [idents]
                    for ident in idents:
                        codings = (ident.get("type") or {}).get("coding") or []
                        t_sys = codings[0].get("system") if codings else None
                        t_code = codings[0].get("code") if codings else None
                        id_rows.append(
                            (
                                vs_id,
                                ident.get("system"),
                                ident.get("value"),
                                ident.get("use"),
                                t_sys,
                                t_code,
                            )
                        )
                for jur in vs.get("jurisdiction") or []:
                    for coding in jur.get("coding") or []:
                        jur_rows.append(
                            (
                                vs_id,
                                coding.get("system"),
                                coding.get("code"),
                                coding.get("display"),
                            )
                        )
                for inc in (vs.get("compose") or {}).get("include") or []:
                    if inc.get("system"):
                        sys_rows.append((vs_id, inc["system"], inc.get("version")))
                count += 1
                if len(vs_rows) >= 2000:
                    flush_batches()

            flush_batches()
            conn.executemany(
                "INSERT OR REPLACE INTO vsac_settings (key, value) VALUES (?, ?)",
                [
                    ("generation", "1"),
                    ("snapshot_package_sha256", pkg_sha),
                ],
            )
            conn.execute(
                """
                INSERT INTO vsac_runs (started_at, finished_at, status, total_fetched, total_new, total_updated)
                VALUES (?, ?, 'ok', ?, ?, 0)
                """,
                (now_s, now_s, count, count),
            )
            conn.commit()
            conn.executescript(
                """
                CREATE INDEX idx_events_timestamp ON vsac_events(timestamp);
                CREATE INDEX idx_valuesets_url ON valuesets(url, version);
                CREATE INDEX idx_valuesets_version ON valuesets(version);
                CREATE INDEX idx_valuesets_status ON valuesets(status);
                CREATE INDEX idx_valuesets_name ON valuesets(name);
                CREATE INDEX idx_valuesets_title ON valuesets(title);
                CREATE INDEX idx_valuesets_publisher ON valuesets(publisher);
                CREATE INDEX idx_valuesets_last_seen ON valuesets(last_seen);
                CREATE INDEX idx_valuesets_date_first_seen ON valuesets(date_first_seen);
                CREATE INDEX idx_identifiers_system ON valueset_identifiers(system);
                CREATE INDEX idx_identifiers_value ON valueset_identifiers(value);
                CREATE INDEX idx_jurisdictions_system ON valueset_jurisdictions(system);
                CREATE INDEX idx_jurisdictions_code ON valueset_jurisdictions(code);
                CREATE INDEX idx_systems_system ON valueset_systems(system, version);
                PRAGMA journal_mode = DELETE;
                """
            )
        finally:
            conn.close()
        os.chmod(tmp, 0o444)
        os.replace(tmp, out_db)
        return True, out_db.stat().st_size
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise


def warm_js_package_caches(
    manifest_cfg: dict[str, Any],
    manifest_dir: Path,
    js_checkout: Path,
    cache_root: Path,
) -> dict[str, Any]:
    """Pre-warm JS `.valuesets-2.db` and `.conceptmaps-2.db` for every npm package in manifest_cfg.

    Each `<cache_root>/<pkg_name>/` holds a `package` symlink pointing to the real package's
    `package/` dir plus the built SQLite caches, so `js_oracle.py`'s `copy_reflink` copies
    only the symlink and 1-2 SQLite files instead of re-parsing thousands of JSON files per boot.
    """
    cache_root.mkdir(parents=True, exist_ok=True)
    pkgs: dict[str, Path] = {}

    def collect(ref: Any) -> None:
        if isinstance(ref, dict):
            if "vsac_snapshot" in ref:
                return
            if "source" in ref:
                collect(ref["source"])
                return
            raw = ref.get("path")
        elif isinstance(ref, str):
            raw = ref
        else:
            return
        if not raw:
            return
        p = (manifest_dir / raw).resolve()
        if p.is_dir() and (p / "package/package.json").is_file():
            pkgs[p.name] = p

    for key in ("r3_resources", "resources", "r5_resources", "r6_resources"):
        for entry in manifest_cfg.get(key, []):
            collect(entry)

    targets: list[list[str]] = []
    for pkg_name, pkg_dir in sorted(pkgs.items()):
        tdir = cache_root / pkg_name
        tdir.mkdir(parents=True, exist_ok=True)
        atomic_symlink(tdir / "package", (pkg_dir / "package").resolve())
        targets.append([pkg_name, str(tdir.resolve())])

    if not targets:
        return {"packages": 0, "warmed": 0, "cached": 0}

    js_script = r"""
const { PackageContentLoader } = require('./library/fhir/package-manager');
const { PackageValueSetProvider } = require('./tx/vs/vs-package');
const { PackageConceptMapProvider } = require('./tx/cm/cm-package');
const { PACKAGE_CACHE_VERSION } = require('./tx/library/package-cache-version');

(async () => {
  const targets = JSON.parse(process.argv[1]);
  const results = [];
  for (const [name, folder] of targets) {
    const t0 = Date.now();
    const loader = new PackageContentLoader(folder);
    const vs = new PackageValueSetProvider(loader);
    const cm = new PackageConceptMapProvider(loader);
    const vsReady = (await vs.database.exists()) && (await vs.database.isComplete(PACKAGE_CACHE_VERSION));
    const cmReady = (await cm.database.exists()) && (await cm.database.isComplete(PACKAGE_CACHE_VERSION));
    if (vsReady && cmReady) {
      await vs.database.close().catch(() => {});
      if (cm.database && cm.database.close) await cm.database.close().catch(() => {});
      results.push({ name, status: 'cached', ms: Date.now() - t0 });
      continue;
    }
    await loader.initialize();
    if (!vsReady) {
      await vs.initialize();
    }
    await vs.close().catch(() => {});
    if (!cmReady) {
      await cm.initialize();
    }
    if (cm.database && cm.database.close) await cm.database.close().catch(() => {});
    results.push({ name, status: 'warmed', ms: Date.now() - t0 });
  }
  console.log('WARM_RESULT:' + JSON.stringify(results));
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
"""
    tmp = Path(tempfile.mkdtemp(prefix="prod-vocab-warm-js-"))
    try:
        env = dict(os.environ, FHIRSMITH_DATA_DIR=str(tmp), NODE_ENV="production")
        proc = subprocess.run(
            [
                str(harness_paths.node_bin()),
                "--max-old-space-size=8192",
                "-e",
                js_script,
                json.dumps(targets),
            ],
            cwd=str(js_checkout.resolve()),
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    results: list[dict[str, Any]] = []
    for line in proc.stdout.splitlines():
        if line.startswith("WARM_RESULT:"):
            results = json.loads(line[len("WARM_RESULT:") :])
            break
    warmed = [r for r in results if r["status"] == "warmed"]
    cached = [r for r in results if r["status"] == "cached"]
    for r in warmed:
        print(f"  [warm-js] {r['name']} ({r['ms'] / 1000:.1f}s)", flush=True)
    return {
        "packages": len(results),
        "warmed": len(warmed),
        "cached": len(cached),
        "details": results,
    }


def find_ssd_vsac_with_digest(pkg_sha: str, search_roots: list[Path], ssd_dev: int) -> Path | None:
    """Return an existing SSD VSAC snapshot directory whose package_sha256 matches `pkg_sha`."""
    if not pkg_sha:
        return None
    for root in search_roots:
        if not root.is_dir():
            continue
        try:
            if os.stat(root).st_dev != ssd_dev:
                continue
        except OSError:
            continue
        for child in sorted(root.iterdir(), reverse=True):
            receipt = child / "snapshot.json"
            if not receipt.is_file() or not (child / "package").is_dir():
                continue
            try:
                if json.loads(receipt.read_text()).get("package_sha256") == pkg_sha:
                    return child.resolve()
            except (OSError, ValueError):
                continue
    return None


def copy_dir_to_ssd(src: Path, dst: Path, *, marker: str) -> tuple[bool, int]:
    """Copy a package or VSAC snapshot directory onto SSD if not already present and identical."""
    src_real = src.resolve()
    src_marker = src_real / marker
    dst_marker = dst / marker
    if dst.is_dir() and dst_marker.is_file() and src_marker.is_file():
        if dst_marker.read_bytes() == src_marker.read_bytes():
            return False, 0
    dst.parent.mkdir(parents=True, exist_ok=True)
    tmp = dst.with_name(f".{dst.name}.{os.getpid()}.tmp")
    if tmp.exists():
        shutil.rmtree(tmp)
    try:
        shutil.copytree(src_real, tmp)
        nbytes = dir_size_bytes(tmp)
        if dst.exists():
            old = dst.with_name(f".{dst.name}.{os.getpid()}.old")
            if old.exists():
                shutil.rmtree(old)
            os.replace(dst, old)
            try:
                os.replace(tmp, dst)
            finally:
                shutil.rmtree(old, ignore_errors=True)
        else:
            os.replace(tmp, dst)
        return True, nbytes
    except BaseException:
        shutil.rmtree(tmp, ignore_errors=True)
        raise


def parse_library_yaml(path: Path) -> dict[str, Any]:
    """Parse tx.fhir.org.yml (uses PyYAML when installed, minimal fallback otherwise)."""
    text = path.read_text()
    try:
        import yaml  # type: ignore

        data = yaml.safe_load(text) or {}
        return {
            "base_url": ((data.get("base") or {}).get("url") or "").rstrip("/"),
            "sources": list(data.get("sources") or []),
            "ignored": list(data.get("ignored") or []),
        }
    except ImportError:
        base_url = ""
        sources: list[str] = []
        ignored: list[str] = []
        section: str | None = None
        for raw in text.splitlines():
            line = raw.split("#", 1)[0].rstrip()
            if not line.strip():
                continue
            if not line[0].isspace():
                key = line.split(":", 1)[0].strip()
                section = key
                continue
            stripped = line.strip()
            if section == "base" and stripped.startswith("url:"):
                base_url = stripped.split(":", 1)[1].strip().strip("'\"").rstrip("/")
            elif section == "sources" and stripped.startswith("- "):
                sources.append(stripped[2:].strip().strip("'\""))
            elif section == "ignored" and stripped.startswith("- "):
                ignored.append(stripped[2:].strip().strip("'\""))
        return {"base_url": base_url, "sources": sources, "ignored": ignored}


def parse_source_entry(source: str) -> tuple[str, str, bool, str | None]:
    """Match JS tx/library.js #parseSource: type[!]:details[=prefix]."""
    if ":" not in source:
        raise ValueError(f"Invalid library source: {source!r}")
    kind, rest = source.split(":", 1)
    is_default = kind.endswith("!")
    if is_default:
        kind = kind[:-1]
    prefix: str | None = None
    if "=" in rest:
        rest, prefix = rest.rsplit("=", 1)
    return kind, rest, is_default, prefix


def file_hashes(path: Path) -> tuple[int, str, str]:
    real = path.resolve()
    h_md5 = hashlib.md5()
    h_sha = hashlib.sha256()
    with real.open("rb") as f:
        while chunk := f.read(4 * 1024 * 1024):
            h_md5.update(chunk)
            h_sha.update(chunk)
    return real.stat().st_size, h_md5.hexdigest(), h_sha.hexdigest()


class DigestCache:
    def __init__(self, path: Path, *, writable: bool = True):
        self.path = path
        self.writable = writable
        self._data: dict[str, dict[str, Any]] = (
            json.loads(path.read_text()) if path.is_file() else {}
        )
        self._dirty = False

    def hashes(self, path: Path) -> tuple[int, str, str]:
        real = path.resolve()
        st = real.stat()
        key = f"{real}|{st.st_size}|{st.st_mtime_ns}"
        entry = self._data.get(key)
        if entry is None:
            size, md5, sha = file_hashes(real)
            entry = {"size": size, "md5": md5, "sha256": sha}
            self._data[key] = entry
            self._dirty = True
            self.save()
        return int(entry["size"]), str(entry["md5"]), str(entry["sha256"])

    def save(self) -> None:
        if self._dirty and self.writable:
            atomic_write_text(self.path, json.dumps(self._data, indent=2) + "\n")
            self._dirty = False


def t1_meta(path: Path) -> dict[str, Any] | None:
    """Inspect a tx-terminology/1 SQLite file, or return None if not a t1 file."""
    try:
        with sqlite3.connect(f"file:{path.resolve()}?mode=ro", uri=True) as db:
            tables = {
                r[0]
                for r in db.execute(
                    "select name from sqlite_master where type = 'table'"
                )
            }
            if "code_system" not in tables or "meta" not in tables:
                return None
            row = db.execute(
                "select uri, version, concept_count, active_count from code_system where served = 1"
            ).fetchone()
            if not row:
                return None
            uri, ver, n, active = row
            meta = dict(db.execute("select key, value from meta").fetchall())
    except sqlite3.Error:
        return None
    return {
        "uri": uri,
        "version": ver,
        "concepts": n,
        "active": active,
        "format": meta.get("format"),
        "requires": json.loads(meta["requires"]) if "requires" in meta else None,
        "provenance_sources": json.loads(meta["provenance.sources"])
        if "provenance.sources" in meta
        else None,
    }


def parse_gcs_md5(headers: Any) -> str | None:
    """Extract hex MD5 from GCS x-goog-hash header(s)."""
    values = headers.get_all("x-goog-hash") if hasattr(headers, "get_all") else None
    if not values:
        single = headers.get("x-goog-hash")
        values = [single] if single else []
    for val in values:
        for part in val.split(","):
            part = part.strip()
            if part.startswith("md5="):
                raw = base64.b64decode(part[4:].strip())
                return raw.hex()
    return None


def gcs_head(url: str, timeout: float = 30.0) -> tuple[int | None, str | None]:
    req = urllib.request.Request(url, method="HEAD")
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        cl = resp.headers.get("Content-Length")
        return (int(cl) if cl is not None else None), parse_gcs_md5(resp.headers)


def download_gcs_file(url: str, dest: Path, timeout: float = 60.0) -> tuple[int, str, str]:
    """Stream-download a GCS file atomically via .part, verifying Content-Length and MD5."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    part = dest.with_name(f"{dest.name}.part")
    h_md5 = hashlib.md5()
    h_sha = hashlib.sha256()
    written = 0
    print(f"Downloading {url} -> {dest}", flush=True)
    with urllib.request.urlopen(url, timeout=timeout) as resp:
        expected_len = resp.headers.get("Content-Length")
        expected_size = int(expected_len) if expected_len is not None else None
        expected_md5 = parse_gcs_md5(resp.headers)
        with part.open("wb") as out:
            while chunk := resp.read(4 * 1024 * 1024):
                out.write(chunk)
                h_md5.update(chunk)
                h_sha.update(chunk)
                written += len(chunk)
    got_md5 = h_md5.hexdigest()
    if expected_size is not None and written != expected_size:
        part.unlink(missing_ok=True)
        raise RuntimeError(f"{url}: truncated download ({written} != {expected_size})")
    if expected_md5 is not None and got_md5 != expected_md5:
        part.unlink(missing_ok=True)
        raise RuntimeError(f"{url}: MD5 mismatch ({got_md5} != {expected_md5})")
    os.replace(part, dest)
    return written, got_md5, h_sha.hexdigest()


_VER_RE = re.compile(r"^(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:-(.+))?$")


def semver_sort_key(version: str) -> tuple[int, int, int, int, str] | None:
    """Numeric semver key matching FHIR package ordering (stable > prerelease for same M.m.p)."""
    m = _VER_RE.match(version)
    if not m:
        return None
    major = int(m.group(1))
    minor = int(m.group(2) or 0)
    patch = int(m.group(3) or 0)
    pre = m.group(4)
    # Stable (1) beats prerelease (0) for identical M.m.p; higher M.m.p beats lower regardless.
    return (major, minor, patch, 1 if pre is None else 0, pre or "")


def resolve_npm_package(
    pkg_id: str,
    wanted_ver: str | None,
    search_dirs: list[Path],
) -> tuple[str, Path]:
    """Locate `<pkg_id>#<ver>` in search_dirs and verify package/package.json."""
    if wanted_ver:
        spec = f"{pkg_id}#{wanted_ver}"
        for base in search_dirs:
            cand = base / spec
            pj = cand / "package/package.json"
            if pj.is_file():
                meta = json.loads(pj.read_text())
                if meta.get("name") == pkg_id and meta.get("version") == wanted_ver:
                    return spec, cand.resolve()
        raise FileNotFoundError(
            f"Package {spec} not found in {[str(d) for d in search_dirs]}"
        )

    candidates: list[tuple[tuple[int, int, int, int, str], str, Path]] = []
    seen_specs: set[str] = set()
    prefix = f"{pkg_id}#"
    for base in search_dirs:
        if not base.is_dir():
            continue
        for child in base.iterdir():
            if not child.name.startswith(prefix) or child.name in seen_specs:
                continue
            ver = child.name[len(prefix) :]
            key = semver_sort_key(ver)
            if key is None:
                continue
            pj = child / "package/package.json"
            if not pj.is_file():
                continue
            meta = json.loads(pj.read_text())
            if meta.get("name") != pkg_id or meta.get("version") != ver:
                continue
            seen_specs.add(child.name)
            candidates.append((key, child.name, child.resolve()))
    if not candidates:
        raise FileNotFoundError(
            f"No installed version of {pkg_id} found in {[str(d) for d in search_dirs]}"
        )
    candidates.sort(key=lambda item: item[0], reverse=True)
    _, best_spec, best_path = candidates[0]
    return best_spec, best_path


def find_matching_converted_editions(
    editions_dir: Path,
    kind: str,
    native_name: str,
    native_size: int,
    native_sha256: str,
) -> dict[str, tuple[Path, dict[str, Any]]]:
    """Scan editions_dir for tx-terminology/1 files whose provenance matches the native DB."""
    wanted_systems = set(NATIVE_EXPECTED_SYSTEMS[kind])
    found: dict[str, tuple[Path, dict[str, Any]]] = {}
    if not editions_dir.is_dir():
        return found
    for cand in sorted(editions_dir.glob("*.db")):
        info = t1_meta(cand)
        if not info or info["uri"] not in wanted_systems:
            continue
        provs = info.get("provenance_sources") or []
        if not provs:
            continue
        prov = provs[0]
        if (
            prov.get("name") == native_name
            and prov.get("size") == native_size
            and prov.get("sha256") == native_sha256
        ):
            found[info["uri"]] = (cand, info)
    return found


def convert_native_edition(
    tx_import: Path,
    kind: str,
    native_path: Path,
    editions_dir: Path,
) -> None:
    """Invoke tx-import convert to build Rust tx-terminology/1 file(s) from a native DB."""
    if not tx_import.is_file():
        raise FileNotFoundError(
            f"tx-import binary not found at {tx_import}; build with `cargo build --release --bin tx-import`"
        )
    editions_dir.mkdir(parents=True, exist_ok=True)
    if kind == "icd11":
        cmd = [
            str(tx_import),
            "convert",
            "icd11",
            str(native_path),
            str(editions_dir),
            "--upstream-order",
            "-y",
        ]
    else:
        stem = native_path.stem
        if kind == "cpt" and stem.startswith("CodeSystem-"):
            stem = stem[len("CodeSystem-") :]
        dest = editions_dir / f"{stem}-t1.db"
        cmd = [str(tx_import), "convert", kind, str(native_path), str(dest), "-y"]
    print(f"Converting {kind}: {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, check=True)


def find_or_refresh_media_types(
    registries_dir: Path,
    *,
    refresh: bool,
    dry_run: bool,
) -> Path:
    existing = sorted(registries_dir.glob("media-types-*.xml")) if registries_dir.is_dir() else []
    if existing and not refresh:
        return existing[-1]
    if dry_run:
        if existing:
            return existing[-1]
        raise FileNotFoundError(f"No media-types-*.xml in {registries_dir} (dry-run)")
    registries_dir.mkdir(parents=True, exist_ok=True)
    today_target = registries_dir / f"media-types-{datetime.date.today():%Y%m%d}.xml"
    if today_target.is_file():
        return today_target
    print(f"Refreshing IANA media-types registry into {registries_dir}", flush=True)
    subprocess.run(
        [sys.executable, "-I", str(TOOLS / "refresh_media_types.py"), str(registries_dir)],
        check=True,
    )
    refreshed = sorted(registries_dir.glob("media-types-*.xml"))
    if not refreshed:
        raise RuntimeError(f"refresh_media_types.py did not create media-types-*.xml in {registries_dir}")
    return refreshed[-1]


def seed_js_pkgcache(
    js_pkgcache: Path,
    media_types_path: Path,
    pkgwarm_dir: Path | None,
    *,
    dry_run: bool,
) -> None:
    if dry_run:
        return
    js_pkgcache.mkdir(parents=True, exist_ok=True)
    atomic_symlink(js_pkgcache / "media-types.xml", media_types_path.resolve())
    if pkgwarm_dir is not None and pkgwarm_dir.is_dir():
        for name in (
            "hl7.fhir.r3.core#3.0.2",
            "hl7.fhir.r4.core#4.0.1",
            "hl7.fhir.r5.core#5.0.0",
            "hl7.terminology#7.5.0",
        ):
            src = pkgwarm_dir / name
            dst = js_pkgcache / name
            if src.is_dir() and not dst.exists():
                atomic_symlink(dst, src.resolve())


def resolve_cpt_native(
    native_dir: Path,
    details: str,
    explicit_cpt: Path | None,
    *,
    dry_run: bool,
) -> Path:
    if explicit_cpt is not None:
        src = explicit_cpt.resolve()
        if not src.is_file():
            raise FileNotFoundError(f"--cpt file does not exist: {src}")
        dst = native_dir / src.name
        if not dst.exists() and not dry_run:
            native_dir.mkdir(parents=True, exist_ok=True)
            atomic_symlink(dst, src)
        return dst if dst.exists() else src

    # Reuse any existing CodeSystem-cpt*.db in native_dir
    if native_dir.is_dir():
        existing = sorted(native_dir.glob("CodeSystem-cpt*.db"))
        if existing:
            return existing[-1]

    # Check JS_CPT env or fallback names listed in YAML (a|b)
    env_cpt = os.environ.get("JS_CPT", "").strip()
    if env_cpt and Path(env_cpt).is_file():
        src = Path(env_cpt).resolve()
        dst = native_dir / src.name
        if not dst.exists() and not dry_run:
            native_dir.mkdir(parents=True, exist_ok=True)
            atomic_symlink(dst, src)
        return dst if dst.exists() else src

    for part in details.split("|"):
        cand = native_dir / part.strip()
        if cand.is_file():
            return cand

    raise FileNotFoundError(
        f"No CPT native DB found in {native_dir}; pass --cpt /path/to/CodeSystem-cpt-*.db"
    )


def cmd_sync(args: argparse.Namespace) -> int:
    vocab_root = args.vocab_root.resolve()
    js_checkout = args.js_checkout.resolve()
    library_path = (
        args.library.resolve()
        if args.library
        else (js_checkout / "tx/tx.fhir.org.yml").resolve()
    )
    if not library_path.is_file():
        sys.exit(f"Library YAML not found: {library_path}")

    lib = parse_library_yaml(library_path)
    base_url = lib["base_url"]
    if not base_url:
        sys.exit(f"{library_path}: missing base.url")

    editions_dir = vocab_root / "editions"
    native_dir = vocab_root / "native"
    packages_dir = vocab_root / "packages"
    registries_dir = vocab_root / "registries"
    manifests_dir = vocab_root / "manifests"
    supplements_dir = vocab_root / "supplements"
    js_pkgcache_dir = vocab_root / "js-pkgcache"
    rust_pstore_dir = vocab_root / "rust-package-store"
    ref_dir = vocab_root / "ref"

    if not args.dry_run:
        for d in (
            editions_dir,
            native_dir,
            packages_dir,
            registries_dir,
            manifests_dir,
            supplements_dir,
            js_pkgcache_dir,
            rust_pstore_dir,
            ref_dir,
        ):
            d.mkdir(parents=True, exist_ok=True)

    inv_objects: dict[str, dict[str, Any]] = {}
    inv_packages: dict[str, str] = {}
    if args.inventory:
        inv = json.loads(args.inventory.read_text())
        inv_objects = {o["name"]: o for o in inv.get("objects", [])}
        inv_packages = {p["id"]: p["version"] for p in inv.get("packages", [])}

    pkg_overrides: dict[str, str] = dict(inv_packages)
    for spec in args.package_version:
        if "=" not in spec:
            sys.exit(f"--package-version must be PKG=VER, got {spec!r}")
        k, v = spec.split("=", 1)
        pkg_overrides[k.strip()] = v.strip()

    cache = DigestCache(vocab_root / "digest-cache.json", writable=not args.dry_run)
    date_tag = args.date or datetime.date.today().isoformat()

    audit: dict[str, Any] = {
        "date": date_tag,
        "vocab_root": str(vocab_root),
        "library": str(library_path),
        "js_checkout": str(js_checkout),
        "base_url": base_url,
        "source_inventory": str(args.inventory.resolve()) if args.inventory else None,
        "bucket_sqlite_v2": [],
        "converted_editions": [],
        "packages": [],
        "registries": {},
        "vsac_snapshot": None,
        "errors": [],
    }

    editions_manifest: list[dict[str, Any]] = []
    default_versions: dict[str, str] = {"urn:iso:std:iso:3166": "2018"}
    shared_resources: list[Any] = []
    vsac_space = "vsac"

    search_pkg_dirs = [packages_dir, args.fhir_packages.resolve()]

    for entry in lib["sources"]:
        kind, details, is_default, prefix = parse_source_entry(entry)

        if kind == "internal":
            if details == "vsac":
                vsac_space = prefix or "vsac"
            continue
        if kind == "ucum":
            continue

        if kind in SQLITE_V2_KINDS:
            filename = details
            p = editions_dir / filename
            if not p.is_file():
                if args.no_download or args.dry_run:
                    audit["errors"].append(f"Missing bucket sqlite-v2 edition: {p}")
                    continue
                download_gcs_file(f"{base_url}/{filename}", p)
            size, md5, sha = cache.hashes(p)
            expected = inv_objects.get(filename)
            bucket_ok: bool | None = None
            if expected and expected.get("md5"):
                bucket_ok = size == expected.get("bytes") and md5 == expected.get("md5")
                if not bucket_ok:
                    audit["errors"].append(
                        f"{filename}: mismatch vs inventory (got size={size} md5={md5}, "
                        f"expected size={expected.get('bytes')} md5={expected.get('md5')})"
                    )
            elif args.check_remote:
                r_size, r_md5 = gcs_head(f"{base_url}/{filename}")
                bucket_ok = (r_size is None or size == r_size) and (
                    r_md5 is None or md5 == r_md5
                )
                if not bucket_ok:
                    audit["errors"].append(
                        f"{filename}: mismatch vs GCS HEAD (got size={size} md5={md5}, "
                        f"remote size={r_size} md5={r_md5})"
                    )
            info = t1_meta(p)
            if info is None:
                audit["errors"].append(f"{p}: not a valid tx-terminology/1 SQLite file")
                continue
            if is_default:
                default_versions[info["uri"]] = info["version"]
            audit["bucket_sqlite_v2"].append(
                {
                    "name": filename,
                    "source": entry,
                    "path": str(p),
                    "bytes": size,
                    "md5": md5,
                    "sha256": sha,
                    "is_default": is_default,
                    "matches_bucket": bucket_ok,
                    **info,
                }
            )
            editions_manifest.append({"path": str(p), "sha256": sha})
            continue

        if kind in NATIVE_KINDS:
            if kind == "cpt":
                try:
                    nat_p = resolve_cpt_native(
                        native_dir, details, args.cpt, dry_run=args.dry_run
                    )
                except FileNotFoundError as exc:
                    audit["errors"].append(str(exc))
                    continue
            else:
                nat_p = native_dir / details
                if not nat_p.is_file():
                    if args.no_download or args.dry_run:
                        audit["errors"].append(f"Missing native JS DB: {nat_p}")
                        continue
                    download_gcs_file(f"{base_url}/{details}", nat_p)

            nat_name = nat_p.name
            nat_size, nat_md5, nat_sha = cache.hashes(nat_p)
            expected = inv_objects.get(nat_name)
            bucket_ok = None
            if expected and expected.get("md5"):
                bucket_ok = nat_size == expected.get("bytes") and nat_md5 == expected.get("md5")
                if not bucket_ok:
                    audit["errors"].append(
                        f"{nat_name}: native DB mismatch vs inventory (md5={nat_md5})"
                    )
            elif args.check_remote and kind != "cpt":
                r_size, r_md5 = gcs_head(f"{base_url}/{nat_name}")
                bucket_ok = (r_size is None or nat_size == r_size) and (
                    r_md5 is None or nat_md5 == r_md5
                )
                if not bucket_ok:
                    audit["errors"].append(
                        f"{nat_name}: native DB mismatch vs GCS HEAD (md5={nat_md5})"
                    )

            wanted_systems = NATIVE_EXPECTED_SYSTEMS[kind]
            matched = find_matching_converted_editions(
                editions_dir, kind, nat_name, nat_size, nat_sha
            )
            if len(matched) < len(wanted_systems):
                if args.no_convert or args.dry_run:
                    missing_sys = [s for s in wanted_systems if s not in matched]
                    audit["errors"].append(
                        f"{nat_name}: missing/stale converted t1 edition(s) for {missing_sys}"
                    )
                    continue
                convert_native_edition(args.tx_import, kind, nat_p, editions_dir)
                matched = find_matching_converted_editions(
                    editions_dir, kind, nat_name, nat_size, nat_sha
                )
                if len(matched) < len(wanted_systems):
                    missing_sys = [s for s in wanted_systems if s not in matched]
                    audit["errors"].append(
                        f"{nat_name}: conversion did not produce matching provenance for {missing_sys}"
                    )
                    continue

            for sys_uri in wanted_systems:
                t1_p, info = matched[sys_uri]
                t1_size, t1_md5, t1_sha = cache.hashes(t1_p)
                if is_default:
                    default_versions[info["uri"]] = info["version"]
                rec: dict[str, Any] = {
                    "kind": kind,
                    "t1_name": t1_p.name,
                    "native_name": nat_name,
                    "t1_path": str(t1_p),
                    "native_path": str(nat_p.resolve()),
                    "t1_bytes": t1_size,
                    "t1_md5": t1_md5,
                    "t1_sha256": t1_sha,
                    "native_bytes": nat_size,
                    "native_md5": nat_md5,
                    "native_sha256": nat_sha,
                    "provenance_matches_native": True,
                    "native_matches_bucket": bucket_ok,
                    **info,
                }
                if kind == "cpt":
                    rec["note"] = (
                        "Local UMLS CPT DB; prod CodeSystem-cpt.db is private/not in public bucket"
                    )
                audit["converted_editions"].append(rec)
                ed_entry: dict[str, Any] = {"path": str(t1_p), "sha256": t1_sha}
                explicit_id = NATIVE_EXPLICIT_IDS.get(kind)
                if explicit_id:
                    ed_entry["id"] = explicit_id
                editions_manifest.append(ed_entry)
            continue

        if kind == "npm":
            if "#" in details:
                pkg_id, pkg_ver = details.split("#", 1)
            else:
                pkg_id = details
                pkg_ver = pkg_overrides.get(pkg_id)
            try:
                spec, pkg_path = resolve_npm_package(pkg_id, pkg_ver, search_pkg_dirs)
            except FileNotFoundError as exc:
                audit["errors"].append(str(exc))
                continue
            audit["packages"].append(
                {"spec": spec, "space": prefix, "path": str(pkg_path)}
            )
            if prefix:
                shared_resources.append({"source": str(pkg_path), "space": prefix})
            else:
                shared_resources.append(str(pkg_path))
            continue

    # Core packages (R3 + R4 + R5). Note: core packages already contain ValueSet-ucum-common,
    # and Rust/JS builtins already bundle ISO 3166 (2018) and M49, so do NOT emit standalone
    # duplicates of those files.
    core_entries: dict[str, str] = {}
    for rel, pkg_id, default_ver in (
        ("r3", "hl7.fhir.r3.core", "3.0.2"),
        ("r4", "hl7.fhir.r4.core", "4.0.1"),
        ("r5", "hl7.fhir.r5.core", "5.0.0"),
    ):
        ver = pkg_overrides.get(pkg_id, default_ver)
        try:
            spec, pkg_path = resolve_npm_package(pkg_id, ver, search_pkg_dirs)
        except FileNotFoundError as exc:
            audit["errors"].append(str(exc))
            continue
        audit["packages"].append({"spec": spec, "space": "core", "path": str(pkg_path)})
        core_entries[rel] = str(pkg_path)

    # Optional VSAC snapshot
    vsac_entry: dict[str, Any] | None = None
    if not args.no_vsac:
        snap_candidate = (
            args.vsac_snapshot.resolve()
            if args.vsac_snapshot
            else (vocab_root / "vsac/latest")
        )
        if snap_candidate.exists():
            snap_dir = snap_candidate.resolve()
            receipt_path = snap_dir / "snapshot.json"
            pkg_sub = snap_dir / "package"
            if receipt_path.is_file() and pkg_sub.is_dir():
                receipt = json.loads(receipt_path.read_text())
                vsac_entry = {"vsac_snapshot": str(snap_dir), "space": vsac_space}
                audit["vsac_snapshot"] = {
                    "path": str(snap_dir),
                    "space": vsac_space,
                    "name": receipt.get("name"),
                    "canonicals": receipt.get("canonicals"),
                    "versions": receipt.get("versions"),
                    "watermark": receipt.get("watermark"),
                    "package_sha256": receipt.get("package_sha256"),
                }
            elif args.vsac_snapshot:
                audit["errors"].append(
                    f"Invalid --vsac-snapshot (missing snapshot.json or package/): {snap_dir}"
                )
        elif args.vsac_snapshot:
            audit["errors"].append(f"--vsac-snapshot does not exist: {snap_candidate}")

    # Registries
    def verified_file(path: Path) -> dict[str, str]:
        _, _, sha = cache.hashes(path)
        return {"path": str(path.resolve()), "sha256": sha}

    js_data = js_checkout / "tx/data"
    ucum_common_stu3 = REPO / "state/ucum-common-stu3.json"
    lang_dat = js_data / "lang.dat"
    ucum_essence = js_data / "ucum-essence.xml"
    for req_file in (ucum_common_stu3, lang_dat, ucum_essence):
        if not req_file.is_file():
            audit["errors"].append(f"Missing required registry file: {req_file}")

    try:
        media_types_path = find_or_refresh_media_types(
            registries_dir,
            refresh=args.refresh_media_types,
            dry_run=args.dry_run,
        )
    except Exception as exc:  # noqa: BLE001
        audit["errors"].append(f"Media types registry error: {exc}")
        media_types_path = None

    if audit["errors"]:
        print("ERRORS:", file=sys.stderr)
        for e in audit["errors"]:
            print("  -", e, file=sys.stderr)
        return 1

    assert media_types_path is not None
    reg_entries = {
        "ucum_common_enumeration": verified_file(ucum_common_stu3),
        "language_registry": verified_file(lang_dat),
        "media_type_registry": verified_file(media_types_path),
        "ucum_essence": verified_file(ucum_essence),
    }
    audit["registries"] = reg_entries

    # Ingest verified DB blobs + pinned media-types XML into cold CAS (hardlinking same-FS files)
    cold_cas_summary: dict[str, Any] | None = None
    if not args.dry_run and not args.no_cas and args.cold_cas is not None:
        cold_cas = args.cold_cas.resolve()
        cas_blobs: list[tuple[Path, str]] = []
        seen_shas: set[str] = set()
        for rec in audit["bucket_sqlite_v2"]:
            if rec["sha256"] not in seen_shas:
                seen_shas.add(rec["sha256"])
                cas_blobs.append((Path(rec["path"]), rec["sha256"]))
        for rec in audit["converted_editions"]:
            if rec["t1_sha256"] not in seen_shas:
                seen_shas.add(rec["t1_sha256"])
                cas_blobs.append((Path(rec["t1_path"]), rec["t1_sha256"]))
            if rec["native_sha256"] not in seen_shas:
                seen_shas.add(rec["native_sha256"])
                cas_blobs.append((Path(rec["native_path"]), rec["native_sha256"]))
        mt_sha = reg_entries["media_type_registry"]["sha256"]
        if mt_sha not in seen_shas:
            seen_shas.add(mt_sha)
            cas_blobs.append((media_types_path, mt_sha))

        counts = {"cached": 0, "hardlinked": 0, "copied": 0}
        copied_bytes = 0
        for src_path, sha in cas_blobs:
            real_src = src_path.resolve()
            _, action, nbytes = cas_ingest(
                [real_src],
                sha,
                cold_cas,
                allow_hardlink_roots=(vocab_root, cold_cas),
                already_verified={real_src},
            )
            counts[action] += 1
            copied_bytes += nbytes
        cold_cas_summary = {
            "root": str(cold_cas),
            "blobs": len(cas_blobs),
            **counts,
            "copied_bytes": copied_bytes,
        }
        audit["cold_cas"] = cold_cas_summary

    # Seed js-pkgcache
    pkgwarm = args.js_pkgwarm
    if pkgwarm is None:
        default_warm = harness_paths.fhirsmith_scratch() / "runs/sync-aad63954/pkgwarm"
        if default_warm.is_dir():
            pkgwarm = default_warm
    seed_js_pkgcache(js_pkgcache_dir, media_types_path, pkgwarm, dry_run=args.dry_run)

    r3_resources: list[Any] = [core_entries["r3"], *shared_resources]
    r4_resources: list[Any] = [core_entries["r4"], *shared_resources]
    r5_resources: list[Any] = [core_entries["r5"], *shared_resources]
    if vsac_entry is not None:
        r3_resources.append(vsac_entry)
        r4_resources.append(vsac_entry)
        r5_resources.append(vsac_entry)

    manifest = {
        "listen": args.listen,
        "fhirsmith_expansion_order": True,
        "errors_for_invalid_codes": False,
        "session_db": ":memory:",
        **reg_entries,
        "supplement_index_dir": str(supplements_dir),
        "global_supplements": list(DEFAULT_GLOBAL_SUPPLEMENTS),
        "ignored": list(lib["ignored"]),
        "default_code_system_versions": default_versions,
        "editions": editions_manifest,
        "r3_resources": r3_resources,
        "resources": r4_resources,
        "r5_resources": r5_resources,
    }

    manifest_path = manifests_dir / f"tx-fhir-org-{date_tag}.json"
    audit_path = manifests_dir / f"tx-fhir-org-{date_tag}.audit.json"
    current_link = manifests_dir / "current.json"

    if not args.dry_run:
        atomic_write_text(audit_path, json.dumps(audit, indent=2) + "\n")
        atomic_write_text(manifest_path, json.dumps(manifest, indent=2) + "\n")
        atomic_symlink(current_link, manifest_path.name)
        cache.save()

    vsac_note = (
        f"yes ({audit['vsac_snapshot']['name']}, {audit['vsac_snapshot']['versions']} versions)"
        if audit["vsac_snapshot"]
        else "no"
    )
    print(
        f"Editions: {len(audit['bucket_sqlite_v2'])} bucket sqlite-v2 + "
        f"{len(audit['converted_editions'])} converted/native"
    )
    print(f"Packages: {len(audit['packages'])} verified (incl. R3/R4/R5 core)")
    print(f"Media types: {media_types_path.name} ({reg_entries['media_type_registry']['sha256'][:12]}...)")
    print(f"VSAC snapshot: {vsac_note}")
    if cold_cas_summary is not None:
        print(
            f"Cold CAS ({cold_cas_summary['root']}): {cold_cas_summary['cached']} cached, "
            f"{cold_cas_summary['hardlinked']} hardlinked, {cold_cas_summary['copied']} copied "
            f"({format_bytes(cold_cas_summary['copied_bytes'])})"
        )
    if args.dry_run:
        print(f"DRY-RUN OK (would write {manifest_path} and update {current_link})")
    else:
        print(f"OK: wrote {manifest_path}, {audit_path}, updated {current_link} -> {manifest_path.name}")
    return 0


# ---------------------------------------------------------------------------
# hydrate subcommand (two-tier CAS -> SSD view)
# ---------------------------------------------------------------------------


def _find_native_source_candidates(
    name: str,
    sha256: str,
    *,
    cold_cas: Path | None,
    search_dirs: list[Path],
) -> list[Path]:
    cands: list[Path] = []
    for d in search_dirs:
        p = d / name
        if p.is_file():
            cands.append(p)
    if cold_cas is not None:
        cb = cas_blob_path(cold_cas, sha256)
        if cb.is_file():
            cands.append(cb)
    return cands


def resolve_manifest_arg(raw: Path | str | None, vocab_root: Path) -> Path:
    """Resolve a manifest argument: explicit path, 'prod'/'current', 'gate', or stem in <vocab-root>/manifests/."""
    manifests_dir = vocab_root / "manifests"
    if raw is None:
        return (manifests_dir / "current.json").resolve()
    text = str(raw).strip()
    if not text or text in ("prod", "current"):
        return (manifests_dir / "current.json").resolve()
    p = Path(text)
    if p.is_file():
        return p.resolve()
    if text == "gate":
        for name in ("gate-t269.json", "gate.json"):
            cand = manifests_dir / name
            if cand.is_file():
                return cand.resolve()
    for cand in (manifests_dir / text, manifests_dir / f"{text}.json"):
        if cand.is_file():
            return cand.resolve()
    return p.resolve()


def cmd_hydrate(args: argparse.Namespace) -> int:
    vocab_root = args.vocab_root.resolve()
    raw_manifest = args.manifest or getattr(args, "target", None)
    manifest_in = resolve_manifest_arg(raw_manifest, vocab_root)
    if not manifest_in.is_file():
        sys.exit(f"Manifest not found: {manifest_in}")

    ssd_root = args.ssd_root.resolve()
    cold_cas = args.cold_cas.resolve() if args.cold_cas else None
    cfg = json.loads(manifest_in.read_text())
    view_name = args.view_name or cfg.get("name") or manifest_in.stem
    view = ssd_root / "views" / view_name

    if cfg.get("schema") == "tx-cas-editions/1":
        view_editions = view / "editions"
        view_fixtures = view_editions / "fixtures"
        (ssd_root / "sha256").mkdir(parents=True, exist_ok=True)
        view_editions.mkdir(parents=True, exist_ok=True)
        view_fixtures.mkdir(parents=True, exist_ok=True)
        cached = copied = 0
        copied_bytes = 0
        for entry in cfg.get("editions", []):
            sha = entry["sha256"].lower()
            sources = []
            if cold_cas:
                sources.append(cas_blob_path(cold_cas, sha))
            blob, action, nbytes = cas_ingest(
                sources,
                sha,
                ssd_root,
                verify_existing=bool(getattr(args, "verify_cas", False)),
            )
            if action == "cached":
                cached += 1
            else:
                copied += 1
                copied_bytes += nbytes
            dst = view_editions / entry["name"]
            if dst.exists() or dst.is_symlink():
                if dst.stat().st_ino != blob.stat().st_ino:
                    dst.unlink()
                    os.link(blob, dst)
            else:
                os.link(blob, dst)
        for alias, target_name in cfg.get("fixtures", {}).items():
            atomic_symlink(view_fixtures / alias, f"../{target_name}")
        atomic_write_text(view / "manifest.json", json.dumps(cfg, indent=2) + "\n")
        if not getattr(args, "no_current", False):
            atomic_symlink(ssd_root / "gate-editions", f"views/{view_name}/editions")
            atomic_symlink(ssd_root / "gate-manifest.json", f"views/{view_name}/manifest.json")
        print(
            f"Hydrated editions view {view} ({len(cfg.get('editions', []))} editions, "
            f"{len(cfg.get('fixtures', {}))} fixtures; cached={cached}, copied={copied} "
            f"[{format_bytes(copied_bytes)}])"
        )
        return 0

    view_editions = view / "editions"
    view_native = view / "native"
    view_registries = view / "registries"
    view_packages = view / "packages"
    view_pkgcache = view / "js-pkgcache"
    view_pstore = view / "rust-package-store"
    view_supplements = view / "supplements"
    for d in (
        ssd_root / "sha256",
        view_editions,
        view_native,
        view_registries,
        view_packages,
        view_pkgcache,
        view_pstore,
        view_supplements,
    ):
        d.mkdir(parents=True, exist_ok=True)

    ssd_dev = os.stat(ssd_root).st_dev
    manifest_dir = manifest_in.parent

    stats = {
        "blobs_cached": 0,
        "blobs_cached_bytes": 0,
        "blobs_copied": 0,
        "blobs_copied_bytes": 0,
        "dirs_cached": 0,
        "dirs_copied": 0,
        "dirs_copied_bytes": 0,
    }
    processed_shas: set[str] = set()

    def hydrate_blob(
        sources: list[Path],
        sha256: str,
        dst: Path,
        *,
        label: str,
    ) -> Path:
        sha = sha256.lower()
        cands = list(sources)
        if cold_cas is not None:
            cb = cas_blob_path(cold_cas, sha)
            if cb.is_file():
                cands.append(cb)
        blob, action, nbytes = cas_ingest(
            cands,
            sha,
            ssd_root,
            allow_hardlink_roots=(ssd_root,),
            verify_existing=args.verify_cas,
        )
        if sha not in processed_shas:
            processed_shas.add(sha)
            if action == "copied":
                stats["blobs_copied"] += 1
                stats["blobs_copied_bytes"] += nbytes
                print(f"  [copy] {label} ({format_bytes(nbytes)}) -> ssd cas {sha[:12]}", flush=True)
            else:
                stats["blobs_cached"] += 1
                stats["blobs_cached_bytes"] += blob.stat().st_size
        link_into_view(blob, dst)
        return blob

    # 1. Editions + provenance native DBs (only for systems JS loads via native providers)
    import js_oracle  # noqa: E402

    native_uris = set(js_oracle.NATIVE) | set(js_oracle.NATIVE_OPTIONAL)
    native_search_dirs = [
        vocab_root / "native",
        manifest_dir.parent / "native",
        *js_oracle._source_dirs(),
    ]
    seen_natives: set[tuple[str, str]] = set()
    new_editions: list[dict[str, Any]] = []
    for ref in cfg.get("editions", []):
        if isinstance(ref, str):
            raw_path = Path(ref)
            src_path = (manifest_dir / raw_path).resolve()
            _, _, sha = file_hashes(src_path)
            entry: dict[str, Any] = {"path": str(src_path), "sha256": sha}
        else:
            entry = dict(ref)
            raw_path = Path(entry["path"])
            src_path = (manifest_dir / raw_path).resolve()
            sha = entry.get("sha256") or file_hashes(src_path)[2]
            entry["sha256"] = sha
        dst = view_editions / raw_path.name
        blob = hydrate_blob([src_path], sha, dst, label=f"edition/{raw_path.name}")
        entry["path"] = str(dst)
        new_editions.append(entry)

        info = t1_meta(blob)
        if info and info.get("uri") in native_uris and info.get("provenance_sources"):
            for prov in info["provenance_sources"]:
                pname = prov.get("name")
                psha = prov.get("sha256")
                if not pname or not psha:
                    continue
                key = (pname, psha.lower())
                if key in seen_natives:
                    continue
                seen_natives.add(key)
                nat_cands = _find_native_source_candidates(
                    pname,
                    psha,
                    cold_cas=cold_cas,
                    search_dirs=native_search_dirs,
                )
                hydrate_blob(nat_cands, psha, view_native / pname, label=f"native/{pname}")
    cfg["editions"] = new_editions

    # 2. Registries
    hydrated_media_types: Path | None = None
    for reg_key in (
        "ucum_common_enumeration",
        "language_registry",
        "media_type_registry",
        "ucum_essence",
    ):
        reg = cfg.get(reg_key)
        if not reg:
            continue
        if isinstance(reg, str):
            raw_path = Path(reg)
            src_path = (manifest_dir / raw_path).resolve()
            sha = file_hashes(src_path)[2]
            new_reg: dict[str, Any] = {"sha256": sha}
        else:
            new_reg = dict(reg)
            raw_path = Path(new_reg["path"])
            src_path = (manifest_dir / raw_path).resolve()
            sha = new_reg.get("sha256") or file_hashes(src_path)[2]
            new_reg["sha256"] = sha
        dst = view_registries / raw_path.name
        hydrate_blob([src_path], sha, dst, label=f"registry/{raw_path.name}")
        new_reg["path"] = str(dst)
        cfg[reg_key] = new_reg
        if reg_key == "media_type_registry":
            hydrated_media_types = dst

    # 3. Resources (keep SSD-resident ~/.fhir packages in place; copy HDD packages & VSAC onto SSD)
    hydrated_dirs: dict[Path, Path] = {}
    hydrated_vsac_snaps: list[Path] = []

    def hydrate_resource_entry(ref: Any) -> Any:
        if isinstance(ref, dict) and "vsac_snapshot" in ref:
            snap = (manifest_dir / ref["vsac_snapshot"]).resolve()
            if os.stat(snap).st_dev == ssd_dev:
                ssd_snap = snap
            else:
                if snap not in hydrated_dirs:
                    receipt_path = snap / "snapshot.json"
                    pkg_sha = (
                        json.loads(receipt_path.read_text()).get("package_sha256", "")
                        if receipt_path.is_file()
                        else ""
                    )
                    reused = find_ssd_vsac_with_digest(
                        pkg_sha,
                        [ssd_root / "vsac", REPO / "state/vsac/snapshots"],
                        ssd_dev,
                    )
                    if reused is not None:
                        stats["dirs_cached"] += 1
                        hydrated_dirs[snap] = reused
                    else:
                        dst = ssd_root / "vsac" / snap.name
                        copied, nbytes = copy_dir_to_ssd(snap, dst, marker="snapshot.json")
                        if copied:
                            stats["dirs_copied"] += 1
                            stats["dirs_copied_bytes"] += nbytes
                            print(f"  [copy] vsac/{snap.name} ({format_bytes(nbytes)}) -> {dst}", flush=True)
                        else:
                            stats["dirs_cached"] += 1
                        hydrated_dirs[snap] = dst
                ssd_snap = hydrated_dirs[snap]
            if ssd_snap not in hydrated_vsac_snaps:
                hydrated_vsac_snaps.append(ssd_snap)
            return {**ref, "vsac_snapshot": str(ssd_snap)}

        if isinstance(ref, dict) and "source" in ref:
            return {**ref, "source": hydrate_resource_entry(ref["source"])}

        if isinstance(ref, dict) and "path" in ref:
            raw_path = Path(ref["path"])
            src_path = (manifest_dir / raw_path).resolve()
            if src_path.is_dir():
                new_p = hydrate_pkg_dir(src_path)
                return {**ref, "path": str(new_p)}
            sha = ref.get("sha256") or file_hashes(src_path)[2]
            dst = view_registries / raw_path.name
            hydrate_blob([src_path], sha, dst, label=f"file/{raw_path.name}")
            return {**ref, "path": str(dst), "sha256": sha}

        if isinstance(ref, str):
            raw_path = Path(ref)
            src_path = (manifest_dir / raw_path).resolve()
            if src_path.is_dir():
                return str(hydrate_pkg_dir(src_path))
            sha = file_hashes(src_path)[2]
            dst = view_registries / raw_path.name
            hydrate_blob([src_path], sha, dst, label=f"file/{raw_path.name}")
            return {"path": str(dst), "sha256": sha}

        return ref

    def hydrate_pkg_dir(src_dir: Path) -> Path:
        if os.stat(src_dir).st_dev == ssd_dev:
            return src_dir
        if src_dir not in hydrated_dirs:
            dst = view_packages / src_dir.name
            copied, nbytes = copy_dir_to_ssd(src_dir, dst, marker="package/package.json")
            if copied:
                stats["dirs_copied"] += 1
                stats["dirs_copied_bytes"] += nbytes
                print(f"  [copy] package/{src_dir.name} ({format_bytes(nbytes)}) -> {dst}", flush=True)
            else:
                stats["dirs_cached"] += 1
            hydrated_dirs[src_dir] = dst
        return hydrated_dirs[src_dir]

    for key in ("r3_resources", "resources", "r5_resources", "r6_resources"):
        if key in cfg and cfg[key]:
            cfg[key] = [hydrate_resource_entry(e) for e in cfg[key]]

    # 4. Seed view/js-pkgcache on SSD + pre-warm all JS package caches + set supplement_index_dir
    pkgwarm = args.js_pkgwarm
    if pkgwarm is None:
        default_warm = harness_paths.fhirsmith_scratch() / "runs/sync-aad63954/pkgwarm"
        if default_warm.is_dir():
            pkgwarm = default_warm
    if hydrated_media_types is not None:
        seed_js_pkgcache(view_pkgcache, hydrated_media_types, pkgwarm, dry_run=False)

    shared_js_pkgcache = ssd_root / "js-pkgcache"
    warm_summary: dict[str, Any] | None = None
    if not args.no_warm_js:
        js_checkout = args.js_checkout.resolve()
        if not js_checkout.is_dir():
            sys.exit(f"JS checkout not found for warm-js-cache: {js_checkout}")
        warm_summary = warm_js_package_caches(cfg, view, js_checkout, shared_js_pkgcache)
        for child in sorted(shared_js_pkgcache.iterdir()):
            if child.is_dir():
                atomic_symlink(view_pkgcache / child.name, child.resolve())

    # Pre-warm JS read-only VSAC SQLite DB (internal:vsac=vsac follower mode) on SSD
    for snap in hydrated_vsac_snaps:
        receipt_path = snap / "snapshot.json"
        if receipt_path.is_file():
            pkg_sha = json.loads(receipt_path.read_text()).get("package_sha256", "")
            js_vsac_db = ssd_root / "vsac" / f"js-vsac-{pkg_sha[:16]}.db"
            t0 = time.monotonic()
            built, db_bytes = build_js_vsac_db(snap, js_vsac_db)
            if built:
                print(
                    f"  [vsac-db] built {js_vsac_db.name} ({format_bytes(db_bytes)}) "
                    f"in {time.monotonic() - t0:.1f}s",
                    flush=True,
                )
            atomic_symlink(view_pkgcache / "vsac-valuesets.db", js_vsac_db.resolve())

    cfg["supplement_index_dir"] = str(view_supplements)

    view_manifest = view / "manifest.json"
    atomic_write_text(view_manifest, json.dumps(cfg, indent=2) + "\n")
    current_link = ssd_root / "current.json"
    atomic_symlink(current_link, Path("views") / view_name / "manifest.json")

    print(
        f"SSD CAS ({ssd_root}): "
        f"{stats['blobs_cached']} blobs cached ({format_bytes(stats['blobs_cached_bytes'])}), "
        f"{stats['blobs_copied']} blobs copied ({format_bytes(stats['blobs_copied_bytes'])})"
    )
    if stats["dirs_copied"] or stats["dirs_cached"]:
        print(
            f"SSD dirs: {stats['dirs_cached']} cached, "
            f"{stats['dirs_copied']} copied ({format_bytes(stats['dirs_copied_bytes'])})"
        )
    if warm_summary is not None:
        print(
            f"JS pkgcache ({shared_js_pkgcache}): "
            f"{warm_summary['cached']} cached, {warm_summary['warmed']} warmed "
            f"({warm_summary['packages']} packages)"
        )
    print(f"View:    {view}")
    print(f"Current: {current_link} -> views/{view_name}/manifest.json")
    return 0


def cmd_warm_js_cache(args: argparse.Namespace) -> int:
    ssd_root = args.ssd_root.resolve()
    manifest_path = (
        args.manifest.resolve()
        if args.manifest
        else (ssd_root / "current.json").resolve()
    )
    if not manifest_path.is_file():
        sys.exit(f"Manifest not found: {manifest_path}")
    cfg = json.loads(manifest_path.read_text())
    cache_root = args.cache_dir.resolve() if args.cache_dir else (ssd_root / "js-pkgcache")
    summary = warm_js_package_caches(
        cfg, manifest_path.parent, args.js_checkout.resolve(), cache_root
    )
    view_pkgcache = manifest_path.parent / "js-pkgcache"
    if view_pkgcache.is_dir():
        for child in sorted(cache_root.iterdir()):
            if child.is_dir():
                atomic_symlink(view_pkgcache / child.name, child.resolve())
    print(
        f"JS pkgcache ({cache_root}): {summary['cached']} cached, "
        f"{summary['warmed']} warmed ({summary['packages']} packages)"
    )
    return 0


# ---------------------------------------------------------------------------
# verify subcommand
# ---------------------------------------------------------------------------


def get_json(port: int, path: str, timeout: int = 30) -> tuple[int, dict[str, Any]]:
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        c.request("GET", path, headers={"Accept": "application/fhir+json"})
        r = c.getresponse()
        raw = r.read()
        return r.status, json.loads(raw)
    finally:
        c.close()


def tc_map(tc: dict[str, Any]) -> dict[str, set[str]]:
    out: dict[str, set[str]] = {}
    if tc.get("resourceType") == "Parameters":
        cur: str | None = None
        for p in tc.get("parameter", []):
            name = p.get("name")
            if name == "system":
                cur = p.get("valueUri") or p.get("valueString")
                if cur:
                    out.setdefault(cur, set())
            elif name == "version" and cur is not None:
                out[cur].add(p.get("valueCode") or p.get("valueString") or "")
        for vers in out.values():
            if not vers:
                vers.add("")
        return out
    for cs in tc.get("codeSystem", []):
        uri = cs.get("uri")
        if not uri:
            continue
        vers = {v.get("code", "") for v in cs.get("version", [])}
        out.setdefault(uri, set()).update(vers or {""})
    return out


def tc_defaults(tc: dict[str, Any]) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {}
    for cs in tc.get("codeSystem", []):
        uri = cs.get("uri")
        if not uri:
            continue
        defs = [v.get("code", "") for v in cs.get("version", []) if v.get("isDefault")]
        if defs:
            out[uri] = sorted(defs)
    return out


def compare_tc(
    name_a: str, map_a: dict[str, set[str]], name_b: str, map_b: dict[str, set[str]]
) -> dict[str, Any]:
    only_a = sorted(set(map_a) - set(map_b))
    only_b = sorted(set(map_b) - set(map_a))
    ver_diff = {}
    for u in sorted(set(map_a) & set(map_b)):
        if map_a[u] != map_b[u]:
            ver_diff[u] = {name_a: sorted(map_a[u]), name_b: sorted(map_b[u])}
    return {
        f"count_{name_a}": len(map_a),
        f"count_{name_b}": len(map_b),
        f"only_{name_a}_count": len(only_a),
        f"only_{name_a}_sample": only_a[:15],
        f"only_{name_b}_count": len(only_b),
        f"only_{name_b}_sample": only_b[:15],
        "version_diff_count": len(ver_diff),
        "version_diffs": ver_diff,
    }


def extract_probe_summary(status: int, body: dict[str, Any]) -> dict[str, Any]:
    s: dict[str, Any] = {"status": status, "type": body.get("resourceType")}
    if body.get("resourceType") == "Parameters":
        for p in body.get("parameter", []):
            name = p.get("name")
            if name in ("version", "display", "result", "code"):
                for k, v in p.items():
                    if k.startswith("value"):
                        s[name] = v
    elif body.get("resourceType") == "Bundle":
        s["total"] = body.get("total")
    return s


def load_or_fetch_prod_tc(ref_dir: Path, rel: str, *, fetch_live: bool) -> dict[str, Any] | None:
    snap_path = ref_dir / f"tx-fhir-org-{rel}-tc.json"
    if fetch_live or not snap_path.is_file():
        url = f"https://tx.fhir.org/{rel}/metadata?mode=terminology"
        try:
            req = urllib.request.Request(url, headers={"Accept": "application/fhir+json"})
            with urllib.request.urlopen(req, timeout=30) as resp:
                data = resp.read()
            tc = json.loads(data)
            ref_dir.mkdir(parents=True, exist_ok=True)
            atomic_write_text(snap_path, json.dumps(tc, indent=2) + "\n")
            return tc
        except Exception as exc:  # noqa: BLE001
            print(f"Warning: could not fetch {url}: {exc}", file=sys.stderr)
            if not snap_path.is_file():
                return None
    return json.loads(snap_path.read_text())


def sample_vsac_probe(manifest_cfg: dict[str, Any]) -> tuple[str, str, dict[str, str]] | None:
    for ref in manifest_cfg.get("resources", []):
        if isinstance(ref, dict) and "vsac_snapshot" in ref:
            snap = Path(ref["vsac_snapshot"]).resolve()
            idx_path = snap / "package/.index.json"
            if not idx_path.is_file():
                return None
            idx = json.loads(idx_path.read_text())
            for row in idx.get("files", []):
                if row.get("resourceType") == "ValueSet" and row.get("url"):
                    return ("vsac-snapshot-search", "ValueSet", {"url": row["url"]})
    return None


def start_rust_server(
    rust_bin: Path,
    manifest_path: Path,
    vocab_root: Path,
    workdir: Path,
) -> tuple[subprocess.Popen[bytes], int, float]:
    port = free_port()
    cfg = json.loads(manifest_path.read_text())
    cfg["listen"] = f"127.0.0.1:{port}"
    cfg.pop("ecosystem", None)
    cfg["hgvs_validation_url"] = None
    m = workdir / "rust-manifest.json"
    m.write_text(json.dumps(cfg, indent=2))
    env = dict(
        os.environ,
        FHIRSMITH_PACKAGE_STORE_DIR=str(vocab_root / "rust-package-store"),
        ECOSYSTEM_REGISTRY_URL="off",
    )
    t0 = time.monotonic()
    log = workdir / "rust.log"
    with log.open("w") as f:
        proc = subprocess.Popen(
            [str(rust_bin), "--manifest", str(m)],
            cwd=REPO,
            env=env,
            stdout=f,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
    wait_ready(port, "r4", proc, log_path=log, timeout_s=360)
    return proc, port, round(time.monotonic() - t0, 1)


def start_js_server(
    rel: str,
    manifest_path: Path,
    js_checkout: Path,
    vocab_root: Path,
    workdir: Path,
) -> tuple[subprocess.Popen[bytes], int, float]:
    port = free_port()
    native_dir = vocab_root / "native"
    env = dict(
        os.environ,
        JS_RELEASE=rel,
        JS_PACKAGE_CACHE=str(vocab_root / "js-pkgcache"),
        JS_NATIVE_DIRS=str(native_dir),
        JS_NATIVE_UNII_OMOP="1",
        JS_CONCEPT_MAP_VS_MATCHING="false",
    )
    env.setdefault("JS_CACHE_MAX_CONCEPTS", "400000")
    env.setdefault("JS_CACHE_MAX_TOTAL_CONCEPTS", "16000000")
    if "JS_CPT" not in env and native_dir.is_dir():
        cpts = sorted(native_dir.glob("CodeSystem-cpt*.db"))
        if cpts:
            env["JS_CPT"] = str(cpts[-1].resolve())
    t0 = time.monotonic()
    log = workdir / f"js-{rel}.log"
    with log.open("w") as f:
        proc = subprocess.Popen(
            [
                sys.executable,
                str(TOOLS / "gate/js405.py"),
                str(port),
                str(workdir / f"js-{rel}"),
                str(manifest_path),
                str(js_checkout),
            ],
            cwd=REPO,
            env=env,
            stdout=f,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
    wait_ready(port, rel, proc, log_path=log, timeout_s=360)
    return proc, port, round(time.monotonic() - t0, 1)


def resolve_runtime_root(manifest_path: Path, vocab_root: Path) -> Path:
    """If manifest_path lives inside a hydrated SSD view, use its sibling dirs."""
    parent = manifest_path.resolve().parent
    if (
        (parent / "native").is_dir()
        and (parent / "js-pkgcache").is_dir()
        and (parent / "rust-package-store").is_dir()
    ):
        return parent
    return vocab_root


def cmd_verify(args: argparse.Namespace) -> int:
    vocab_root = args.vocab_root.resolve()
    manifest_path = (
        args.manifest.resolve()
        if args.manifest
        else (vocab_root / "manifests/current.json").resolve()
    )
    runtime_root = resolve_runtime_root(manifest_path, vocab_root)
    js_checkout = args.js_checkout.resolve()
    rust_bin = args.rust_bin.resolve()
    ref_dir = args.ref_dir.resolve() if args.ref_dir else (vocab_root / "ref")

    for label, p in (
        ("manifest", manifest_path),
        ("js_checkout", js_checkout),
        ("rust_bin", rust_bin),
    ):
        if not p.exists():
            sys.exit(f"{label} does not exist: {p}")

    manifest_cfg = json.loads(manifest_path.read_text())
    probes = list(PROBES)
    vsac_probe = sample_vsac_probe(manifest_cfg)
    if vsac_probe is not None:
        probes.append(vsac_probe)

    workdir = Path(tempfile.mkdtemp(prefix="prod-vocab-verify-"))
    report: dict[str, Any] = {
        "manifest": str(manifest_path),
        "runtime_root": str(runtime_root),
        "js_checkout": str(js_checkout),
        "rust_bin": str(rust_bin),
        "releases": {},
        "probes": [],
    }
    rust_proc = None
    probe_diffs = 0
    try:
        rust_proc, rust_port, rust_s = start_rust_server(
            rust_bin, manifest_path, runtime_root, workdir
        )
        print(f"Rust ready in {rust_s}s on :{rust_port}", flush=True)
        report["rust_startup_s"] = rust_s

        for rel in args.releases:
            js_proc, js_port, js_s = start_js_server(
                rel, manifest_path, js_checkout, runtime_root, workdir
            )
            print(f"JS ({rel}) ready in {js_s}s on :{js_port}", flush=True)
            try:
                _, rust_tc = get_json(rust_port, f"/{rel}/metadata?mode=terminology")
                _, js_tc = get_json(js_port, f"/{rel}/metadata?mode=terminology")
                prod_tc = load_or_fetch_prod_tc(ref_dir, rel, fetch_live=args.fetch_live)

                rm, jm = tc_map(rust_tc), tc_map(js_tc)
                rd, jd = tc_defaults(rust_tc), tc_defaults(js_tc)
                pm = tc_map(prod_tc) if prod_tc else {}
                pd = tc_defaults(prod_tc) if prod_tc else {}

                key_check = {
                    u: {
                        "prod": sorted(pm.get(u, [])),
                        "js": sorted(jm.get(u, [])),
                        "rust": sorted(rm.get(u, [])),
                        "defaults": {"prod": pd.get(u), "js": jd.get(u), "rust": rd.get(u)},
                    }
                    for u in KEY_SYSTEMS
                }

                rel_report: dict[str, Any] = {
                    "js_startup_s": js_s,
                    "rust_vs_js": compare_tc("rust", rm, "js", jm),
                    "key_systems": key_check,
                }
                if prod_tc is not None:
                    rel_report["js_vs_prod"] = compare_tc("js", jm, "prod", pm)
                    rel_report["rust_vs_prod"] = compare_tc("rust", rm, "prod", pm)
                report["releases"][rel] = rel_report
                print(
                    f"[{rel}] CS counts: prod={len(pm)} js={len(jm)} rust={len(rm)} | "
                    f"rust_vs_js only_rust={len(set(rm) - set(jm))} only_js={len(set(jm) - set(rm))} "
                    f"ver_diff={rel_report['rust_vs_js']['version_diff_count']}",
                    flush=True,
                )

                if rel == "r4":
                    for label, op, params in probes:
                        q = urllib.parse.urlencode(params)
                        rs, rb = get_json(rust_port, f"/r4/{op}?{q}")
                        js_st, jb = get_json(js_port, f"/r4/{op}?{q}")
                        rsum = extract_probe_summary(rs, rb)
                        jsum = extract_probe_summary(js_st, jb)
                        same = rsum == jsum
                        if not same:
                            probe_diffs += 1
                        report["probes"].append(
                            {"name": label, "same": same, "rust": rsum, "js": jsum}
                        )
                        mark = "OK" if same else "DIFF"
                        print(f"  probe {mark:4} {label:25} rust={rsum} js={jsum}", flush=True)
            finally:
                stop_proc_group(js_proc)
                shutil.rmtree(workdir / f"js-{rel}/terminology-cache", ignore_errors=True)
    finally:
        if rust_proc is not None:
            stop_proc_group(rust_proc)
        shutil.rmtree(workdir, ignore_errors=True)

    out_path = (
        args.out.resolve()
        if args.out
        else (vocab_root / "manifests/verify-alignment-report.json")
    )
    atomic_write_text(out_path, json.dumps(report, indent=2) + "\n")
    print(f"Probes: {len(report['probes']) - probe_diffs}/{len(report['probes'])} identical")
    print(f"Wrote {out_path}", flush=True)
    if args.strict and probe_diffs:
        return 1
    return 0


def _iter_cas_blobs(cas_root: Path) -> list[tuple[str, Path, os.stat_result]]:
    """Return [(sha256, path, stat)] for all 64-hex blobs under <cas_root>/sha256/<aa>/<sha>."""
    sha_root = cas_root / "sha256"
    if not sha_root.is_dir():
        return []
    out: list[tuple[str, Path, os.stat_result]] = []
    for prefix in sorted(sha_root.iterdir()):
        if not prefix.is_dir() or len(prefix.name) != 2:
            continue
        for entry in sorted(prefix.iterdir()):
            name = entry.name.lower()
            if len(name) == 64 and entry.is_file() and not entry.is_symlink():
                try:
                    st = entry.stat()
                except OSError:
                    continue
                out.append((name, entry, st))
    return out


def _dir_non_cas_bytes(root: Path, cas_inodes: set[tuple[int, int]]) -> tuple[int, set[tuple[int, int]]]:
    """Walk `root`, returning (non_cas_unique_bytes, referenced_cas_inodes)."""
    non_cas_seen: set[tuple[int, int]] = set()
    ref_cas: set[tuple[int, int]] = set()
    non_cas_bytes = 0
    if not root.exists():
        return 0, ref_cas
    for dirpath, _dirnames, filenames in os.walk(root):
        for fn in filenames:
            p = Path(dirpath) / fn
            if p.is_symlink():
                continue
            try:
                st = p.lstat()
            except OSError:
                continue
            key = (st.st_dev, st.st_ino)
            if key in cas_inodes:
                ref_cas.add(key)
            elif key not in non_cas_seen:
                non_cas_seen.add(key)
                non_cas_bytes += st.st_size
    return non_cas_bytes, ref_cas


def _top_level_view_symlinks(ssd_root: Path) -> dict[str, list[str]]:
    """Map view_name -> list of top-level symlink names in ssd_root pointing into views/<view_name>."""
    out: dict[str, list[str]] = {}
    views_dir = ssd_root / "views"
    if not ssd_root.is_dir():
        return out
    for entry in sorted(ssd_root.iterdir()):
        if not entry.is_symlink():
            continue
        try:
            target = entry.resolve()
            rel = target.relative_to(views_dir.resolve())
        except Exception:
            continue
        if rel.parts:
            out.setdefault(rel.parts[0], []).append(entry.name)
    return out


def _cold_blob_ok(
    sha: str,
    expected_size: int,
    cold_cas: Path | None,
    *,
    verify_hash: bool = False,
) -> tuple[bool, str]:
    if cold_cas is None:
        return False, "no cold CAS configured"
    if not (cold_cas / "sha256").is_dir():
        return False, f"cold CAS not mounted/present at {cold_cas}"
    cold_path = cas_blob_path(cold_cas, sha)
    if not cold_path.is_file():
        return False, f"missing from cold CAS ({cold_path})"
    try:
        cst = cold_path.stat()
    except OSError as exc:
        return False, f"cannot stat cold blob: {exc}"
    if cst.st_size != expected_size:
        return False, f"cold size mismatch ({cst.st_size} != {expected_size})"
    if verify_hash:
        with cold_path.open("rb") as fh:
            actual = hashlib.file_digest(fh, "sha256").hexdigest()
        if actual != sha:
            return False, f"cold sha256 mismatch ({actual[:12]} != {sha[:12]})"
    return True, "ok"


def _resolve_evict_views(names: list[str], ssd_root: Path, evict_all: bool) -> list[str]:
    views_dir = ssd_root / "views"
    existing = (
        sorted(p.name for p in views_dir.iterdir() if p.is_dir())
        if views_dir.is_dir()
        else []
    )
    if evict_all:
        return existing
    if not names:
        sys.exit("Specify one or more view names (e.g. 'gate', 'prod', 'gate-t269') or --all")
    symlinks = _top_level_view_symlinks(ssd_root)
    alias_to_view: dict[str, str] = {}
    for vname, links in symlinks.items():
        if "current.json" in links:
            alias_to_view["prod"] = vname
            alias_to_view["current"] = vname
        if "gate-editions" in links or "gate-manifest.json" in links:
            alias_to_view["gate"] = vname
    resolved: list[str] = []
    for raw in names:
        vname = alias_to_view.get(raw, raw)
        if vname not in existing:
            avail = ", ".join(existing) if existing else "(none)"
            sys.exit(f"Unknown SSD view {raw!r}. Hydrated views: {avail}")
        if vname not in resolved:
            resolved.append(vname)
    return resolved


def cmd_status(args: argparse.Namespace) -> int:
    ssd_root = args.ssd_root.resolve()
    cold_cas = args.cold_cas.resolve() if args.cold_cas else None
    vocab_root = args.vocab_root.resolve()

    ssd_blobs = _iter_cas_blobs(ssd_root)
    ssd_blob_by_key = {(st.st_dev, st.st_ino): (sha, p, st) for sha, p, st in ssd_blobs}
    cas_inodes = set(ssd_blob_by_key.keys())
    ssd_total_bytes = sum(st.st_size for _, _, st in ssd_blobs)
    orphan_blobs = [(sha, p, st) for sha, p, st in ssd_blobs if st.st_nlink <= 1]
    orphan_bytes = sum(st.st_size for _, _, st in orphan_blobs)

    cold_blobs = _iter_cas_blobs(cold_cas) if (cold_cas and cold_cas.is_dir()) else []
    cold_bytes = sum(st.st_size for _, _, st in cold_blobs)
    cold_shas = {sha for sha, _, _ in cold_blobs}

    views_dir = ssd_root / "views"
    view_names = (
        sorted(p.name for p in views_dir.iterdir() if p.is_dir())
        if views_dir.is_dir()
        else []
    )
    symlinks = _top_level_view_symlinks(ssd_root)

    view_info: dict[str, tuple[int, set[tuple[int, int]]]] = {}
    inode_view_count: dict[tuple[int, int], int] = {}
    for vname in view_names:
        non_cas_b, ref_inodes = _dir_non_cas_bytes(views_dir / vname, cas_inodes)
        view_info[vname] = (non_cas_b, ref_inodes)
        for key in ref_inodes:
            inode_view_count[key] = inode_view_count.get(key, 0) + 1

    print(f"Cold CAS ({cold_cas}): {len(cold_blobs)} blobs, {format_bytes(cold_bytes)}")
    print(
        f"Hot SSD CAS ({ssd_root}): {len(ssd_blobs)} blobs, {format_bytes(ssd_total_bytes)} "
        f"(unreferenced: {len(orphan_blobs)} blobs, {format_bytes(orphan_bytes)})"
    )

    print("\nHydrated SSD views:")
    if not view_names:
        print("  (none)")
    for vname in view_names:
        non_cas_b, ref_inodes = view_info[vname]
        logical_cas_b = sum(ssd_blob_by_key[k][2].st_size for k in ref_inodes)
        unique_cas_b = sum(
            ssd_blob_by_key[k][2].st_size
            for k in ref_inodes
            if inode_view_count.get(k, 0) == 1
        )
        unarchived = sum(
            1 for k in ref_inodes if ssd_blob_by_key[k][0] not in cold_shas
        )
        links = ", ".join(symlinks.get(vname, []))
        link_str = f" [{links}]" if links else ""
        warn_str = f"  WARNING: {unarchived} blob(s) not in cold CAS!" if unarchived else ""
        print(
            f"  {vname}{link_str}\n"
            f"    CAS blobs: {len(ref_inodes)} ({format_bytes(logical_cas_b)} logical, "
            f"{format_bytes(unique_cas_b)} unique) + non-CAS files: {format_bytes(non_cas_b)} "
            f"-> evict reclaims ~{format_bytes(unique_cas_b + non_cas_b)}{warn_str}"
        )

    for extra_name in ("js-pkgcache", "vsac"):
        extra_dir = ssd_root / extra_name
        if extra_dir.is_dir():
            eb, _ = _dir_non_cas_bytes(extra_dir, cas_inodes)
            print(f"  shared {extra_name}/: {format_bytes(eb)}")

    manifests_dir = vocab_root / "manifests"
    if manifests_dir.is_dir():
        manifests = sorted(
            p
            for p in manifests_dir.iterdir()
            if p.is_file()
            and not p.is_symlink()
            and p.name.endswith(".json")
            and not p.name.endswith(".audit.json")
            and not p.name.endswith("-report.json")
        )
        if manifests:
            print(f"\nAvailable manifests in {manifests_dir}:")
            for mp in manifests:
                stem = mp.stem
                state = "HYDRATED" if stem in view_names else "cold-only"
                print(f"  {stem:32s} [{state}]  -> hydrate: python3 tools/prod_vocab.py hydrate {stem}")
    return 0


def cmd_gc(args: argparse.Namespace) -> int:
    ssd_root = args.ssd_root.resolve()
    cold_cas = args.cold_cas.resolve() if args.cold_cas else None
    dry_run = bool(getattr(args, "dry_run", False))
    verify_hash = bool(getattr(args, "verify_cold_hash", False))
    force = bool(getattr(args, "force", False))

    ssd_blobs = _iter_cas_blobs(ssd_root)
    orphans = [(sha, p, st) for sha, p, st in ssd_blobs if st.st_nlink <= 1]
    if not orphans:
        print(f"GC ({ssd_root}): 0 unreferenced blobs.")
        return 0

    reclaimed = 0
    removed = 0
    skipped: list[tuple[str, str]] = []
    for sha, p, st in orphans:
        if not force:
            ok, reason = _cold_blob_ok(sha, st.st_size, cold_cas, verify_hash=verify_hash)
            if not ok:
                skipped.append((sha, reason))
                continue
        if not dry_run:
            p.unlink()
            try:
                p.parent.rmdir()
            except OSError:
                pass
        removed += 1
        reclaimed += st.st_size

    verb = "Would remove" if dry_run else "Removed"
    print(f"GC ({ssd_root}): {verb} {removed} unreferenced blob(s), {format_bytes(reclaimed)}.")
    if skipped:
        print(
            f"Skipped {len(skipped)} unarchived blob(s) (pass --force or archive to cold CAS first):",
            file=sys.stderr,
        )
        for sha, reason in skipped[:10]:
            print(f"  {sha[:12]}: {reason}", file=sys.stderr)
        return 1
    return 0


def cmd_evict(args: argparse.Namespace) -> int:
    ssd_root = args.ssd_root.resolve()
    cold_cas = args.cold_cas.resolve() if args.cold_cas else None
    dry_run = bool(args.dry_run)
    force = bool(args.force)
    archive_missing = bool(args.archive_missing)
    verify_hash = bool(args.verify_cold_hash)

    targets = _resolve_evict_views(args.views, ssd_root, args.all)
    if not targets:
        print(f"No hydrated SSD views under {ssd_root / 'views'}.")
        return 0

    ssd_blobs = _iter_cas_blobs(ssd_root)
    ssd_blob_by_key = {(st.st_dev, st.st_ino): (sha, p, st) for sha, p, st in ssd_blobs}
    cas_inodes = set(ssd_blob_by_key.keys())

    views_dir = ssd_root / "views"
    all_views = sorted(p.name for p in views_dir.iterdir() if p.is_dir()) if views_dir.is_dir() else []
    surviving_inodes: set[tuple[int, int]] = set()
    for vname in all_views:
        if vname not in targets:
            _, ref_inodes = _dir_non_cas_bytes(views_dir / vname, cas_inodes)
            surviving_inodes |= ref_inodes

    evicted_non_cas_bytes = 0
    evicted_cas_inodes: set[tuple[int, int]] = set()
    for vname in targets:
        ncb, ref_inodes = _dir_non_cas_bytes(views_dir / vname, cas_inodes)
        evicted_non_cas_bytes += ncb
        evicted_cas_inodes |= ref_inodes

    # Blobs that will lose their last view reference when `targets` are removed
    doomed_inodes = evicted_cas_inodes - surviving_inodes
    if not force:
        missing: list[tuple[str, Path, int, str]] = []
        for key in sorted(doomed_inodes):
            sha, p, st = ssd_blob_by_key[key]
            ok, reason = _cold_blob_ok(sha, st.st_size, cold_cas, verify_hash=verify_hash)
            if not ok:
                missing.append((sha, p, st.st_size, reason))
        if missing:
            if archive_missing and cold_cas is not None and not dry_run:
                print(
                    f"Archiving {len(missing)} unarchived blob(s) to cold CAS ({cold_cas}) before eviction...",
                    flush=True,
                )
                for sha, p, _sz, _reason in missing:
                    cas_ingest([p], sha, cold_cas)
            else:
                print(
                    f"Refusing to evict {', '.join(targets)}: {len(missing)} blob(s) are not archived in cold CAS ({cold_cas}):",
                    file=sys.stderr,
                )
                for sha, _p, sz, reason in missing[:10]:
                    print(f"  {sha[:12]} ({format_bytes(sz)}): {reason}", file=sys.stderr)
                print(
                    "Pass --archive-missing to copy them to cold CAS first, or --force to delete anyway.",
                    file=sys.stderr,
                )
                return 1

    symlinks = _top_level_view_symlinks(ssd_root)
    links_to_remove: list[Path] = []
    for vname in targets:
        for lname in symlinks.get(vname, []):
            links_to_remove.append(ssd_root / lname)

    doomed_bytes = sum(ssd_blob_by_key[k][2].st_size for k in doomed_inodes)
    if dry_run:
        print(f"[dry-run] Would evict view(s): {', '.join(targets)}")
        if links_to_remove:
            print(f"[dry-run] Would remove symlink(s): {', '.join(p.name for p in links_to_remove)}")
        print(
            f"[dry-run] Would reclaim ~{format_bytes(evicted_non_cas_bytes)} non-CAS view files"
            + (
                f" + {len(doomed_inodes)} CAS blob(s) ({format_bytes(doomed_bytes)})"
                if not args.no_gc
                else " (--no-gc: CAS blobs kept in sha256/)"
            )
            + f" = {format_bytes(evicted_non_cas_bytes + (0 if args.no_gc else doomed_bytes))}."
        )
        return 0

    for lp in links_to_remove:
        if lp.is_symlink():
            lp.unlink()
    for vname in targets:
        shutil.rmtree(views_dir / vname)
    print(
        f"Evicted view(s): {', '.join(targets)} "
        f"(removed {format_bytes(evicted_non_cas_bytes)} non-CAS view files"
        + (f", symlinks: {', '.join(p.name for p in links_to_remove)}" if links_to_remove else "")
        + ")."
    )
    if not args.no_gc:
        gc_args = argparse.Namespace(
            ssd_root=ssd_root,
            cold_cas=cold_cas,
            dry_run=False,
            verify_cold_hash=verify_hash,
            force=force,
        )
        return cmd_gc(gc_args)
    return 0


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    sub = ap.add_subparsers(dest="cmd", required=True)

    sp_sync = sub.add_parser("sync", help="Stage/verify production vocab, populate cold CAS, and emit manifest")
    sp_sync.add_argument("--vocab-root", type=Path, default=DEFAULT_VOCAB_ROOT)
    sp_sync.add_argument("--cold-cas", type=Path, default=DEFAULT_COLD_CAS, help="Cold archive CAS root (default: /media/barracuda/tx-cas)")
    sp_sync.add_argument("--no-cas", action="store_true", help="Skip cold CAS ingestion")
    sp_sync.add_argument("--js-checkout", type=Path, default=DEFAULT_JS_CHECKOUT)
    sp_sync.add_argument("--library", type=Path, help="Path to tx.fhir.org.yml (default: <js-checkout>/tx/tx.fhir.org.yml)")
    sp_sync.add_argument("--fhir-packages", type=Path, default=harness_paths.pkg_dir())
    sp_sync.add_argument("--inventory", type=Path, help="Optional production-inventory.json for MD5 + package version checks")
    sp_sync.add_argument("--cpt", type=Path, help="Path to local UMLS CPT native SQLite DB")
    sp_sync.add_argument("--tx-import", type=Path, default=REPO.parents[1] / "target/release/tx-import")
    sp_sync.add_argument("--vsac-snapshot", type=Path, help="Explicit VSAC snapshot dir (default: <vocab-root>/vsac/latest if present)")
    sp_sync.add_argument("--no-vsac", action="store_true", help="Do not attach VSAC snapshot even if present")
    sp_sync.add_argument("--refresh-media-types", action="store_true", help="Run tools/refresh_media_types.py even if a pinned XML exists")
    sp_sync.add_argument("--no-download", action="store_true", help="Do not download missing files from GCS")
    sp_sync.add_argument("--no-convert", action="store_true", help="Do not run tx-import convert for missing/stale native conversions")
    sp_sync.add_argument("--check-remote", action="store_true", help="HEAD-check GCS MD5/size even without --inventory")
    sp_sync.add_argument("--package-version", action="append", default=[], metavar="PKG=VER", help="Pin exact version for an npm: package")
    sp_sync.add_argument("--js-pkgwarm", type=Path, help="Optional directory of pre-warmed JS core/THO caches to symlink")
    sp_sync.add_argument("--date", help="Date tag for manifest filename (default: YYYY-MM-DD)")
    sp_sync.add_argument("--listen", default="127.0.0.1:19730")
    sp_sync.add_argument("--dry-run", action="store_true")
    sp_sync.set_defaults(func=cmd_sync)

    sp_hydrate = sub.add_parser("hydrate", help="Hydrate manifest blobs into hot SSD CAS and materialize an SSD view")
    sp_hydrate.add_argument("target", nargs="?", help="Optional manifest shortcut ('prod', 'gate', manifest stem in <vocab-root>/manifests/, or path)")
    sp_hydrate.add_argument("--manifest", type=Path, help="Source manifest JSON (overrides positional target; default: <vocab-root>/manifests/current.json)")
    sp_hydrate.add_argument("--ssd-root", "--ssd-cas", dest="ssd_root", type=Path, default=DEFAULT_SSD_CAS, help="Hot SSD CAS root (default: ~/hobby/.tx-cas)")
    sp_hydrate.add_argument("--cold-cas", type=Path, default=DEFAULT_COLD_CAS, help="Cold archive CAS root (default: /media/barracuda/tx-cas)")
    sp_hydrate.add_argument("--vocab-root", type=Path, default=DEFAULT_VOCAB_ROOT, help="Fallback vocab root for native DB discovery")
    sp_hydrate.add_argument("--js-checkout", type=Path, default=DEFAULT_JS_CHECKOUT, help="JS checkout for pre-warming package caches")
    sp_hydrate.add_argument("--view-name", help="View name under <ssd-root>/views/ (default: resolved manifest stem)")
    sp_hydrate.add_argument("--js-pkgwarm", type=Path, help="Optional pre-warmed JS core/THO cache directory on SSD")
    sp_hydrate.add_argument("--no-warm-js", action="store_true", help="Skip pre-warming JS .valuesets-2.db/.conceptmaps-2.db caches")
    sp_hydrate.add_argument("--verify-cas", action="store_true", help="Re-hash already-cached SSD CAS blobs to verify integrity")
    sp_hydrate.set_defaults(func=cmd_hydrate)

    sp_status = sub.add_parser("status", help="Show cold/hot CAS sizes, hydrated SSD views, and reclaimable space")
    sp_status.add_argument("--ssd-root", "--ssd-cas", dest="ssd_root", type=Path, default=DEFAULT_SSD_CAS, help="Hot SSD CAS root (default: ~/hobby/.tx-cas)")
    sp_status.add_argument("--cold-cas", type=Path, default=DEFAULT_COLD_CAS, help="Cold archive CAS root (default: /media/barracuda/tx-cas)")
    sp_status.add_argument("--vocab-root", type=Path, default=DEFAULT_VOCAB_ROOT, help="Vocab root containing manifests/")
    sp_status.set_defaults(func=cmd_status)

    sp_evict = sub.add_parser("evict", help="Evict one or more SSD views (and GC blobs verified present in cold CAS)")
    sp_evict.add_argument("views", nargs="*", help="View name(s) or aliases ('gate', 'prod', 'current', e.g. 'gate-t269')")
    sp_evict.add_argument("--all", action="store_true", help="Evict all hydrated views on SSD")
    sp_evict.add_argument("--ssd-root", "--ssd-cas", dest="ssd_root", type=Path, default=DEFAULT_SSD_CAS, help="Hot SSD CAS root (default: ~/hobby/.tx-cas)")
    sp_evict.add_argument("--cold-cas", type=Path, default=DEFAULT_COLD_CAS, help="Cold archive CAS root (default: /media/barracuda/tx-cas)")
    sp_evict.add_argument("--dry-run", action="store_true", help="Report views and bytes that would be reclaimed without deleting")
    sp_evict.add_argument("--no-gc", action="store_true", help="Remove view dir/symlinks only; leave unreferenced blobs in SSD sha256/")
    sp_evict.add_argument("--archive-missing", action="store_true", help="Copy any unarchived SSD blobs into cold CAS before evicting")
    sp_evict.add_argument("--verify-cold-hash", action="store_true", help="Re-hash cold CAS blobs (in addition to existence+size) before deleting from SSD")
    sp_evict.add_argument("--force", action="store_true", help="Evict even if blobs are missing from cold CAS (dangerous)")
    sp_evict.set_defaults(func=cmd_evict)

    sp_gc = sub.add_parser("gc", help="Prune unreferenced (nlink==1) SSD CAS blobs verified present in cold CAS")
    sp_gc.add_argument("--ssd-root", "--ssd-cas", dest="ssd_root", type=Path, default=DEFAULT_SSD_CAS, help="Hot SSD CAS root (default: ~/hobby/.tx-cas)")
    sp_gc.add_argument("--cold-cas", type=Path, default=DEFAULT_COLD_CAS, help="Cold archive CAS root (default: /media/barracuda/tx-cas)")
    sp_gc.add_argument("--dry-run", action="store_true", help="Report unreferenced blobs without deleting")
    sp_gc.add_argument("--verify-cold-hash", action="store_true", help="Re-hash cold CAS blobs before deleting from SSD")
    sp_gc.add_argument("--force", action="store_true", help="Delete unreferenced SSD blobs even if missing from cold CAS")
    sp_gc.set_defaults(func=cmd_gc)

    sp_warm = sub.add_parser("warm-js-cache", help="Pre-warm JS .valuesets-2.db/.conceptmaps-2.db for all manifest packages")
    sp_warm.add_argument("--manifest", type=Path, help="Manifest JSON (default: <ssd-root>/current.json)")
    sp_warm.add_argument("--ssd-root", "--ssd-cas", dest="ssd_root", type=Path, default=DEFAULT_SSD_CAS)
    sp_warm.add_argument("--cache-dir", type=Path, help="Target cache directory (default: <ssd-root>/js-pkgcache)")
    sp_warm.add_argument("--js-checkout", type=Path, default=DEFAULT_JS_CHECKOUT)
    sp_warm.set_defaults(func=cmd_warm_js_cache)

    sp_verify = sub.add_parser("verify", help="Verify Rust vs JS vs tx.fhir.org TerminologyCapabilities and probes")
    sp_verify.add_argument("--vocab-root", type=Path, default=DEFAULT_VOCAB_ROOT)
    sp_verify.add_argument("--manifest", type=Path, help="Manifest to verify (default: <vocab-root>/manifests/current.json)")
    sp_verify.add_argument("--js-checkout", type=Path, default=DEFAULT_JS_CHECKOUT)
    sp_verify.add_argument("--rust-bin", type=Path, default=Path(os.environ.get("RUST_BIN", str(REPO.parents[1] / "target/release/fhirsmith-next"))))
    sp_verify.add_argument("--ref-dir", type=Path, help="Directory with tx-fhir-org-{r3,r4,r5}-tc.json (default: <vocab-root>/ref)")
    sp_verify.add_argument("--fetch-live", action="store_true", help="Refresh tx.fhir.org TerminologyCapabilities snapshots online")
    sp_verify.add_argument("--releases", nargs="+", choices=["r3", "r4", "r5"], default=["r3", "r4", "r5"])
    sp_verify.add_argument("--out", type=Path, help="Report JSON output path")
    sp_verify.add_argument("--strict", action="store_true", help="Exit non-zero if any probe differs between Rust and JS")
    sp_verify.set_defaults(func=cmd_verify)

    return ap


def main() -> int:
    ap = build_parser()
    args = ap.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
