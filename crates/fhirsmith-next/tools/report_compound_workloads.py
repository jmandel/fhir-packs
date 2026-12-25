"""Summarize matched TX-055 workload captures, operator incidence and published targets."""
import argparse
from collections import Counter, defaultdict
import gzip
import hashlib
import json
import math
from pathlib import Path
import re
import statistics

from replay_r4_report import canonical

REPO = Path(__file__).resolve().parents[1]
SPLITS = ("development", "evaluation")
RELEASES = ("r4", "r5")
ARMS = ("base", "candidate", "candidate-reverse", "base-reverse")


def read(path):
    return json.loads(path.read_bytes())


def lines(path):
    with path.open("rb") as stream:
        yield from map(json.loads, stream)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def markers(path):
    hits = Counter()
    for line in path.read_text().splitlines():
        match = re.fullmatch(r"TX055_TRACE (\S+) (\d+)", line)
        if match:
            hits[match[1]] |= int(match[2])
    return hits


def quantiles(items):
    values = sorted(items)
    return {
        "n": len(values),
        "p50": round(statistics.median(values), 4),
        "p95": round(values[math.ceil(len(values) * .95) - 1], 4),
        "p99": round(values[math.ceil(len(values) * .99) - 1], 4),
    }


def benchmark(run):
    selected = read(REPO / "benchmarks/round0-selected.json")
    published_source = run.parent / "healthsamurai/upstream/site/src/data/round-0.json"
    if sha(published_source) != selected["published_source_sha256"]:
        raise ValueError("published results differ from the recorded Round 0 revision")
    targets = next(s["benchmark"] for s in read(published_source)["servers"] if s["id"] == "termbox")
    for arm in ("baseline", "combined"):
        method = read(run / arm / "method.json")
        if (method["vus"], method["per_case_seconds"]) != (50, 30) or set(method["cases"]) != selected["rows"].keys():
            raise ValueError(f"incomplete benchmark conditions for {arm}")
        if sha(Path(method["binary"])) != method["sha256"]:
            raise ValueError(f"{arm} measured binary has changed")
    requests = {r["src"]: r for r in lines(run / "all-pools.ndjson")}
    hits = markers(run / "pool-trace/server.log")
    if hits.keys() - requests.keys():
        raise ValueError("unattributed Round 0 operator markers")
    count = defaultdict(Counter)
    weight = defaultdict(Counter)
    for src, row in requests.items():
        count[row["case"]][hits[src]] += 1
        weight[row["case"]][hits[src]] += row["multiplicity"]
    arms = {}
    for arm in ("base", "candidate", "trace", "fix"):
        ledger = {r["src"]: (r["status"], r["digest"]) for r in lines(run / f"pool-{arm}/answers.ndjson")}
        if ledger.keys() != requests.keys():
            raise ValueError(f"incomplete {arm} pool replay")
        arms[arm] = ledger
    rows = {}
    for case, published in selected["rows"].items():
        row = dict(query=published["query"], distinct_by_marker=count[case], pool_weight_by_marker=weight[case],
                   termbox=targets[case]["50"])
        for arm in ("baseline", "combined"):
            path = run / arm / "results" / arm / "candidate" / "benchmark" / f"{case}_vus50.json"
            cell = read(path)
            row[arm] = {key: cell[key] for key in ("duration", "throughput", "iterations", "error_rate", "checks_fail", "checks_pass")}
            row[arm]["preflight"] = read(run / arm / "results" / arm / "candidate/preflight.json")["tests"][case]["status"]
        for path in sorted(run.glob(f"repeat-*/results/*/candidate/benchmark/{case}_vus50.json")):
            arm = path.relative_to(run).parts[0]
            cell = read(path)
            row.setdefault("repeat", {})[arm] = {k: cell[k] for k in ("duration", "throughput", "iterations", "error_rate", "checks_fail")}
        rows[case] = row
    return {
        "distinct_wire_requests": len(requests), "request_enumeration_sha256": sha(run / "all-pools.ndjson"),
        "method": {"upstream_revision": "78bdffa769e21ac5d654f5dad412d1becf9d7e57",
                   "published_source_sha256": selected["published_source_sha256"],
                   "published_termbox_version": selected["termbox_version"], "published_host": selected["published_host"],
                   "rust_cpu": "Ryzen 5 3600, 4 physical cores / 8 logical CPUs shared with k6",
                   "allocator": "jemalloc for Rust only", "combined_cgroup_limit_bytes": 20000000000,
                   "clients": 50, "seconds_per_family": 30,
                   "operator_markers": {"1": "ordered hierarchy union or exclusion", "2": "forward typed relationship",
                       "4": "list pair >256", "8": "list with multiple predicates", "16": "scoped single-word candidate set",
                       "32": "bounded native ranked window", "48": "scoped single word and bounded window"}},
        "max_sampled_cgroup_peak_bytes": {a: max(r["cgroup_peak"] for r in lines(run / a / "residency.jsonl")) for a in ("baseline","combined")},
        "complete_differences_against_baseline": {a: sum(v != arms["base"][k] for k, v in ledger.items()) for a, ledger in arms.items()},
        "rows": rows, "timed_operator_subsets": read(run / "affected/summary.json"),
    }


def publisher(run):
    cohorts = defaultdict(lambda: defaultdict(list))
    checks = {}
    bits = defaultdict(Counter)
    for split in SPLITS:
        trace = markers(run / f"ig-trace-{split}/server.log")
        known_rids = set()
        for release in RELEASES:
            descr = split + "-" + release
            ordered = {}
            for arm in (*ARMS, "trace", "fix"):
                folder = run / f"ig-{arm}-{split}" / release / "candidate"
                data = {r["src"]: r for r in lines(folder / "results.ndjson") if "wall_ms" in r}
                if arm == "base":
                    base = data
                elif data.keys() != base.keys():
                    raise ValueError(f"unpaired {arm} Publisher replay for {descr}")
                if arm == "trace":
                    for r in data.values():
                        known_rids.add(r["rid"])
                        bits[descr][trace[r["rid"]]] += 1
                elif arm in ARMS:
                    for key in ("all", split, descr):
                        cohorts[key][arm].extend(data.values())
                calls = {r["n"]: r for r in data.values()}
                host = read(folder / "meta.json")["target"].encode()
                arm_answers = {}
                with gzip.open(folder / "responses.ndjson.gz") as stream:
                    for line in stream:
                        response = json.loads(line.replace(host, b"http://LOCAL"))
                        call = calls[response["n"]]
                        body = canonical(response["body"], call["op"])
                        encoded = json.dumps(body, sort_keys=True, separators=(",", ":")).encode()
                        arm_answers[call["src"]] = (call["status"], hashlib.sha256(encoded).hexdigest())
                if arm_answers.keys() != data.keys():
                    raise ValueError(f"incomplete ordered capture for {arm} {descr}")
                ordered[arm] = arm_answers
            checks[descr] = {key: read(run / f"ig-{split}-{file}.json")[release]["counts"] for key, file in
                             [("current", "preservation"), ("traced", "trace-preservation"), ("fix_only", "fix-preservation"),
                              ("maintained_js", "against-js")]}
            checks[descr]["review_classifications"] = read(run / f"ig-{split}-against-js.json")[release]["review_counts"]
            checks[descr]["different_ordered_status_or_body_vs_base"] = {
                arm: sum(v != ordered["base"][k] for k, v in answers.items()) for arm, answers in ordered.items()
            }
        if trace.keys() - known_rids:
            raise ValueError("unattributed Publisher operator markers")
    result = {}
    for cohort, arm_calls in cohorts.items():
        result[cohort] = {}
        for arm, calls in arm_calls.items():
            by_op = defaultdict(list)
            for r in calls:
                by_op[r["op"]].append(r["wall_ms"])
            tail = sorted(calls, key=lambda r: -r["wall_ms"])[:math.ceil(len(calls) * .05)]
            result[cohort][arm] = {**quantiles(r["wall_ms"] for r in calls), "slowest_5_percent_by_operation": dict(Counter(r["op"] for r in tail)),
                                   "operations": {op: quantiles(ms) for op, ms in by_op.items()}}
            if arm in ("base", "base-reverse"):
                expands = {"ValueSet/$expand"}
                validates = {"ValueSet/$validate-code", "ValueSet/$batch-validate-code"}
                scenarios = {"expansion": expands, "validation_and_batch": validates, "both": expands | validates}
                result[cohort][arm]["modeled_p95_if_operation_wall_time_halved"] = {
                    name: quantiles(r["wall_ms"] * (0.5 if r["op"] in ops else 1) for r in calls)["p95"]
                    for name, ops in scenarios.items()
                }
    return {"paired_latency_ms": result, "complete_answers": checks, "operator_markers": bits}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="TX-055 integration run directory")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    run = args.run.resolve()
    semantics = read(run / "semantics.json")
    if semantics["candidate_sha256"] != sha(run / "server-combined") or semantics["source_error"]:
        raise ValueError("source-bound adjudication does not verify the measured candidate")
    result = {
        "binary_sha256": {arm: sha(path) for arm, path in [
            ("baseline", run.parent / "search-adjudication-integration/server-selected"), ("combined", run / "server-combined"),
            ("trace_only", run / "server-trace"), ("type_fix_only", run.parent / "tx055-graph/typefix/server-fix-only")]},
        "round0": benchmark(run), "publisher": publisher(run), "official_core": read(run / "official-summary.json"),
        "independent_round0_semantics": {"families": semantics["families"], "source_error": semantics["source_error"],
                                        "mixed_50_clients": read(run / "verified-combined/summary.json")},
    }
    args.out.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
