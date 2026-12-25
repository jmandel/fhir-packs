#!/usr/bin/env python3
"""Live end-to-end HL7 FHIR Validator dual-run differential harness (Rust vs JS).

Starts both the Rust fhirsmith-next server and the JS FHIRsmith server on identical
editions-r4dev-t269 manifests, puts a local HTTP logging proxy in front of each
-tx endpoint, runs HL7 validator_cli.jar twice over the exact same real FHIR IG
example resources & -ig profiles with isolated fresh -txCache directories, and diffs:
  (a) Every OperationOutcome validation issue (severity, code, details/text, expression)
      produced by the validator for every resource across all tested IGs, and
  (b) Every TX HTTP request and normalized response made by the validator.

Usage:
    flock ~/hobby/.agent-scratch/fhirsmith-next/heavy.lock \\
      python3 tools/ig_dual_run.py --report /tmp/ig-dual-run.json
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness import paths
from tx_harness.fhir_diff import (
    canon,
    diff_outcomes,
    diff_tx_traffic as _diff_tx_traffic,
    norm_str,
    parse_validator_outcomes,
    request_signature,
    response_aspects,
    strip_volatile,
)
from tx_harness.proxy import LoggingProxy, free_port
from tx_harness.servers import (
    prepare_js_pkgcache,
    prepare_t1_manifest as prepare_manifest,
    start_js405_server as start_js_server,
    start_rust_server,
    stop_proc_group,
    wait_ready,
)

REPO_ROOT = paths.repo_root()
SCRATCH = paths.fhirsmith_scratch()
DEFAULT_RUST_BIN = paths.default_rust_bin()
DEFAULT_JS_CHECKOUT = paths.js_repo(SCRATCH / "task204/js")
DEFAULT_VALIDATOR = paths.validator_jar()
DEFAULT_EDITIONS = paths.editions_dir()
DEFAULT_PSTORE = paths.package_store_dir()
DEFAULT_PKG_DIR = paths.pkg_dir()
DEFAULT_JS_PKGCACHE_SRC = paths.js_pkgcache_src()


def diff_tx_traffic(
    rust_recs: list[dict[str, Any]], js_recs: list[dict[str, Any]]
) -> dict[str, Any]:
    return _diff_tx_traffic(
        rust_recs,
        js_recs,
        "rust",
        "js",
        tx_resource_mode="count",
    )


# ---------------------------------------------------------------------------
# IG Suite Definitions
# ---------------------------------------------------------------------------


def _select_r4_package_examples(
    pkg_dir: Path, pkg_id: str, max_files: int = 0
) -> list[Path]:
    ex_dir = pkg_dir / pkg_id / "package/example"
    if not ex_dir.is_dir():
        raise FileNotFoundError(f"IG example directory not found: {ex_dir}")
    files = sorted(ex_dir.glob("*.json"))
    if max_files > 0 and len(files) > max_files:
        # Deterministic stratified selection maximizing terminology system & resourceType diversity
        key_systems = [
            "snomed.info/sct",
            "loinc.org",
            "rxnorm",
            "unitsofmeasure.org",
            "icd-10",
            "icd/release/11",
            "ama-assn.org/go/cpt",
            "hl7.org/fhir/sid/ndc",
            "ietf:bcp:47",
            "hl7.org/fhir/sid/cvx",
            "varnomen.hgvs.org",
            "urn:iso:std:iso:3166",
        ]
        chosen: list[Path] = []
        chosen_set: set[Path] = set()
        seen_rtypes: set[str] = set()
        # Pass 1: ensure every rare terminology system has examples included
        for sys_pat in key_systems:
            added = 0
            for f in files:
                if f in chosen_set:
                    continue
                txt = f.read_text(errors="ignore")
                if sys_pat in txt:
                    chosen.append(f)
                    chosen_set.add(f)
                    added += 1
                    if added >= 3 or len(chosen) >= max_files:
                        break
            if len(chosen) >= max_files:
                break
        # Pass 2: ensure every resourceType has at least one example
        if len(chosen) < max_files:
            for f in files:
                if f in chosen_set:
                    continue
                try:
                    rt = json.loads(f.read_text(errors="ignore")).get("resourceType", "")
                except Exception:
                    rt = ""
                if rt and rt not in seen_rtypes:
                    seen_rtypes.add(rt)
                    chosen.append(f)
                    chosen_set.add(f)
                    if len(chosen) >= max_files:
                        break
        # Pass 3: fill remaining slots deterministically in sorted order
        if len(chosen) < max_files:
            for f in files:
                if f not in chosen_set:
                    chosen.append(f)
                    chosen_set.add(f)
                    if len(chosen) >= max_files:
                        break
        files = sorted(chosen)
    return files


def _select_r5_resources(
    pkg_dir: Path, js_checkout: Path, max_files: int = 0
) -> list[Path]:
    files: list[Path] = []
    # 1. Official HL7 R5 clinical & terminology test instances from fhir-test-cases/r5
    r5_tc = js_checkout / "test-cache/fhir-test-cases/r5"
    tc_names = [
        "appointment-examplereq.json",
        "bundle-document-ips.json",
        "bundle-document-sections.json",
        "diagnosticreport-eric.json",
        "explanationofbenefit-example.json",
        "patient-container-example.json",
        "patient-name-extensions.json",
        "observation-example.xml",
        "patient-example.xml",
        "questionnaire-example.xml",
        "codesystem-example.xml",
        "conceptmap-example.xml",
    ]
    for name in tc_names:
        p = r5_tc / name
        if p.is_file():
            files.append(p)

    # 2. R5 conformance/terminology resources from hl7.fhir.uv.extensions#5.4.1
    #    that reference SNOMED, LOINC, RxNorm, BCP-47, UCUM, or THO
    ext_pkg = pkg_dir / "hl7.fhir.uv.extensions#5.4.1/package"
    if ext_pkg.is_dir():
        ext_hits: list[Path] = []
        for f in sorted(ext_pkg.glob("*.json")):
            if f.name in ("package.json", ".index.json"):
                continue
            txt = f.read_text(errors="ignore")
            if any(
                s in txt
                for s in (
                    "snomed.info/sct",
                    "loinc.org",
                    "rxnorm",
                    "ietf:bcp:47",
                    "unitsofmeasure.org",
                )
            ):
                ext_hits.append(f)
        # Also include up to 10 THO-referencing extension ValueSets/StructureDefinitions
        for f in sorted(ext_pkg.glob("ValueSet-*.json")):
            if f not in ext_hits:
                txt = f.read_text(errors="ignore")
                if "terminology.hl7.org" in txt:
                    ext_hits.append(f)
                    if len(ext_hits) >= 24:
                        break
        files.extend(ext_hits)

    if max_files > 0:
        files = files[:max_files]
    return files


def build_suites(
    pkg_dir: Path, js_checkout: Path, selected: list[str] | None, max_per_ig: int
) -> list[dict[str, Any]]:
    all_suites: list[dict[str, Any]] = [
        {
            "key": "us-core-8",
            "title": "US Core 8.0.0 (R4)",
            "release": "r4",
            "fhir_version": "4.0.1",
            "igs": ["hl7.fhir.us.core#8.0.0"],
            "selector": lambda: _select_r4_package_examples(
                pkg_dir, "hl7.fhir.us.core#8.0.0", max_per_ig
            ),
        },
        {
            "key": "ips-2",
            "title": "International Patient Summary 2.0.1 (R4)",
            "release": "r4",
            "fhir_version": "4.0.1",
            "igs": ["hl7.fhir.uv.ips#2.0.1"],
            "selector": lambda: _select_r4_package_examples(
                pkg_dir, "hl7.fhir.uv.ips#2.0.1", max_per_ig
            ),
        },
        {
            "key": "mcode-4",
            "title": "mCODE Oncology 4.0.0 (R4)",
            "release": "r4",
            "fhir_version": "4.0.1",
            "igs": ["hl7.fhir.us.mcode#4.0.0"],
            "selector": lambda: _select_r4_package_examples(
                pkg_dir, "hl7.fhir.us.mcode#4.0.0", max_per_ig
            ),
        },
        {
            "key": "genomics-3",
            "title": "Genomics Reporting 3.0.0 (R4)",
            "release": "r4",
            "fhir_version": "4.0.1",
            "igs": ["hl7.fhir.uv.genomics-reporting#3.0.0"],
            "selector": lambda: _select_r4_package_examples(
                pkg_dir, "hl7.fhir.uv.genomics-reporting#3.0.0", max_per_ig
            ),
        },
        {
            "key": "ipa-1",
            "title": "International Patient Access 1.1.0 (R4)",
            "release": "r4",
            "fhir_version": "4.0.1",
            "igs": ["hl7.fhir.uv.ipa#1.1.0"],
            "selector": lambda: _select_r4_package_examples(
                pkg_dir, "hl7.fhir.uv.ipa#1.1.0", max_per_ig
            ),
        },
        {
            "key": "r5-extensions-clinical",
            "title": "FHIR R5 Core + UV Extensions 5.4.1 & R5 Clinical Examples (R5)",
            "release": "r5",
            "fhir_version": "5.0.0",
            "igs": ["hl7.fhir.uv.extensions#5.4.1", "hl7.terminology.r5#7.5.0"],
            "selector": lambda: _select_r5_resources(pkg_dir, js_checkout, max_per_ig),
        },
    ]
    default_keys = ["us-core-8", "ips-2", "mcode-4", "genomics-3", "r5-extensions-clinical"]
    want = selected if selected else default_keys
    by_key = {s["key"]: s for s in all_suites}
    unknown = [k for k in want if k not in by_key]
    if unknown:
        raise SystemExit(f"Unknown --igs keys: {unknown}. Available: {sorted(by_key)}")
    result = []
    for k in want:
        s = dict(by_key[k])
        s["files"] = s.pop("selector")()
        result.append(s)
    return result


# ---------------------------------------------------------------------------
# HL7 Validator Execution
# ---------------------------------------------------------------------------


def run_validator(
    validator_jar: Path,
    fhir_version: str,
    igs: list[str],
    tx_url: str,
    tx_cache_dir: Path,
    input_files: list[Path],
    output_json: Path,
    log_path: Path,
    timeout_s: int = 900,
) -> dict[str, Any]:
    shutil.rmtree(tx_cache_dir, ignore_errors=True)
    tx_cache_dir.mkdir(parents=True, exist_ok=True)
    output_json.unlink(missing_ok=True)
    # Validator 7.0.5+ rejects plain HTTP loopback -tx URLs unless ssrfProtectionEnabled is false.
    settings_path = output_json.parent / "validator-settings.json"
    if not settings_path.exists():
        settings_path.write_text('{"ssrfProtectionEnabled":false}\n')
    cmd = [
        "java",
        "-Xmx4g",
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
        "-output",
        str(output_json),
    ]
    for ig in igs:
        cmd.extend(["-ig", ig])
    for f in input_files:
        cmd.append(str(f))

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
        tail = log_path.read_text(errors="replace")[-2500:]
        raise RuntimeError(
            f"Validator failed to write {output_json} (rc={res.returncode}).\nLog tail:\n{tail}"
        )
    return {
        "returncode": res.returncode,
        "elapsed_s": elapsed_s,
        "output_json": output_json,
        "log_path": log_path,
    }


# ---------------------------------------------------------------------------
# Main Orchestrator
# ---------------------------------------------------------------------------


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--rust-bin", type=Path, default=DEFAULT_RUST_BIN)
    ap.add_argument("--js-checkout", type=Path, default=DEFAULT_JS_CHECKOUT)
    ap.add_argument("--validator", type=Path, default=DEFAULT_VALIDATOR)
    ap.add_argument("--editions", type=Path, default=DEFAULT_EDITIONS)
    ap.add_argument("--package-store", type=Path, default=DEFAULT_PSTORE)
    ap.add_argument("--pkg-dir", type=Path, default=DEFAULT_PKG_DIR)
    ap.add_argument(
        "--igs",
        nargs="+",
        help="IG suite keys to run (default: us-core-8 ips-2 mcode-4 genomics-3 r5-extensions-clinical)",
    )
    ap.add_argument(
        "--max-per-ig",
        type=int,
        default=0,
        help="Optional deterministic max resources per IG (0 = all)",
    )
    ap.add_argument("--work-dir", type=Path, default=None)
    ap.add_argument("--keep-work", action="store_true")
    ap.add_argument("--report", type=Path, default=None, help="Write detailed JSON report")
    ap.add_argument("--validator-timeout", type=int, default=900)
    args = ap.parse_args()

    suites = build_suites(args.pkg_dir, args.js_checkout, args.igs, args.max_per_ig)
    for s in suites:
        if not s["files"]:
            raise SystemExit(f"Suite {s['key']} resolved 0 input files")

    work_dir_created = args.work_dir is None
    work_dir = (
        Path(tempfile.mkdtemp(prefix="ig-dual-run-"))
        if args.work_dir is None
        else args.work_dir.resolve()
    )
    work_dir.mkdir(parents=True, exist_ok=True)

    rust_port = free_port()
    rust_proc: subprocess.Popen[Any] | None = None
    rust_proxy: LoggingProxy | None = None
    js_proc: subprocess.Popen[Any] | None = None
    js_proxy: LoggingProxy | None = None
    js_out_dirs: list[Path] = []

    suite_reports: list[dict[str, Any]] = []
    started_at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())

    try:
        manifest_path = prepare_manifest(work_dir, rust_port, args.editions, args.pkg_dir)
        js_pkgcache = prepare_js_pkgcache(work_dir, args.pkg_dir)

        print(f"[setup] Starting Rust server ({args.rust_bin.name}) on port {rust_port}...", flush=True)
        t0 = time.monotonic()
        rust_proc, rust_log = start_rust_server(
            args.rust_bin, manifest_path, args.package_store, work_dir
        )
        wait_ready(rust_port, "r4", rust_proc, rust_log, timeout_s=300)
        wait_ready(rust_port, "r5", rust_proc, rust_log, timeout_s=60)
        print(f"[setup] Rust ready in {time.monotonic() - t0:.1f}s (serving /r4 and /r5)", flush=True)

        rust_proxy = LoggingProxy("127.0.0.1", rust_port)
        rust_proxy_port = rust_proxy.start()

        # Group suites by FHIR release so JS starts once per release (r4, then r5)
        releases_needed = list(dict.fromkeys(s["release"] for s in suites))
        for release in releases_needed:
            rel_suites = [s for s in suites if s["release"] == release]
            js_port = free_port()
            print(f"[setup] Starting JS server ({release}) on port {js_port}...", flush=True)
            t1 = time.monotonic()
            js_proc, js_log, js_out = start_js_server(
                release, js_port, manifest_path, args.js_checkout, js_pkgcache, work_dir
            )
            js_out_dirs.append(js_out)
            wait_ready(js_port, release, js_proc, js_log, timeout_s=300)
            print(f"[setup] JS ({release}) ready in {time.monotonic() - t1:.1f}s", flush=True)

            js_proxy = LoggingProxy("127.0.0.1", js_port)
            js_proxy_port = js_proxy.start()

            try:
                for suite in rel_suites:
                    key = suite["key"]
                    files = suite["files"]
                    print(
                        f"\n[run] {suite['title']} ({len(files)} resources, IGs={suite['igs']})",
                        flush=True,
                    )
                    s_dir = work_dir / f"suite-{key}"
                    s_dir.mkdir(parents=True, exist_ok=True)

                    # Run 1: Rust TX
                    rust_proxy.reset_records()
                    rust_val = run_validator(
                        validator_jar=args.validator,
                        fhir_version=suite["fhir_version"],
                        igs=suite["igs"],
                        tx_url=f"http://127.0.0.1:{rust_proxy_port}/{release}",
                        tx_cache_dir=s_dir / "txcache-rust",
                        input_files=files,
                        output_json=s_dir / "oo-rust.json",
                        log_path=s_dir / "validator-rust.log",
                        timeout_s=args.validator_timeout,
                    )
                    rust_recs = rust_proxy.reset_records()
                    print(
                        f"  Rust: rc={rust_val['returncode']} elapsed={rust_val['elapsed_s']}s "
                        f"tx_calls={len(rust_recs)}",
                        flush=True,
                    )

                    # Run 2: JS TX
                    js_proxy.reset_records()
                    js_val = run_validator(
                        validator_jar=args.validator,
                        fhir_version=suite["fhir_version"],
                        igs=suite["igs"],
                        tx_url=f"http://127.0.0.1:{js_proxy_port}/{release}",
                        tx_cache_dir=s_dir / "txcache-js",
                        input_files=files,
                        output_json=s_dir / "oo-js.json",
                        log_path=s_dir / "validator-js.log",
                        timeout_s=args.validator_timeout,
                    )
                    js_recs = js_proxy.reset_records()
                    print(
                        f"  JS  : rc={js_val['returncode']} elapsed={js_val['elapsed_s']}s "
                        f"tx_calls={len(js_recs)}",
                        flush=True,
                    )

                    rust_oo = parse_validator_outcomes(s_dir / "oo-rust.json")
                    js_oo = parse_validator_outcomes(s_dir / "oo-js.json")
                    oo_diff = diff_outcomes(rust_oo, js_oo)
                    tx_diff = diff_tx_traffic(rust_recs, js_recs)

                    print(
                        f"  DIFF: OO resources equal={oo_diff['equal_resources']}/{oo_diff['total_resources']} "
                        f"(issue_diffs={oo_diff['total_issue_diffs']}) | "
                        f"TX calls Rust={tx_diff['rust_call_count']} JS={tx_diff['js_call_count']} "
                        f"equal={tx_diff['paired_equal']} meta={tx_diff['paired_metadata_only']} "
                        f"func_diffs={tx_diff['paired_functional_diff_count']} "
                        f"unmatched=+{tx_diff['rust_only_req_count']}/-{tx_diff['js_only_req_count']}",
                        flush=True,
                    )

                    suite_reports.append(
                        {
                            "key": key,
                            "title": suite["title"],
                            "release": release,
                            "fhir_version": suite["fhir_version"],
                            "igs": suite["igs"],
                            "input_file_count": len(files),
                            "rust_elapsed_s": rust_val["elapsed_s"],
                            "js_elapsed_s": js_val["elapsed_s"],
                            "rust_validator_rc": rust_val["returncode"],
                            "js_validator_rc": js_val["returncode"],
                            "oo_diff": oo_diff,
                            "tx_diff": tx_diff,
                        }
                    )
            finally:
                js_proxy.stop()
                js_proxy = None
                stop_proc_group(js_proc)
                js_proc = None
                # Remove copied terminology-cache immediately to keep disk footprint tiny
                shutil.rmtree(js_out / "terminology-cache", ignore_errors=True)

        summary = {
            "started_at": started_at,
            "rust_bin": str(args.rust_bin),
            "js_checkout": str(args.js_checkout),
            "validator": str(args.validator),
            "editions": str(args.editions),
            "totals": {
                "suites": len(suite_reports),
                "resources": sum(s["oo_diff"]["total_resources"] for s in suite_reports),
                "oo_equal_resources": sum(s["oo_diff"]["equal_resources"] for s in suite_reports),
                "oo_differing_resources": sum(
                    s["oo_diff"]["differing_resource_count"] for s in suite_reports
                ),
                "oo_total_issue_diffs": sum(
                    s["oo_diff"]["total_issue_diffs"] for s in suite_reports
                ),
                "tx_calls_rust": sum(s["tx_diff"]["rust_call_count"] for s in suite_reports),
                "tx_calls_js": sum(s["tx_diff"]["js_call_count"] for s in suite_reports),
                "tx_paired_equal": sum(s["tx_diff"]["paired_equal"] for s in suite_reports),
                "tx_paired_metadata_only": sum(
                    s["tx_diff"]["paired_metadata_only"] for s in suite_reports
                ),
                "tx_functional_diffs": sum(
                    s["tx_diff"]["paired_functional_diff_count"] for s in suite_reports
                ),
                "tx_rust_only": sum(s["tx_diff"]["rust_only_req_count"] for s in suite_reports),
                "tx_js_only": sum(s["tx_diff"]["js_only_req_count"] for s in suite_reports),
            },
            "suites": suite_reports,
        }

        print("\n=== SUMMARY ===")
        print(json.dumps(summary["totals"], indent=2))

        if args.report:
            args.report.parent.mkdir(parents=True, exist_ok=True)
            args.report.write_text(json.dumps(summary, indent=2))
            print(f"Wrote detailed report to {args.report}")

        return 0
    finally:
        if js_proxy is not None:
            js_proxy.stop()
        if rust_proxy is not None:
            rust_proxy.stop()
        stop_proc_group(js_proc)
        stop_proc_group(rust_proc)
        for d in js_out_dirs:
            shutil.rmtree(d / "terminology-cache", ignore_errors=True)
        if not args.keep_work and work_dir_created:
            shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
