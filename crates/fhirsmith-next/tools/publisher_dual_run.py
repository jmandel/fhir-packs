#!/usr/bin/env python3
"""Full Live HL7 IG Publisher (publisher.jar) End-to-End Dual-Run Harness.

Runs the full HL7 FHIR IG Publisher (`publisher.jar`) end-to-end TWICE per IG:
  1. Oracle   : Classic JS `origin/main` (`604b9c39`) — mmap SNOMED v21 `.cache`,
                classic LOINC/CPT/NDC/ICD-11/OMOP/UNII, pre-PR-#489 `rxnorm-v2`.
  2. Candidate: Rust `fhirsmith-next` — identical 16-edition `editions-r4dev-t269/*.db`
                set, `hgvs_validation_url: null`, matched THO & file resources.

Each Publisher run executes in its own isolated copy of the IG repository with a
fresh empty `input-cache/txcache` directory, `-tx http://127.0.0.1:<proxy>/r4`,
`-ecosystem n/a`, and `-Dfhir.settings.path=<settings.json>` (with
`ssrfProtectionEnabled: false`), serialized under `heavy.lock`.

Both `output/qa.json` / `output/qa.xml` / `output/qa.txt` AND every TX HTTP
request & normalized response captured by the transparent logging proxies are
diffed and saved to a compact JSON summary per IG, after which the temporary
IG build copies (`output/`, `temp/`, `input-cache/txcache`) are deleted.

Ports are allocated strictly within 19630..19659 by default.
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import shutil
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness import paths
from tx_harness.fhir_diff import (
    canon,
    classify_tx_op,
    diff_outcomes,
    diff_tx_traffic as _diff_tx_traffic,
    norm_str,
    request_signature,
    response_aspects as _response_aspects,
    strip_volatile,
)
from tx_harness.proxy import LoggingProxy, PortPool
from tx_harness.servers import (
    copy_reflink,
    prepare_aligned_rust_manifest,
    start_aligned_js_server,
    start_rust_server,
    stop_proc_group,
    wait_ready,
)

REPO_ROOT = paths.repo_root()
FN_SCRATCH = paths.fhirsmith_scratch()
TASK261_DIR = FN_SCRATCH / "task261"

DEFAULT_PUBLISHER_JAR = paths.publisher_jar()
DEFAULT_SUSHI_BIN_DIR = paths.sushi_bin_dir()
DEFAULT_RUST_BIN = paths.default_rust_bin()
DEFAULT_CLASSIC_JS = TASK261_DIR / "js-classic-pub"
DEFAULT_EDITIONS = paths.editions_dir()
DEFAULT_PSTORE = paths.package_store_dir()
DEFAULT_PKG_DIR = paths.pkg_dir()
DEFAULT_HEAVY_LOCK = paths.heavy_lock()

PORT_MIN = 19630
PORT_MAX = 19659
FHIR_NS = "{http://hl7.org/fhir}"


def response_aspects(a: dict[str, Any], b: dict[str, Any]) -> list[str]:
    return _response_aspects(a, b, recurse_bundles=True)


# ---------------------------------------------------------------------------
# IG Publisher Execution
# ---------------------------------------------------------------------------


def prepare_ig_copy(src_repo: Path, dest_dir: Path) -> None:
    shutil.rmtree(dest_dir, ignore_errors=True)
    dest_dir.parent.mkdir(parents=True, exist_ok=True)
    copy_reflink(src_repo, dest_dir)
    for sub in ("output", "temp", "template", ".git", "input-cache/txcache"):
        shutil.rmtree(dest_dir / sub, ignore_errors=True)
    (dest_dir / "input-cache/txcache").mkdir(parents=True, exist_ok=True)


def run_publisher(
    publisher_jar: Path,
    ig_dir: Path,
    tx_url: str,
    log_path: Path,
    settings_path: Path,
    tmp_dir: Path,
    pkg_cache_folder: Path | None = None,
    flock_path: Path | None = None,
    timeout_s: int = 1200,
) -> dict[str, Any]:
    tmp_dir.mkdir(parents=True, exist_ok=True)
    if not settings_path.exists():
        settings_path.write_text('{"ssrfProtectionEnabled":false}\n')

    java_cmd = [
        "java",
        "-Xmx4g",
        "-Xss8m",
        f"-Djava.io.tmpdir={tmp_dir}",
        f"-Dfhir.settings.path={settings_path}",
        "-jar",
        str(publisher_jar),
        "-ig",
        str(ig_dir),
        "-tx",
        tx_url,
        "-ecosystem",
        "n/a",
    ]
    if pkg_cache_folder is not None:
        java_cmd.extend(["-package-cache-folder", str(pkg_cache_folder)])

    cmd = ["flock", str(flock_path), *java_cmd] if flock_path else java_cmd

    env = dict(os.environ)
    if DEFAULT_SUSHI_BIN_DIR.is_dir():
        env["PATH"] = f"{DEFAULT_SUSHI_BIN_DIR}:{env.get('PATH', '')}"
    env["TMPDIR"] = str(tmp_dir)

    t0 = time.monotonic()
    with log_path.open("w") as log_fh:
        res = subprocess.run(
            cmd,
            cwd=str(ig_dir),
            env=env,
            stdout=log_fh,
            stderr=subprocess.STDOUT,
            timeout=timeout_s,
        )
    elapsed_s = round(time.monotonic() - t0, 2)

    qa_json_path = ig_dir / "output/qa.json"
    qa_xml_path = ig_dir / "output/qa.xml"
    qa_txt_path = ig_dir / "output/qa.txt"
    qa_tx_path = ig_dir / "output/qa-txservers.html"
    if not qa_json_path.is_file():
        tail = log_path.read_text(errors="replace")[-2500:] if log_path.is_file() else ""
        raise RuntimeError(
            f"IG Publisher failed to produce {qa_json_path} (rc={res.returncode}, {elapsed_s}s).\n"
            f"Log tail:\n{tail}"
        )

    return {
        "returncode": res.returncode,
        "elapsed_s": elapsed_s,
        "qa_json": json.loads(qa_json_path.read_text(encoding="utf-8")),
        "qa_xml_issues": parse_qa_xml(qa_xml_path, ig_dir) if qa_xml_path.is_file() else {},
        "qa_txt_issues": parse_qa_txt(qa_txt_path, ig_dir) if qa_txt_path.is_file() else {},
        "qa_txservers_html": qa_tx_path.read_text(encoding="utf-8", errors="replace")
        if qa_tx_path.is_file()
        else "",
    }


# ---------------------------------------------------------------------------
# QA Normalization & Diffing (qa.json + qa.xml + qa.txt)
# ---------------------------------------------------------------------------


def parse_qa_xml(qa_xml_path: Path, ig_dir: Path) -> dict[str, list[dict[str, Any]]]:
    """Parse IG Publisher output/qa.xml (FHIR Bundle of OperationOutcomes)."""
    root = ET.parse(qa_xml_path).getroot()
    outcomes: dict[str, list[dict[str, Any]]] = {}

    def get_val(elem: ET.Element | None) -> str:
        return elem.attrib.get("value", "") if elem is not None else ""

    for idx, entry in enumerate(root.findall(f"{FHIR_NS}entry")):
        oo = entry.find(f"{FHIR_NS}resource/{FHIR_NS}OperationOutcome")
        if oo is None:
            continue
        file_label = ""
        for ext in oo.findall(f"{FHIR_NS}extension"):
            if ext.attrib.get("url", "").endswith("operationoutcome-file"):
                file_label = get_val(ext.find(f"{FHIR_NS}valueString"))
                break
        if not file_label:
            file_label = f"n/a-{idx}"
        file_label = norm_str(file_label, ig_dir=ig_dir)

        issues: list[dict[str, Any]] = []
        for iss in oo.findall(f"{FHIR_NS}issue"):
            msg_id = ""
            src = ""
            for ext in iss.findall(f"{FHIR_NS}extension"):
                url = ext.attrib.get("url", "")
                if url.endswith("operationoutcome-message-id"):
                    msg_id = get_val(ext.find(f"{FHIR_NS}valueCode")) or get_val(
                        ext.find(f"{FHIR_NS}valueString")
                    )
                elif url.endswith("operationoutcome-issue-source"):
                    src = get_val(ext.find(f"{FHIR_NS}valueString")) or get_val(
                        ext.find(f"{FHIR_NS}valueCode")
                    )
            severity = get_val(iss.find(f"{FHIR_NS}severity"))
            code = get_val(iss.find(f"{FHIR_NS}code"))
            details_text = get_val(iss.find(f"{FHIR_NS}details/{FHIR_NS}text"))
            exprs = [
                norm_str(get_val(e), ig_dir=ig_dir)
                for e in iss.findall(f"{FHIR_NS}expression")
            ]
            issues.append(
                {
                    "severity": severity,
                    "code": code,
                    "source": src,
                    "message_id": msg_id,
                    "details_text": details_text,
                    "norm_text": norm_str(details_text, ig_dir=ig_dir),
                    "expression": exprs,
                }
            )
        outcomes.setdefault(file_label, []).extend(issues)
    return outcomes


def parse_qa_txt(qa_txt_path: Path, ig_dir: Path) -> dict[str, list[str]]:
    """Parse IG Publisher output/qa.txt grouped by == <section> == headings."""
    sections: dict[str, list[str]] = {}
    current: str | None = None
    for raw_line in qa_txt_path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = raw_line.strip()
        if line.startswith("== ") and line.endswith(" =="):
            current = norm_str(line[3:-3].strip(), ig_dir=ig_dir)
            sections.setdefault(current, [])
            continue
        if current is None or not line:
            continue
        if line.startswith(("ERROR:", "WARNING:", "INFORMATION:", "FATAL:")):
            sections[current].append(norm_str(line, ig_dir=ig_dir))
    return sections


def diff_qa(
    rust_run: dict[str, Any],
    classic_run: dict[str, Any],
    max_diff_files: int = 100,
) -> dict[str, Any]:
    rj, cj = rust_run["qa_json"], classic_run["qa_json"]
    metric_keys = (
        "errs",
        "warnings",
        "hints",
        "broken-links",
        "suppressed-hints",
        "suppressed-warnings",
    )
    qa_json_summary = {
        "rust": {k: rj.get(k) for k in metric_keys},
        "classic": {k: cj.get(k) for k in metric_keys},
        "delta": {
            k: (rj.get(k, 0) or 0) - (cj.get(k, 0) or 0) for k in metric_keys
        },
    }

    xml_diff = diff_outcomes(
        rust_run["qa_xml_issues"],
        classic_run["qa_xml_issues"],
        "rust",
        "classic",
        max_diff_resources=max_diff_files,
        include_message_id=True,
    )

    # Also cross-check qa.txt line-level diffs
    r_txt = rust_run["qa_txt_issues"]
    c_txt = classic_run["qa_txt_issues"]
    txt_diff_sections = 0
    txt_diff_lines = 0
    for sec in sorted(set(r_txt) | set(c_txt)):
        rc = collections.Counter(r_txt.get(sec, []))
        cc = collections.Counter(c_txt.get(sec, []))
        if rc != cc:
            txt_diff_sections += 1
            txt_diff_lines += sum((rc - cc).values()) + sum((cc - rc).values())

    return {
        "qa_json": qa_json_summary,
        "qa_xml": {
            "total_files": xml_diff["total_resources"],
            "equal_files": xml_diff["equal_resources"],
            "differing_file_count": xml_diff["differing_resource_count"],
            "total_issue_diffs": xml_diff["total_issue_diffs"],
            "rust_issue_totals": xml_diff["rust_issue_totals"],
            "classic_issue_totals": xml_diff["classic_issue_totals"],
            "differing_files": xml_diff["differing_resources"],
        },
        "qa_txt": {
            "differing_sections": txt_diff_sections,
            "differing_lines": txt_diff_lines,
        },
        "tx_server_leak_check": {
            "rust_mentions_tx_fhir_org": "tx.fhir.org" in rust_run["qa_txservers_html"],
            "classic_mentions_tx_fhir_org": "tx.fhir.org"
            in classic_run["qa_txservers_html"],
        },
    }


def diff_tx_traffic(
    rust_recs: list[dict[str, Any]],
    classic_recs: list[dict[str, Any]],
    max_stored_diffs: int = 80,
) -> dict[str, Any]:
    raw = _diff_tx_traffic(
        rust_recs,
        classic_recs,
        "rust",
        "classic",
        max_stored_diffs=max_stored_diffs,
        max_only_reqs=40,
        compact_bodies=True,
        compact_preview_len=2500,
        include_req_body=True,
        recurse_bundles=True,
        op_classifier="tx_op",
    )
    return {
        "rust_call_count": raw["rust_call_count"],
        "classic_call_count": raw["classic_call_count"],
        "op_counts_rust": dict(sorted(raw["rust_ops"].items())),
        "op_counts_classic": dict(sorted(raw["classic_ops"].items())),
        "paired_equal": raw["paired_equal"],
        "paired_metadata_only": raw["paired_metadata_only"],
        "paired_functional_diff_total": raw["paired_functional_diff_count"],
        "diff_by_op": raw["diff_by_op"],
        "aspect_counts": dict(sorted(raw["aspect_counts"].items())),
        "rust_only_total": raw["rust_only_req_count"],
        "classic_only_total": raw["classic_only_req_count"],
        "paired_functional_diffs": raw["functional_diffs"],
        "rust_only_reqs": raw["rust_only_requests"],
        "classic_only_reqs": raw["classic_only_requests"],
    }


# ---------------------------------------------------------------------------
# Main Orchestrator
# ---------------------------------------------------------------------------


def parse_ig_arg(spec: str) -> tuple[str, Path]:
    if "=" in spec:
        name, path_s = spec.split("=", 1)
        return name.strip(), Path(path_s).resolve()
    p = Path(spec).resolve()
    return p.name, p


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Full HL7 IG Publisher dual-run: Classic JS Oracle vs Rust"
    )
    ap.add_argument(
        "--ig",
        action="append",
        required=True,
        help="IG repo path or name=path (repeatable)",
    )
    ap.add_argument("--release", default="r4", choices=["r4", "r5"])
    ap.add_argument("--publisher-jar", type=Path, default=DEFAULT_PUBLISHER_JAR)
    ap.add_argument("--rust-bin", type=Path, default=DEFAULT_RUST_BIN)
    ap.add_argument("--classic-js", type=Path, default=DEFAULT_CLASSIC_JS)
    ap.add_argument("--editions-dir", type=Path, default=DEFAULT_EDITIONS)
    ap.add_argument("--pstore-dir", type=Path, default=DEFAULT_PSTORE)
    ap.add_argument("--pkg-dir", type=Path, default=DEFAULT_PKG_DIR)
    ap.add_argument(
        "--pkg-cache-folder",
        type=Path,
        default=None,
        help="Optional -package-cache-folder for publisher.jar (defaults to ~/.fhir/packages)",
    )
    ap.add_argument("--work-dir", type=Path, default=TASK261_DIR / "pub-work/runtime")
    ap.add_argument("--out-dir", type=Path, default=TASK261_DIR / "pub-work/results")
    ap.add_argument("--port-min", type=int, default=PORT_MIN)
    ap.add_argument("--port-max", type=int, default=PORT_MAX)
    ap.add_argument("--flock", type=Path, default=DEFAULT_HEAVY_LOCK)
    ap.add_argument("--no-flock", action="store_true")
    ap.add_argument("--timeout", type=int, default=1200)
    ap.add_argument("--keep-work", action="store_true")
    ap.add_argument("--keep-raw-tx", action="store_true")
    args = ap.parse_args()

    igs = [parse_ig_arg(s) for s in args.ig]
    for name, repo in igs:
        if not repo.is_dir():
            print(f"ERROR: IG repo directory not found for {name}: {repo}", file=sys.stderr)
            return 2

    args.work_dir.mkdir(parents=True, exist_ok=True)
    args.out_dir.mkdir(parents=True, exist_ok=True)

    ports = PortPool(args.port_min, args.port_max)
    rust_port = ports.alloc()
    classic_port = ports.alloc()
    rust_proxy_port = ports.alloc()
    classic_proxy_port = ports.alloc()

    manifest_path, res_by_rel = prepare_aligned_rust_manifest(
        args.work_dir,
        rust_port,
        args.editions_dir,
        args.pkg_dir,
        edition_set="matched16",
        include_r3=False,
        manifest_name="manifest-pub-dual.json",
        default_loinc=None,
    )

    rust_proc: subprocess.Popen[Any] | None = None
    classic_proc: subprocess.Popen[Any] | None = None
    rust_proxy: LoggingProxy | None = None
    classic_proxy: LoggingProxy | None = None
    classic_data_dir: Path | None = None

    flock_path = None if args.no_flock else args.flock

    try:
        print(
            f"[setup] Starting Rust ({args.rust_bin.name}) on :{rust_port} "
            f"and Classic JS ({args.classic_js.name}) on :{classic_port}...",
            flush=True,
        )
        rust_proc, rust_log = start_rust_server(
            args.rust_bin, manifest_path, args.pstore_dir, args.work_dir
        )
        classic_proc, classic_log, classic_data_dir = start_aligned_js_server(
            "classic",
            args.release,
            classic_port,
            args.classic_js,
            args.editions_dir,
            args.pkg_dir,
            res_by_rel,
            args.work_dir,
        )

        wait_ready(rust_port, args.release, rust_proc, rust_log)
        print(f"[setup] Rust ready on :{rust_port}/{args.release}", flush=True)
        wait_ready(classic_port, args.release, classic_proc, classic_log)
        print(f"[setup] Classic JS ready on :{classic_port}/{args.release}", flush=True)

        rust_proxy = LoggingProxy("127.0.0.1", rust_port, listen_port=rust_proxy_port)
        classic_proxy = LoggingProxy(
            "127.0.0.1", classic_port, listen_port=classic_proxy_port
        )
        rust_proxy.start()
        classic_proxy.start()

        all_summaries: list[dict[str, Any]] = []
        settings_path = args.work_dir / "publisher-settings.json"
        tmp_dir = args.work_dir / "java-tmp"

        for name, repo_path in igs:
            ig_sha = ""
            try:
                ig_sha = subprocess.check_output(
                    ["git", "-C", str(repo_path), "rev-parse", "--short", "HEAD"],
                    text=True,
                ).strip()
            except Exception:
                pass

            print(f"\n=== [{name}] ({ig_sha}) Starting dual IG Publisher run ===", flush=True)
            ig_work = args.work_dir / f"ig-{name}"
            classic_ig_dir = ig_work / "run-classic"
            rust_ig_dir = ig_work / "run-rust"

            prepare_ig_copy(repo_path, classic_ig_dir)
            prepare_ig_copy(repo_path, rust_ig_dir)

            # 1. Classic JS Oracle run
            classic_proxy.reset_records()
            classic_tx_url = f"http://127.0.0.1:{classic_proxy_port}/{args.release}"
            print(f"  [{name}] Running publisher.jar vs Classic JS ({classic_tx_url})...", flush=True)
            classic_res = run_publisher(
                publisher_jar=args.publisher_jar,
                ig_dir=classic_ig_dir,
                tx_url=classic_tx_url,
                log_path=args.out_dir / f"{name}-classic-pub.log",
                settings_path=settings_path,
                tmp_dir=tmp_dir,
                pkg_cache_folder=args.pkg_cache_folder,
                flock_path=flock_path,
                timeout_s=args.timeout,
            )
            classic_recs = classic_proxy.reset_records()
            print(
                f"  [{name}] Classic done in {classic_res['elapsed_s']}s: "
                f"tx={len(classic_recs)}, errs={classic_res['qa_json'].get('errs')}, "
                f"warn={classic_res['qa_json'].get('warnings')}, hints={classic_res['qa_json'].get('hints')}",
                flush=True,
            )

            # 2. Rust run
            rust_proxy.reset_records()
            rust_tx_url = f"http://127.0.0.1:{rust_proxy_port}/{args.release}"
            print(f"  [{name}] Running publisher.jar vs Rust ({rust_tx_url})...", flush=True)
            rust_res = run_publisher(
                publisher_jar=args.publisher_jar,
                ig_dir=rust_ig_dir,
                tx_url=rust_tx_url,
                log_path=args.out_dir / f"{name}-rust-pub.log",
                settings_path=settings_path,
                tmp_dir=tmp_dir,
                pkg_cache_folder=args.pkg_cache_folder,
                flock_path=flock_path,
                timeout_s=args.timeout,
            )
            rust_recs = rust_proxy.reset_records()
            print(
                f"  [{name}] Rust done in {rust_res['elapsed_s']}s: "
                f"tx={len(rust_recs)}, errs={rust_res['qa_json'].get('errs')}, "
                f"warn={rust_res['qa_json'].get('warnings')}, hints={rust_res['qa_json'].get('hints')}",
                flush=True,
            )

            qa_diff = diff_qa(rust_res, classic_res)
            tx_diff = diff_tx_traffic(rust_recs, classic_recs)

            result = {
                "ig": name,
                "ig_sha": ig_sha,
                "release": args.release,
                "rust_bin": str(args.rust_bin),
                "classic_js": str(args.classic_js),
                "publisher_jar": str(args.publisher_jar),
                "classic_elapsed_s": classic_res["elapsed_s"],
                "rust_elapsed_s": rust_res["elapsed_s"],
                "classic_rc": classic_res["returncode"],
                "rust_rc": rust_res["returncode"],
                "qa_diff": qa_diff,
                "tx_diff": tx_diff,
            }

            out_file = args.out_dir / f"{name}.json"
            out_file.write_text(json.dumps(result, indent=2) + "\n")

            if args.keep_raw_tx:
                (args.out_dir / f"{name}-tx-classic.json").write_text(
                    json.dumps(classic_recs)
                )
                (args.out_dir / f"{name}-tx-rust.json").write_text(
                    json.dumps(rust_recs)
                )

            print(
                f"  [{name}] SUMMARY: QA diff files={qa_diff['qa_xml']['differing_file_count']} "
                f"(issue_diffs={qa_diff['qa_xml']['total_issue_diffs']}), "
                f"TX paired_equal={tx_diff['paired_equal']}, "
                f"metadata_only={tx_diff['paired_metadata_only']}, "
                f"functional_diffs={tx_diff['paired_functional_diff_total']}, "
                f"rust_only={tx_diff['rust_only_total']}, "
                f"classic_only={tx_diff['classic_only_total']}",
                flush=True,
            )
            all_summaries.append(
                {
                    "ig": name,
                    "ig_sha": ig_sha,
                    "classic_elapsed_s": classic_res["elapsed_s"],
                    "rust_elapsed_s": rust_res["elapsed_s"],
                    "qa_json": qa_diff["qa_json"],
                    "qa_xml_differing_files": qa_diff["qa_xml"]["differing_file_count"],
                    "qa_xml_issue_diffs": qa_diff["qa_xml"]["total_issue_diffs"],
                    "tx_rust_calls": tx_diff["rust_call_count"],
                    "tx_classic_calls": tx_diff["classic_call_count"],
                    "tx_paired_equal": tx_diff["paired_equal"],
                    "tx_paired_metadata_only": tx_diff["paired_metadata_only"],
                    "tx_paired_functional_diffs": tx_diff["paired_functional_diff_total"],
                    "tx_rust_only": tx_diff["rust_only_total"],
                    "tx_classic_only": tx_diff["classic_only_total"],
                    "tx_diff_by_op": tx_diff["diff_by_op"],
                    "tx_aspect_counts": tx_diff["aspect_counts"],
                    "op_counts_rust": tx_diff["op_counts_rust"],
                    "op_counts_classic": tx_diff["op_counts_classic"],
                }
            )

            if not args.keep_work:
                shutil.rmtree(ig_work, ignore_errors=True)

        (args.out_dir / "summary.json").write_text(
            json.dumps(all_summaries, indent=2) + "\n"
        )
        print(f"\n[done] Wrote summary to {args.out_dir / 'summary.json'}", flush=True)
        return 0
    finally:
        if rust_proxy is not None:
            rust_proxy.stop()
        if classic_proxy is not None:
            classic_proxy.stop()
        stop_proc_group(rust_proc)
        stop_proc_group(classic_proc)
        if not args.keep_work and classic_data_dir is not None:
            shutil.rmtree(classic_data_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
