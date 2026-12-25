"""Measure prequalified FHIR request bodies with the same fixed schedule on two live servers.

Input NDJSON records contain case, wire (method, path, body, headers), grade,
multiplicity, rust_status, termbox_status and per-arm witness fields. The JS driver
checks all supplied witness fields even when the two engines return different pages.
"""
import argparse
import collections
import fcntl
import hashlib
import json
import os
from pathlib import Path
import random
import subprocess
from contextlib import nullcontext


def group_name(grade):
    if grade == "strong_positive":
        return "positive"
    if grade == "exact_positive_count_only":
        return "positive-count"
    if grade in {"equal_members_different_order", "equal_members_changed_display"}:
        return "same-members"
    if grade == "expected_negative":
        return "negative"
    if grade in {"equal_count_different_order", "equal_count_different_members"}:
        return "different-page"
    return None


def read_cells(paths):
    groups = collections.defaultdict(list)
    for path in paths:
        with path.open() as source:
            for line in source:
                r = json.loads(line)
                lane = group_name(r["grade"])
                if lane and r.get("A", True):
                    for arm in ("rust", "termbox"):
                        if not r.get("witness", {}).get(arm) or arm + "_status" not in r:
                            raise ValueError(f"Missing {arm} response witness for {r['case']} in {path}")
                    if not isinstance(r["multiplicity"], int) or r["multiplicity"] < 1:
                        raise ValueError(f"Invalid request multiplicity for {r['case']} in {path}")
                    groups[(r["case"], lane)].append(r)
    return groups


def schedule(rows, n, seed):
    rng = random.Random(seed)
    pool = [i for i, r in enumerate(rows) for _ in range(r["multiplicity"])]
    if not pool or len(rows) > n:
        raise ValueError("Measured window must include every qualified wire")
    result = []
    while len(result) < n:
        rng.shuffle(pool)
        result.extend(pool)
    return result[:n]


def run(args, case, lane, rows):
    d = args.out / case / lane
    d.mkdir(parents=True, exist_ok=True)
    path = d / "inputs.json"
    n = max(args.requests, sum(r["multiplicity"] for r in rows))
    seed = int.from_bytes(hashlib.sha256(f"{case}/{lane}".encode()).digest()[:4], "big")
    order = schedule(rows, max(args.warm, len(rows)), seed)[:args.warm]
    order += schedule(rows, n, seed + 1)
    path.write_text(json.dumps({"wires": rows, "schedule": order}, separators=(",", ":")))
    script = Path(__file__).with_name("qualified_wire.js")
    arms = [("rust", args.rust), ("termbox", args.termbox)]
    if args.arm:
        arms = [(arm, url) for arm, url in arms if arm == args.arm]
    for repeat in range(args.rounds):
        order_arms = arms if (repeat + seed) % 2 else arms[::-1]
        guard = args.lock.open("a") if args.lock else nullcontext()
        with guard as lock:
            if lock is not None:
                fcntl.flock(lock, fcntl.LOCK_EX)
            for arm, base in order_arms:
                out = d / f"{arm}-{repeat}.json"
                cmd = [str(args.k6), "run", "--quiet", "--no-usage-report", "--vus", str(args.clients),
                       "--iterations", str(len(order)), "--summary-export", str(out), str(script)]
                if args.client_cpus:
                    cmd = ["taskset", "-c", args.client_cpus, *cmd]
                env = dict(os.environ, INPUT=str(path), BASE=base, ARM=arm, FAMILY=case, WARM=str(args.warm))
                with out.with_suffix(".log").open("wb") as log:
                    subprocess.run(cmd, env=env, stdout=log, stderr=log, check=True, timeout=180)
                metrics = json.loads(out.read_bytes())["metrics"]
                if metrics["checked_answers"]["count"] != n:
                    raise RuntimeError(f"Incomplete timing cell: {out}")
                print(case, lane, len(rows), n, arm, repeat, round(metrics["qualified_http"]["p(95)"], 2),
                      "witness failures", metrics["witness_failures"]["count"], flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, nargs="+", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--k6", type=Path, required=True)
    parser.add_argument("--rust", help="Rust FHIR base URL")
    parser.add_argument("--termbox", help="TermBox FHIR base URL")
    parser.add_argument("--arm", choices=("rust", "termbox"),
                        help="Time one deployment in isolation using the same per-group schedules")
    parser.add_argument("--clients", type=int, default=50)
    parser.add_argument("--requests", type=int, default=512)
    parser.add_argument("--warm", type=int, default=100)
    parser.add_argument("--rounds", type=int, default=2)
    parser.add_argument("--lock", type=Path)
    parser.add_argument("--client-cpus")
    parser.add_argument("--cases", nargs="+")
    args = parser.parse_args()
    for arm in [args.arm] if args.arm else ["rust", "termbox"]:
        if not getattr(args, arm):
            parser.error(f"--{arm} is required to time this arm")
    if min(args.clients, args.requests, args.rounds) < 1 or args.warm < 0:
        parser.error("clients, requests and rounds must be positive; warm may be zero")
    args.out = args.out.resolve()
    cells = read_cells(args.input)
    if not cells:
        parser.error("No eligible request groups in input")
    if args.cases:
        missing = set(args.cases) - {case for case, lane in cells}
        if missing:
            parser.error(f"No eligible inputs for {', '.join(sorted(missing))}")
    for (case, lane), rows in sorted(cells.items()):
        if args.cases is None or case in args.cases:
            run(args, case, lane, rows)


if __name__ == "__main__":
    main()
