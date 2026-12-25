#!/usr/bin/env python3
"""3-Way Real-World FHIR IG Sweep: Classic JS Oracle vs PR #489 sqlite-v2 JS vs Rust.

Runs the HL7 FHIR Validator (validator_cli.jar) sequentially against three live
terminology servers configured on the exact same 16 aligned terminology editions
(SNOMED Intl 20260701/20250201, US 20250901, NL 20260930, UK 20261021, Test 20250909;
LOINC 2.83/2.82; RxNorm 03022026; CPT 2023; NDC 20261117; ICD-11 2026-01 MMS/ICF/Entity;
OMOP 20240716; UNII 2024-06-22), with HGVS disabled uniformly across all three servers:

  1. Oracle      : Classic JS origin/main (604b9c39) — mmap SNOMED v21 .cache,
                   classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-#489 rxnorm-v2.
  2. Candidate 1 : PR #489 sqlite-v2 JS (eb98d1dc) — unified sqlite-v2: over
                   editions-r4dev-t269/*.db.
  3. Candidate 2 : Rust fhirsmith-next — identical editions-r4dev-t269/*.db.

For each selected IG from selected-igs.json (R3, R4, or R5):
  - Downloads package.tgz into a temporary per-IG work dir and extracts it
  - Selects up to --max-examples representative clinical/example resources
  - Runs validator_cli.jar once per server through a local HTTP logging proxy with
    fresh isolated -txCache directories (optionally serialized under heavy.lock)
  - Diffs OperationOutcome validation issues and TX HTTP traffic for:
      * rust_vs_classic
      * sqlite_v2_vs_classic
      * rust_vs_sqlite_v2
  - Saves a compact resumable per-IG JSON result and immediately deletes the IG
    package, extracted files, and -txCache directories to keep disk usage minimal.

Ports are allocated strictly within 19400..19429.
"""

from __future__ import annotations

import argparse
import collections
import json
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path
from typing import Any

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness import paths
from tx_harness.fhir_diff import (
    canon,
    diff_outcomes as _diff_outcomes,
    diff_tx_traffic as _diff_tx_traffic,
    norm_str,
    parse_validator_outcomes,
    request_signature,
    response_aspects,
    strip_volatile,
)
from tx_harness.proxy import LoggingProxy, PortPool
from tx_harness.servers import (
    MATCHED_V2_EDITIONS,
    prepare_aligned_rust_manifest,
    resolve_v2_editions,
    start_aligned_js_server,
    start_rust_server,
    stop_proc_group,
    wait_ready,
)

REPO_ROOT = paths.repo_root()
FN_SCRATCH = paths.fhirsmith_scratch()
TASK260_DIR = FN_SCRATCH / "task260"

DEFAULT_SELECTED_IGS = TASK260_DIR / "selected-igs.json"
DEFAULT_RUST_BIN = paths.default_rust_bin()
DEFAULT_CLASSIC_JS = TASK260_DIR / "js-classic-qas"
DEFAULT_SQLITEV2_JS = paths.js_repo()
DEFAULT_VALIDATOR = paths.validator_jar()
DEFAULT_EDITIONS = paths.editions_dir()
DEFAULT_PSTORE = paths.package_store_dir()
DEFAULT_PKG_DIR = paths.pkg_dir()
DEFAULT_HEAVY_LOCK = paths.heavy_lock()

PORT_MIN = 19400
PORT_MAX = 19429

CONFORMANCE_RESOURCE_TYPES = {
    "StructureDefinition",
    "ImplementationGuide",
    "ValueSet",
    "CodeSystem",
    "ConceptMap",
    "SearchParameter",
    "CapabilityStatement",
    "OperationDefinition",
    "CompartmentDefinition",
    "NamingSystem",
    "GraphDefinition",
    "MessageDefinition",
    "StructureMap",
    "ActorDefinition",
    "Requirements",
    "TerminologyCapabilities",
    "SubscriptionTopic",
    "TestScript",
}


def diff_outcomes(
    cand_oo: dict[str, list[dict[str, Any]]],
    ref_oo: dict[str, list[dict[str, Any]]],
    cand_label: str,
    ref_label: str,
    max_diff_resources: int = 80,
) -> dict[str, Any]:
    return _diff_outcomes(
        cand_oo,
        ref_oo,
        cand_label,
        ref_label,
        max_diff_resources=max_diff_resources,
    )


def diff_tx_traffic(
    cand_recs: list[dict[str, Any]],
    ref_recs: list[dict[str, Any]],
    cand_label: str,
    ref_label: str,
    max_stored_diffs: int = 60,
) -> dict[str, Any]:
    return _diff_tx_traffic(
        cand_recs,
        ref_recs,
        cand_label,
        ref_label,
        max_stored_diffs=max_stored_diffs,
        max_only_reqs=25,
        compact_bodies=True,
        include_req_body=True,
    )


# ---------------------------------------------------------------------------
# IG Download, Example Extraction & Stratified Selection
# ---------------------------------------------------------------------------


def download_and_extract_ig(url: str, dest_dir: Path) -> tuple[Path, Path]:
    dest_dir.mkdir(parents=True, exist_ok=True)
    tgz_path = dest_dir / "package.tgz"
    req = urllib.request.Request(
        url, headers={"User-Agent": "fhirsmith-3way-sweep/1.0"}
    )
    with urllib.request.urlopen(req, timeout=120) as resp, tgz_path.open("wb") as out:
        shutil.copyfileobj(resp, out)

    extract_dir = dest_dir / "extracted"
    extract_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(tgz_path, "r:gz") as tf:
        tf.extractall(extract_dir, filter="data")
    return tgz_path, extract_dir


def select_ig_examples(
    extract_dir: Path, example_layout: str, max_examples: int
) -> list[Path]:
    pkg_dir = extract_dir / "package"
    if not pkg_dir.is_dir():
        pkg_dir = extract_dir

    # Discover candidate example JSONs across package/example/, package/examples/, and package/
    search_roots: list[Path] = []
    if example_layout == "package/example" and (pkg_dir / "example").is_dir():
        search_roots = [pkg_dir / "example"]
    else:
        for sub in ("example", "examples"):
            if (pkg_dir / sub).is_dir():
                search_roots.append(pkg_dir / sub)
        search_roots.append(pkg_dir)

    seen_paths: set[Path] = set()
    candidates: list[Path] = []
    skip_dirs = {"openapi", "other", "xml", "ttl"}
    for root in search_roots:
        it = sorted(root.rglob("*.json")) if root != pkg_dir else sorted(root.glob("*.json"))
        for f in it:
            if f in seen_paths or f.name in ("package.json", ".index.json"):
                continue
            if any(part in skip_dirs for part in f.relative_to(pkg_dir).parts[:-1]):
                continue
            seen_paths.add(f)
            try:
                obj = json.loads(f.read_text(encoding="utf-8"))
                rt = obj.get("resourceType", "") if isinstance(obj, dict) else ""
            except Exception:
                continue
            if not rt or rt in CONFORMANCE_RESOURCE_TYPES:
                continue
            candidates.append(f)

    if max_examples <= 0 or len(candidates) <= max_examples:
        return candidates

    # Deterministic stratified selection maximizing terminology system & resourceType diversity
    key_systems = [
        "snomed.info/sct",
        "loinc.org",
        "rxnorm",
        "unitsofmeasure.org",
        "icd/release/11",
        "icd-10",
        "ama-assn.org/go/cpt",
        "hl7.org/fhir/sid/ndc",
        "fdasis.nlm.nih.gov",
        "standardterms.edqm.eu",
        "whocc.no/atc",
        "dicom.nema.org",
        "hl7.org/fhir/sid/cvx",
        "ietf:bcp:47",
        "urn:iso:std:iso:3166",
    ]
    chosen: list[Path] = []
    chosen_set: set[Path] = set()
    seen_rtypes: set[str] = set()

    # Pass 1: up to 5 examples per key terminology system
    for pat in key_systems:
        added = 0
        for f in candidates:
            if f in chosen_set:
                continue
            txt = f.read_text(errors="ignore")
            if pat in txt:
                chosen.append(f)
                chosen_set.add(f)
                added += 1
                if added >= 5 or len(chosen) >= max_examples:
                    break
        if len(chosen) >= max_examples:
            break

    # Pass 2: at least 2 examples per resourceType
    rt_counts: collections.Counter[str] = collections.Counter()
    for f in chosen:
        try:
            rt = json.loads(f.read_text(errors="ignore")).get("resourceType", "")
            if rt:
                rt_counts[rt] += 1
                seen_rtypes.add(rt)
        except Exception:
            pass
    if len(chosen) < max_examples:
        for f in candidates:
            if f in chosen_set:
                continue
            try:
                rt = json.loads(f.read_text(errors="ignore")).get("resourceType", "")
            except Exception:
                rt = ""
            if rt and rt_counts[rt] < 2:
                rt_counts[rt] += 1
                chosen.append(f)
                chosen_set.add(f)
                if len(chosen) >= max_examples:
                    break

    # Pass 3: fill remaining slots evenly across sorted candidates
    if len(chosen) < max_examples:
        rem = [f for f in candidates if f not in chosen_set]
        need = max_examples - len(chosen)
        step = max(1, len(rem) // need)
        for f in rem[::step]:
            chosen.append(f)
            chosen_set.add(f)
            if len(chosen) >= max_examples:
                break
        for f in rem:
            if len(chosen) >= max_examples:
                break
            if f not in chosen_set:
                chosen.append(f)
                chosen_set.add(f)

    return sorted(chosen)


# ---------------------------------------------------------------------------
# HL7 Validator Execution
# ---------------------------------------------------------------------------


def run_validator(
    validator_jar: Path,
    fhir_version: str,
    ig_tgz: Path,
    tx_url: str,
    tx_cache_dir: Path,
    input_files: list[Path],
    output_json: Path,
    log_path: Path,
    tx_params: dict[str, list[str]] | None = None,
    language: str | None = None,
    flock_path: Path | None = None,
    timeout_s: int = 900,
) -> dict[str, Any]:
    shutil.rmtree(tx_cache_dir, ignore_errors=True)
    tx_cache_dir.mkdir(parents=True, exist_ok=True)
    output_json.unlink(missing_ok=True)
    settings_path = output_json.parent / "validator-settings.json"
    if not settings_path.exists():
        settings_path.write_text('{"ssrfProtectionEnabled":false}\n')

    java_cmd = [
        "java",
        "-Xmx4g",
        "-Xss8m",
        f"-Dfhir.settings.path={settings_path}",
        "-jar",
        str(validator_jar),
        "-version",
        fhir_version,
        "-tx",
        tx_url,
        "-txCache",
        str(tx_cache_dir),
        "-ecosystem",
        "n/a",
        "-show-message-ids",
        "-ig",
        str(ig_tgz),
        "-output",
        str(output_json),
    ]
    # Forward IG's SNOMED system-version / language / includeDesignations parameters when present.
    # validator_cli.jar -sct expects the bare edition/module id (e.g. "83821000000107"),
    # and prepends "http://snomed.info/sct/" itself.
    exp_param_items: list[dict[str, Any]] = []
    eff_lang = language
    if tx_params:
        for sv in tx_params.get("system-version", []):
            if sv.startswith("http://snomed.info/sct|"):
                ver = sv.split("|", 1)[1]
                mod = ver.removeprefix("http://snomed.info/sct/").split("/")[0]
                if mod:
                    java_cmd.extend(["-sct", mod])
        if any(
            str(v).lower() == "true"
            for v in tx_params.get("includeDesignations", [])
        ):
            exp_param_items.append(
                {"name": "includeDesignations", "valueBoolean": True}
            )
        if not eff_lang:
            dl = tx_params.get("displayLanguage", [])
            if dl and dl[0]:
                eff_lang = dl[0]
        langs = tx_params.get("defaultDisplayLanguage", [])
        if (langs and langs[0] and langs[0] != "en") or (eff_lang and eff_lang != "en"):
            java_cmd.extend(["-display-issues-are-warnings"])
        if not eff_lang and langs and langs[0] and langs[0] not in ("en", "en-US"):
            eff_lang = langs[0]
    if eff_lang:
        java_cmd.extend(["-language", eff_lang])
    if exp_param_items:
        exp_params_path = output_json.parent / "expansion-parameters.json"
        exp_params_path.write_text(
            json.dumps(
                {"resourceType": "Parameters", "parameter": exp_param_items},
                indent=2,
            )
            + "\n"
        )
        java_cmd.extend(["-expansion-parameters", str(exp_params_path)])
    for f in input_files:
        java_cmd.append(str(f))

    cmd = ["flock", str(flock_path), *java_cmd] if flock_path else java_cmd

    t0 = time.monotonic()
    with log_path.open("w") as log_fh:
        res = subprocess.run(
            cmd,
            stdout=log_fh,
            stderr=subprocess.STDOUT,
            timeout=timeout_s,
        )
    elapsed_s = round(time.monotonic() - t0, 2)
    if not output_json.is_file():
        full_log = log_path.read_text(errors="replace")
        exc_lines = [
            ln
            for ln in full_log.splitlines()
            if any(k in ln for k in ("Exception", "Caused by:", "Error", "Validating"))
        ][:20]
        diag = "\n".join(exc_lines) + "\n--- tail ---\n" + full_log[-1500:]
        raise RuntimeError(
            f"Validator failed to write {output_json} (rc={res.returncode}).\n{diag}"
        )
    return {
        "returncode": res.returncode,
        "elapsed_s": elapsed_s,
        "output_json": output_json,
        "log_path": log_path,
    }


def filter_validator_crash_files(
    validator_jar: Path,
    fhir_version: str,
    ig_tgz: Path,
    files: list[Path],
    work_dir: Path,
    flock_path: Path | None = None,
) -> tuple[list[Path], list[str]]:
    """Binary-search and drop individual input files that trigger an uncaught Java exception
    in validator_cli.jar (e.g., NPE on malformed R3 Extension) using offline -tx n/a."""
    if len(files) <= 1:
        return [], [f.name for f in files]

    probe_idx = [0]

    def can_validate(subset: list[Path]) -> bool:
        probe_idx[0] += 1
        out_p = work_dir / f"bisect-oo-{probe_idx[0]}.json"
        log_p = work_dir / f"bisect-log-{probe_idx[0]}.log"
        cache_p = work_dir / f"bisect-cache-{probe_idx[0]}"
        try:
            run_validator(
                validator_jar=validator_jar,
                fhir_version=fhir_version,
                ig_tgz=ig_tgz,
                tx_url="n/a",
                tx_cache_dir=cache_p,
                input_files=subset,
                output_json=out_p,
                log_path=log_p,
                flock_path=flock_path,
                timeout_s=300,
            )
            return True
        except Exception:
            return False
        finally:
            shutil.rmtree(cache_p, ignore_errors=True)
            out_p.unlink(missing_ok=True)
            log_p.unlink(missing_ok=True)

    dropped: list[str] = []

    def clean(chunk: list[Path]) -> list[Path]:
        if not chunk:
            return []
        if can_validate(chunk):
            return chunk
        if len(chunk) == 1:
            dropped.append(chunk[0].name)
            return []
        mid = len(chunk) // 2
        return clean(chunk[:mid]) + clean(chunk[mid:])

    kept = clean(files)
    return kept, dropped


# ---------------------------------------------------------------------------
# Main Orchestrator
# ---------------------------------------------------------------------------


def _release_for_fhir_version(ver: str) -> str:
    if ver.startswith("3."):
        return "r3"
    if ver.startswith("5."):
        return "r5"
    return "r4"


def _disk_free_gib(path: Path) -> float:
    st = shutil.disk_usage(path)
    return round(st.free / (1024**3), 2)


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--selected-igs", type=Path, default=DEFAULT_SELECTED_IGS)
    ap.add_argument("--rust-bin", type=Path, default=DEFAULT_RUST_BIN)
    ap.add_argument("--classic-js", type=Path, default=DEFAULT_CLASSIC_JS)
    ap.add_argument("--sqlite-v2-js", type=Path, default=DEFAULT_SQLITEV2_JS)
    ap.add_argument("--validator", type=Path, default=DEFAULT_VALIDATOR)
    ap.add_argument("--editions", type=Path, default=DEFAULT_EDITIONS)
    ap.add_argument("--package-store", type=Path, default=DEFAULT_PSTORE)
    ap.add_argument("--pkg-dir", type=Path, default=DEFAULT_PKG_DIR)
    ap.add_argument(
        "--results-dir",
        type=Path,
        default=TASK260_DIR / "sweep-results",
        help="Directory for resumable per-IG JSON summaries and combined report",
    )
    ap.add_argument(
        "--ranks",
        type=int,
        nargs="+",
        help="Specific 1-based ranks from selected-igs.json to run",
    )
    ap.add_argument(
        "--igs",
        nargs="+",
        help="Specific package_ids from selected-igs.json to run",
    )
    ap.add_argument(
        "--max-examples",
        type=int,
        default=150,
        help="Max representative example resources per IG (0 = all)",
    )
    ap.add_argument(
        "--force",
        action="store_true",
        help="Re-run IGs even if a completed per-IG JSON already exists in --results-dir",
    )
    ap.add_argument(
        "--no-flock",
        action="store_true",
        help="Do not wrap validator_cli.jar in flock heavy.lock (use if caller already holds it)",
    )
    ap.add_argument("--validator-timeout", type=int, default=900)
    ap.add_argument("--port-min", type=int, default=PORT_MIN)
    ap.add_argument("--port-max", type=int, default=PORT_MAX)
    ap.add_argument(
        "--edition-set",
        choices=("matched16", "all"),
        default="matched16",
        help="matched16 (3-way Classic-aligned) or all (all non-empty *.db in --editions; implies --two-way)",
    )
    ap.add_argument(
        "--two-way",
        action="store_true",
        help="Run Rust vs PR #489 sqlite-v2 JS only (skip Classic JS Oracle)",
    )
    ap.add_argument(
        "--language",
        default=None,
        help="Override validator -language=<lang> for all selected IGs",
    )
    ap.add_argument(
        "--result-tag",
        default=None,
        help="Optional suffix appended to per-IG output JSON filename (e.g. 'fr', 'nl')",
    )
    ap.add_argument("--work-dir", type=Path, default=None)
    ap.add_argument("--keep-work", action="store_true")
    args = ap.parse_args()
    if args.edition_set == "all":
        args.two_way = True

    selected_doc = json.loads(args.selected_igs.read_text())
    all_igs: list[dict[str, Any]] = selected_doc["igs"]
    if args.ranks:
        rank_set = set(args.ranks)
        chosen_igs = [ig for ig in all_igs if ig["rank"] in rank_set]
    elif args.igs:
        id_set = set(args.igs)
        chosen_igs = [ig for ig in all_igs if ig["package_id"] in id_set]
    else:
        # Default diverse 12-IG high-signal set spanning R3, R4, R5
        default_ranks = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13}
        chosen_igs = [ig for ig in all_igs if ig["rank"] in default_ranks]

    if not chosen_igs:
        raise SystemExit("No matching IGs selected")

    args.results_dir.mkdir(parents=True, exist_ok=True)
    flock_path = None if args.no_flock else DEFAULT_HEAVY_LOCK

    # Check which IGs still need execution
    tag_suffix = f"-{args.result_tag}" if args.result_tag else ""
    pending_igs: list[dict[str, Any]] = []
    cached_results: dict[int, dict[str, Any]] = {}
    for ig in chosen_igs:
        out_file = args.results_dir / f"{ig['rank']:02d}-{ig['package_id']}{tag_suffix}.json"
        if out_file.is_file() and not args.force:
            prev = json.loads(out_file.read_text())
            if prev.get("status") == "ok":
                print(
                    f"[resume] Skipping #{ig['rank']} {ig['package_id']} (already completed in {out_file.name})",
                    flush=True,
                )
                cached_results[ig["rank"]] = prev
                continue
        pending_igs.append(ig)

    work_dir_created = args.work_dir is None
    if args.work_dir is None:
        tmp_base = args.results_dir / ".tmp-work"
        tmp_base.mkdir(parents=True, exist_ok=True)
        work_dir = Path(tempfile.mkdtemp(prefix="ig-sweep-", dir=str(tmp_base)))
    else:
        work_dir = args.work_dir.resolve()
        work_dir.mkdir(parents=True, exist_ok=True)

    ports = PortPool(args.port_min, args.port_max)
    rust_proc: subprocess.Popen[Any] | None = None
    rust_proxy: LoggingProxy | None = None
    classic_proc: subprocess.Popen[Any] | None = None
    classic_proxy: LoggingProxy | None = None
    v2_proc: subprocess.Popen[Any] | None = None
    v2_proxy: LoggingProxy | None = None
    js_out_dirs: list[Path] = []

    try:
        if pending_igs:
            mode_str = "2-way (Rust vs SQLiteV2)" if args.two_way else "3-way (Rust vs SQLiteV2 vs Classic)"
            print(
                f"[init] Mode: {mode_str} | Editions: {args.edition_set} ({len(resolve_v2_editions(args.editions, args.edition_set))}) | "
                f"Ports: {args.port_min}..{args.port_max} | Disk free: {_disk_free_gib(work_dir)} GiB | Pending IGs: {len(pending_igs)}",
                flush=True,
            )
            rust_port = ports.alloc()
            rust_proxy_port = ports.alloc()
            manifest_path, res_by_rel = prepare_aligned_rust_manifest(
                work_dir,
                rust_port,
                args.editions,
                args.pkg_dir,
                edition_set=args.edition_set,
                include_r3=True,
                manifest_name="manifest-3way.json",
            )

            # Start Rust server once (serves /r3, /r4, /r5 simultaneously)
            print(
                f"[setup] Starting Rust ({args.rust_bin.name}) on 127.0.0.1:{rust_port} (proxy :{rust_proxy_port})...",
                flush=True,
            )
            t0 = time.monotonic()
            rust_proc, rust_log = start_rust_server(
                args.rust_bin, manifest_path, args.package_store, work_dir
            )
            releases_needed = list(
                dict.fromkeys(
                    _release_for_fhir_version(ig["fhir_version"]) for ig in pending_igs
                )
            )
            for rel in releases_needed:
                wait_ready(rust_port, rel, rust_proc, rust_log, timeout_s=300)
            print(
                f"[setup] Rust ready in {time.monotonic() - t0:.1f}s (releases: {', '.join(releases_needed)})",
                flush=True,
            )
            rust_proxy = LoggingProxy("127.0.0.1", rust_port, listen_port=rust_proxy_port)
            rust_proxy.start()

            # Group pending IGs by release so JS server(s) start once per release
            for rel in releases_needed:
                rel_igs = [
                    ig
                    for ig in pending_igs
                    if _release_for_fhir_version(ig["fhir_version"]) == rel
                ]
                classic_port = ports.alloc() if not args.two_way else None
                classic_proxy_port = ports.alloc() if not args.two_way else None
                v2_port = ports.alloc()
                v2_proxy_port = ports.alloc()
                classic_out: Path | None = None
                v2_out: Path | None = None

                try:
                    if not args.two_way:
                        assert classic_port is not None and classic_proxy_port is not None
                        print(
                            f"\n[setup] Starting Classic JS Oracle ({rel}) on :{classic_port} (proxy :{classic_proxy_port})...",
                            flush=True,
                        )
                        tc0 = time.monotonic()
                        classic_proc, classic_log, classic_out = start_aligned_js_server(
                            "classic",
                            rel,
                            classic_port,
                            args.classic_js,
                            args.editions,
                            args.pkg_dir,
                            res_by_rel,
                            work_dir,
                            edition_set=args.edition_set,
                        )
                        js_out_dirs.append(classic_out)
                        wait_ready(classic_port, rel, classic_proc, classic_log, timeout_s=300)
                        print(
                            f"[setup] Classic JS ({rel}) ready in {time.monotonic() - tc0:.1f}s",
                            flush=True,
                        )
                        classic_proxy = LoggingProxy(
                            "127.0.0.1", classic_port, listen_port=classic_proxy_port
                        )
                        classic_proxy.start()

                    print(
                        f"[setup] Starting PR #489 sqlite-v2 JS ({rel}) on :{v2_port} (proxy :{v2_proxy_port})...",
                        flush=True,
                    )
                    tv0 = time.monotonic()
                    v2_proc, v2_log, v2_out = start_aligned_js_server(
                        "sqlite_v2",
                        rel,
                        v2_port,
                        args.sqlite_v2_js,
                        args.editions,
                        args.pkg_dir,
                        res_by_rel,
                        work_dir,
                        edition_set=args.edition_set,
                    )
                    js_out_dirs.append(v2_out)
                    wait_ready(v2_port, rel, v2_proc, v2_log, timeout_s=300)
                    print(
                        f"[setup] PR #489 sqlite-v2 JS ({rel}) ready in {time.monotonic() - tv0:.1f}s | Disk free: {_disk_free_gib(work_dir)} GiB",
                        flush=True,
                    )
                    v2_proxy = LoggingProxy("127.0.0.1", v2_port, listen_port=v2_proxy_port)
                    v2_proxy.start()

                    for ig in rel_igs:
                        rank = ig["rank"]
                        pkg_id = ig["package_id"]
                        fhir_ver = ig["fhir_version"]
                        out_file = args.results_dir / f"{rank:02d}-{pkg_id}{tag_suffix}.json"
                        ig_work = work_dir / f"ig-{rank:02d}-{pkg_id}{tag_suffix}"
                        shutil.rmtree(ig_work, ignore_errors=True)
                        ig_work.mkdir(parents=True, exist_ok=True)
                        print(
                            f"\n[ig #{rank}] {pkg_id} ({ig['ig_ver']}, FHIR {fhir_ver}, layout={ig['example_layout']}, avail={ig['example_count']}, lang={args.language or 'auto'}) | disk={_disk_free_gib(work_dir)} GiB",
                            flush=True,
                        )

                        try:
                            tgz_path, extract_dir = download_and_extract_ig(
                                ig["package_tgz_url"], ig_work
                            )
                            files = select_ig_examples(
                                extract_dir, ig["example_layout"], args.max_examples
                            )
                            if not files:
                                raise RuntimeError(
                                    f"0 example resources found in {extract_dir} (layout={ig['example_layout']})"
                                )
                            print(
                                f"  Selected {len(files)} example resources (of {ig['example_count']} reported)",
                                flush=True,
                            )

                            tx_params = (ig.get("qa_tx_signals") or {}).get(
                                "tx_parameters"
                            )
                            dropped_crash_files: list[str] = []

                            def _run_first_with_bisect(
                                proxy_obj: LoggingProxy,
                                proxy_port: int,
                                label: str,
                            ) -> tuple[dict[str, Any], list[dict[str, Any]]]:
                                nonlocal files, dropped_crash_files
                                proxy_obj.reset_records()
                                try:
                                    val_res = run_validator(
                                        validator_jar=args.validator,
                                        fhir_version=fhir_ver,
                                        ig_tgz=tgz_path,
                                        tx_url=f"http://127.0.0.1:{proxy_port}/{rel}",
                                        tx_cache_dir=ig_work / f"txcache-{label}",
                                        input_files=files,
                                        output_json=ig_work / f"oo-{label}.json",
                                        log_path=ig_work / f"val-{label}.log",
                                        tx_params=tx_params,
                                        language=args.language,
                                        flock_path=flock_path,
                                        timeout_s=args.validator_timeout,
                                    )
                                except RuntimeError as first_err:
                                    if (
                                        "Validating" in str(first_err)
                                        and "Exception" in str(first_err)
                                        and len(files) > 1
                                    ):
                                        print(
                                            "  [bisect] validator_cli.jar threw a Java exception during validation; isolating crashing example(s)...",
                                            flush=True,
                                        )
                                        files, dropped_crash_files = filter_validator_crash_files(
                                            args.validator,
                                            fhir_ver,
                                            tgz_path,
                                            files,
                                            ig_work,
                                            flock_path=flock_path,
                                        )
                                        print(
                                            f"  [bisect] Kept {len(files)} examples, dropped {len(dropped_crash_files)}: {dropped_crash_files}",
                                            flush=True,
                                        )
                                        if not files:
                                            raise
                                        proxy_obj.reset_records()
                                        val_res = run_validator(
                                            validator_jar=args.validator,
                                            fhir_version=fhir_ver,
                                            ig_tgz=tgz_path,
                                            tx_url=f"http://127.0.0.1:{proxy_port}/{rel}",
                                            tx_cache_dir=ig_work / f"txcache-{label}",
                                            input_files=files,
                                            output_json=ig_work / f"oo-{label}.json",
                                            log_path=ig_work / f"val-{label}.log",
                                            tx_params=tx_params,
                                            language=args.language,
                                            flock_path=flock_path,
                                            timeout_s=args.validator_timeout,
                                        )
                                    else:
                                        raise
                                recs = proxy_obj.reset_records()
                                shutil.rmtree(ig_work / f"txcache-{label}", ignore_errors=True)
                                return val_res, recs

                            c_val: dict[str, Any] | None = None
                            c_recs: list[dict[str, Any]] | None = None
                            if not args.two_way:
                                assert classic_proxy is not None and classic_proxy_port is not None
                                c_val, c_recs = _run_first_with_bisect(
                                    classic_proxy, classic_proxy_port, "classic"
                                )
                                print(
                                    f"  Classic : rc={c_val['returncode']} elapsed={c_val['elapsed_s']}s tx_calls={len(c_recs)}",
                                    flush=True,
                                )
                                # 2. PR #489 sqlite-v2 JS
                                v2_proxy.reset_records()
                                v2_val = run_validator(
                                    validator_jar=args.validator,
                                    fhir_version=fhir_ver,
                                    ig_tgz=tgz_path,
                                    tx_url=f"http://127.0.0.1:{v2_proxy_port}/{rel}",
                                    tx_cache_dir=ig_work / "txcache-v2",
                                    input_files=files,
                                    output_json=ig_work / "oo-v2.json",
                                    log_path=ig_work / "val-v2.log",
                                    tx_params=tx_params,
                                    language=args.language,
                                    flock_path=flock_path,
                                    timeout_s=args.validator_timeout,
                                )
                                v2_recs = v2_proxy.reset_records()
                                shutil.rmtree(ig_work / "txcache-v2", ignore_errors=True)
                            else:
                                v2_val, v2_recs = _run_first_with_bisect(
                                    v2_proxy, v2_proxy_port, "v2"
                                )
                            print(
                                f"  SQLiteV2: rc={v2_val['returncode']} elapsed={v2_val['elapsed_s']}s tx_calls={len(v2_recs)}",
                                flush=True,
                            )

                            # 3. Rust fhirsmith-next
                            rust_proxy.reset_records()
                            r_val = run_validator(
                                validator_jar=args.validator,
                                fhir_version=fhir_ver,
                                ig_tgz=tgz_path,
                                tx_url=f"http://127.0.0.1:{rust_proxy_port}/{rel}",
                                tx_cache_dir=ig_work / "txcache-rust",
                                input_files=files,
                                output_json=ig_work / "oo-rust.json",
                                log_path=ig_work / "val-rust.log",
                                tx_params=tx_params,
                                language=args.language,
                                flock_path=flock_path,
                                timeout_s=args.validator_timeout,
                            )
                            r_recs = rust_proxy.reset_records()
                            shutil.rmtree(ig_work / "txcache-rust", ignore_errors=True)
                            print(
                                f"  Rust    : rc={r_val['returncode']} elapsed={r_val['elapsed_s']}s tx_calls={len(r_recs)}",
                                flush=True,
                            )

                            v2_oo = parse_validator_outcomes(ig_work / "oo-v2.json")
                            r_oo = parse_validator_outcomes(ig_work / "oo-rust.json")
                            r_vs_v2_oo = diff_outcomes(r_oo, v2_oo, "rust", "sqlite_v2")
                            r_vs_v2_tx = diff_tx_traffic(
                                r_recs, v2_recs, "rust", "sqlite_v2"
                            )

                            rec: dict[str, Any] = {
                                "status": "ok",
                                "mode": "2way" if args.two_way else "3way",
                                "edition_set": args.edition_set,
                                "language_override": args.language,
                                "result_tag": args.result_tag,
                                "rank": rank,
                                "package_id": pkg_id,
                                "ig_ver": ig["ig_ver"],
                                "fhir_version": fhir_ver,
                                "release": rel,
                                "category": ig["category"],
                                "snomed_edition_tier": ig["snomed_edition_tier"],
                                "selected_example_count": len(files),
                                "dropped_validator_crash_files": dropped_crash_files,
                                "reported_example_count": ig["example_count"],
                                "rust_bin": str(args.rust_bin),
                                "elapsed_s": {
                                    "sqlite_v2": v2_val["elapsed_s"],
                                    "rust": r_val["elapsed_s"],
                                },
                                "validator_rc": {
                                    "sqlite_v2": v2_val["returncode"],
                                    "rust": r_val["returncode"],
                                },
                                "tx_calls": {
                                    "sqlite_v2": len(v2_recs),
                                    "rust": len(r_recs),
                                },
                                "rust_vs_sqlite_v2": {"oo": r_vs_v2_oo, "tx": r_vs_v2_tx},
                            }

                            if not args.two_way and c_val is not None and c_recs is not None:
                                c_oo = parse_validator_outcomes(ig_work / "oo-classic.json")
                                r_vs_c_oo = diff_outcomes(r_oo, c_oo, "rust", "classic")
                                r_vs_c_tx = diff_tx_traffic(r_recs, c_recs, "rust", "classic")
                                v2_vs_c_oo = diff_outcomes(
                                    v2_oo, c_oo, "sqlite_v2", "classic"
                                )
                                v2_vs_c_tx = diff_tx_traffic(
                                    v2_recs, c_recs, "sqlite_v2", "classic"
                                )
                                rec["elapsed_s"]["classic"] = c_val["elapsed_s"]
                                rec["validator_rc"]["classic"] = c_val["returncode"]
                                rec["tx_calls"]["classic"] = len(c_recs)
                                rec["rust_vs_classic"] = {"oo": r_vs_c_oo, "tx": r_vs_c_tx}
                                rec["sqlite_v2_vs_classic"] = {
                                    "oo": v2_vs_c_oo,
                                    "tx": v2_vs_c_tx,
                                }
                                print(
                                    f"  [Rust vs Classic]     OO eq={r_vs_c_oo['equal_resources']}/{r_vs_c_oo['total_resources']} "
                                    f"(iss_diffs={r_vs_c_oo['total_issue_diffs']}) | "
                                    f"TX eq={r_vs_c_tx['paired_equal']} meta={r_vs_c_tx['paired_metadata_only']} "
                                    f"func={r_vs_c_tx['paired_functional_diff_count']} "
                                    f"unmatched=+{r_vs_c_tx['rust_only_req_count']}/-{r_vs_c_tx['classic_only_req_count']}",
                                    flush=True,
                                )
                                print(
                                    f"  [SQLiteV2 vs Classic] OO eq={v2_vs_c_oo['equal_resources']}/{v2_vs_c_oo['total_resources']} "
                                    f"(iss_diffs={v2_vs_c_oo['total_issue_diffs']}) | "
                                    f"TX eq={v2_vs_c_tx['paired_equal']} meta={v2_vs_c_tx['paired_metadata_only']} "
                                    f"func={v2_vs_c_tx['paired_functional_diff_count']} "
                                    f"unmatched=+{v2_vs_c_tx['sqlite_v2_only_req_count']}/-{v2_vs_c_tx['classic_only_req_count']}",
                                    flush=True,
                                )

                            print(
                                f"  [Rust vs SQLiteV2]    OO eq={r_vs_v2_oo['equal_resources']}/{r_vs_v2_oo['total_resources']} "
                                f"(iss_diffs={r_vs_v2_oo['total_issue_diffs']}) | "
                                f"TX eq={r_vs_v2_tx['paired_equal']} meta={r_vs_v2_tx['paired_metadata_only']} "
                                f"func={r_vs_v2_tx['paired_functional_diff_count']} "
                                f"unmatched=+{r_vs_v2_tx['rust_only_req_count']}/-{r_vs_v2_tx['sqlite_v2_only_req_count']}",
                                flush=True,
                            )

                            out_file.write_text(json.dumps(rec, indent=2))
                            cached_results[rank] = rec
                        except Exception as exc:
                            print(
                                f"  [SKIP/ERROR] #{rank} {pkg_id}: {exc}", flush=True
                            )
                            err_rec = {
                                "status": "error",
                                "rank": rank,
                                "package_id": pkg_id,
                                "ig_ver": ig["ig_ver"],
                                "fhir_version": fhir_ver,
                                "release": rel,
                                "error": str(exc)[-3000:],
                            }
                            out_file.write_text(json.dumps(err_rec, indent=2))
                            cached_results[rank] = err_rec
                        finally:
                            # Strict disk hygiene: immediately remove downloaded tgz, extracted files, and txCaches
                            shutil.rmtree(ig_work, ignore_errors=True)
                finally:
                    if v2_proxy is not None:
                        v2_proxy.stop()
                        v2_proxy = None
                    if classic_proxy is not None:
                        classic_proxy.stop()
                        classic_proxy = None
                    stop_proc_group(v2_proc)
                    v2_proc = None
                    stop_proc_group(classic_proc)
                    classic_proc = None
                    if classic_out is not None:
                        shutil.rmtree(classic_out / "terminology-cache", ignore_errors=True)
                    if v2_out is not None:
                        shutil.rmtree(v2_out / "terminology-cache", ignore_errors=True)
                    for p in (classic_port, classic_proxy_port, v2_port, v2_proxy_port):
                        if p is not None:
                            ports.release(p)

        # Build combined summary across all chosen IGs
        ordered = [cached_results[ig["rank"]] for ig in chosen_igs if ig["rank"] in cached_results]
        ok_list = [r for r in ordered if r.get("status") == "ok"]
        has_classic = all("rust_vs_classic" in r for r in ok_list) and bool(ok_list)
        totals: dict[str, Any] = {
            "resources": sum(r["selected_example_count"] for r in ok_list),
            "tx_calls_sqlite_v2": sum(r["tx_calls"]["sqlite_v2"] for r in ok_list),
            "tx_calls_rust": sum(r["tx_calls"]["rust"] for r in ok_list),
            "rust_vs_sqlite_v2_oo_equal": sum(
                r["rust_vs_sqlite_v2"]["oo"]["equal_resources"] for r in ok_list
            ),
            "rust_vs_sqlite_v2_oo_issue_diffs": sum(
                r["rust_vs_sqlite_v2"]["oo"]["total_issue_diffs"] for r in ok_list
            ),
            "rust_vs_sqlite_v2_tx_func_diffs": sum(
                r["rust_vs_sqlite_v2"]["tx"]["paired_functional_diff_count"]
                for r in ok_list
            ),
        }
        if has_classic:
            totals.update(
                {
                    "tx_calls_classic": sum(r["tx_calls"]["classic"] for r in ok_list),
                    "rust_vs_classic_oo_equal": sum(
                        r["rust_vs_classic"]["oo"]["equal_resources"] for r in ok_list
                    ),
                    "rust_vs_classic_oo_issue_diffs": sum(
                        r["rust_vs_classic"]["oo"]["total_issue_diffs"] for r in ok_list
                    ),
                    "rust_vs_classic_tx_func_diffs": sum(
                        r["rust_vs_classic"]["tx"]["paired_functional_diff_count"]
                        for r in ok_list
                    ),
                    "sqlite_v2_vs_classic_oo_equal": sum(
                        r["sqlite_v2_vs_classic"]["oo"]["equal_resources"] for r in ok_list
                    ),
                    "sqlite_v2_vs_classic_oo_issue_diffs": sum(
                        r["sqlite_v2_vs_classic"]["oo"]["total_issue_diffs"] for r in ok_list
                    ),
                    "sqlite_v2_vs_classic_tx_func_diffs": sum(
                        r["sqlite_v2_vs_classic"]["tx"]["paired_functional_diff_count"]
                        for r in ok_list
                    ),
                }
            )
        summary = {
            "generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "mode": "2way" if args.two_way else "3way",
            "edition_set": args.edition_set,
            "rust_bin": str(args.rust_bin),
            "classic_js": None if args.two_way else str(args.classic_js),
            "sqlite_v2_js": str(args.sqlite_v2_js),
            "igs_total": len(ordered),
            "igs_ok": len(ok_list),
            "igs_error": len(ordered) - len(ok_list),
            "totals": totals,
            "per_ig": [
                {
                    "rank": r["rank"],
                    "package_id": r["package_id"],
                    "fhir_version": r["fhir_version"],
                    "status": r["status"],
                    "resources": r.get("selected_example_count", 0),
                    "tx_calls": r.get("tx_calls", {}),
                    "rust_vs_sqlite_v2": (
                        {
                            "oo_equal": r["rust_vs_sqlite_v2"]["oo"]["equal_resources"],
                            "oo_total": r["rust_vs_sqlite_v2"]["oo"]["total_resources"],
                            "oo_issue_diffs": r["rust_vs_sqlite_v2"]["oo"]["total_issue_diffs"],
                            "tx_equal": r["rust_vs_sqlite_v2"]["tx"]["paired_equal"],
                            "tx_func_diffs": r["rust_vs_sqlite_v2"]["tx"]["paired_functional_diff_count"],
                        }
                        if r.get("status") == "ok"
                        else {"error": r.get("error", "")[:240]}
                    ),
                    **(
                        {
                            "rust_vs_classic": {
                                "oo_equal": r["rust_vs_classic"]["oo"]["equal_resources"],
                                "oo_total": r["rust_vs_classic"]["oo"]["total_resources"],
                                "oo_issue_diffs": r["rust_vs_classic"]["oo"]["total_issue_diffs"],
                                "tx_equal": r["rust_vs_classic"]["tx"]["paired_equal"],
                                "tx_func_diffs": r["rust_vs_classic"]["tx"]["paired_functional_diff_count"],
                            },
                            "sqlite_v2_vs_classic": {
                                "oo_equal": r["sqlite_v2_vs_classic"]["oo"]["equal_resources"],
                                "oo_total": r["sqlite_v2_vs_classic"]["oo"]["total_resources"],
                                "oo_issue_diffs": r["sqlite_v2_vs_classic"]["oo"]["total_issue_diffs"],
                                "tx_equal": r["sqlite_v2_vs_classic"]["tx"]["paired_equal"],
                                "tx_func_diffs": r["sqlite_v2_vs_classic"]["tx"]["paired_functional_diff_count"],
                            },
                        }
                        if r.get("status") == "ok" and "rust_vs_classic" in r
                        else {}
                    ),
                }
                for r in ordered
            ],
        }
        summary_name = f"summary{tag_suffix}.json"
        summary_path = args.results_dir / summary_name
        summary_path.write_text(json.dumps(summary, indent=2) + "\n")
        print("\n=== SWEEP SUMMARY ===", flush=True)
        print(json.dumps(summary["totals"], indent=2), flush=True)
        print(f"Summary written to {summary_path}", flush=True)
        return 0
    finally:
        if v2_proxy is not None:
            v2_proxy.stop()
        if classic_proxy is not None:
            classic_proxy.stop()
        if rust_proxy is not None:
            rust_proxy.stop()
        stop_proc_group(v2_proc)
        stop_proc_group(classic_proc)
        stop_proc_group(rust_proc)
        for d in js_out_dirs:
            shutil.rmtree(d / "terminology-cache", ignore_errors=True)
        if not args.keep_work and work_dir_created:
            shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
