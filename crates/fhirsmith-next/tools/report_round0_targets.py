"""Compare one complete, 50-client Round 0 run with the authors' published TermBox targets."""

import argparse
import json
from pathlib import Path

from report_tx_benchmark import CASES, adjudication_report
from tx_benchmark_sources import file_hash


def read(path):
    return json.loads(path.read_bytes())


def comparison(run, published, ledger):
    method = read(run / "method.json")
    if method["vus"] != 50 or method["per_case_seconds"] != 30 or set(method["cases"]) != set(CASES):
        raise ValueError("Expected all 20 cases with 50 clients and 30 seconds per case")
    binary = Path(method["binary"])
    if file_hash(binary) != method["sha256"]:
        raise ValueError("The benchmark executable changed since capture")
    audit = adjudication_report(ledger)
    if audit["candidate_sha256"] != method["sha256"] or audit["source_binding"] != "verified local launch":
        raise ValueError("The response ledger belongs to a different executable or has unverified sources")
    public = read(published)
    termbox = next(s for s in public["servers"] if s["id"] == "termbox")
    candidate = run / "results" / run.name / "candidate"
    preflight = read(candidate / "preflight.json")["tests"]
    if set(preflight) != set(CASES):
        raise ValueError("Incomplete preflight")
    rows = {}
    for case, name in CASES.items():
        path = candidate / "benchmark" / f"{case}_vus50.json"
        cell = read(path)
        if (cell["test"], cell["run"], cell["vus"]) != (case, run.name, 50):
            raise ValueError(f"Mislabeled benchmark cell {path}")
        if cell["iterations"] <= 0 or cell["throughput"] <= 0 or cell["iterations"] / cell["throughput"] < 29.9:
            raise ValueError(f"Incomplete 30-second measurement for {case}")
        target = termbox["benchmark"][case]["50"]
        rows[case] = {
            "query": name,
            "preflight": preflight[case]["status"],
            "rust": {k: cell[k] for k in ("duration", "iterations", "throughput", "error_rate", "checks_pass", "checks_fail")},
            "termbox": target,
            "rust_p95_below_published": cell["duration"]["p95"] < target["p95"],
            "k6_cell_sha256": file_hash(path),
        }
    return {
        "run": run.name,
        "candidate_sha256": method["sha256"],
        "manifest_sha256": file_hash(run / "manifest.json"),
        "duration_per_case_seconds": method["per_case_seconds"],
        "clients": method["vus"],
        "rust_allocator": method["server_allocator"],
        "published_source_sha256": file_hash(published),
        "published_host": public["host"],
        "termbox_version": termbox["version"],
        "source_adjudication": audit,
        "rows": rows,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="directory with method.json and upstream k6 results")
    parser.add_argument("published", type=Path, help="upstream site/src/data/round-0.json")
    parser.add_argument("ledger", type=Path, help="source-bound deterministic adjudication for this executable")
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    result = comparison(args.run.resolve(), args.published, args.ledger)
    args.out.write_text(json.dumps(result, indent=2) + "\n")
