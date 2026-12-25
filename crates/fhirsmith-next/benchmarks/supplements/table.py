#!/usr/bin/env python3
"""Tabulate run.py records, and compare two runs answer by answer.

    benchmarks/supplements/table.py RUN [RUN_AFTER] [--only REGEX] [--changed-only]

Per request: status; first use (ms, smallest-largest over the repeats); warm (median of the
warm passes of each repeat, smallest-largest over the repeats); peak resident memory during
the request (MiB, largest over all passes) and, where recorded, the most it grew during one
request (peak minus resident memory just before it). With two runs, also whether every answer of the
second has the digest of the first, and the warm ranges side by side.
"""
import argparse
import json
import re
import statistics
from collections import defaultdict
from pathlib import Path


def load(run):
    by = defaultdict(lambda: {"first": [], "warm": defaultdict(list), "hwm": 0, "digests": set(), "status": set()})
    for line in open(Path(run) / "records.jsonl"):
        r = json.loads(line)
        e = by[r["name"]]
        (e["first"].append(r["ms"]) if r["pass"] == 0 else e["warm"][r["rep"]].append(r["ms"]))
        e["hwm"] = max(e["hwm"], r["hwm_mib"] or 0)
        if r.get("rss_before_mib") is not None:
            e["grow"] = max(e.get("grow", 0), (r["hwm_mib"] or 0) - r["rss_before_mib"])
        e["digests"].add(r["digest"])
        e["status"].add(r["status"])
    out = {}
    for name, e in by.items():
        warm = [statistics.median(v) for v in e["warm"].values()]
        out[name] = {"first": (min(e["first"]), max(e["first"])),
                     "warm": (min(warm), max(warm)) if warm else None,
                     "hwm": e["hwm"], "grow": e.get("grow"), "digests": e["digests"], "status": e["status"]}
    return out


def rng(t):
    if t is None:
        return "-"
    a, b = t
    f = (lambda x: f"{x:.1f}") if b < 100 else (lambda x: f"{x:.0f}")
    return f(a) if f(a) == f(b) else f"{f(a)}-{f(b)}"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("runs", nargs="+")
    ap.add_argument("--only")
    ap.add_argument("--changed-only", action="store_true", help="rows whose warm ranges do not overlap")
    a = ap.parse_args()
    runs = [load(r) for r in a.runs]
    names = sorted(runs[0], key=lambda n: int(n.split("-")[0]))
    if a.only:
        names = [n for n in names if re.search(a.only, n)]
    unstable = [n for n in names if any(len(r[n]["digests"]) > 1 for r in runs if n in r)]
    if len(runs) == 1:
        print("| request | status | first ms | warm ms | peak MiB | growth MiB |\n|---|---|---|---|---|---|")
        for n in names:
            e = runs[0][n]
            print(f"| {n[5:]} | {','.join(map(str, e['status']))} | {rng(e['first'])} | {rng(e['warm'])} | {e['hwm']} | {e['grow']} |")
    else:
        b, c = runs
        names = [n for n in names if n in c]
        same = [n for n in names if b[n]["digests"] == c[n]["digests"]]
        diff = [n for n in names if n not in same]
        print(f"answers: {len(same)} of {len(names)} requests in both runs have the same digest; differing: {diff[:20]}")
        print("| request | first ms before | after | warm ms before | after | growth MiB before | after |\n|---|---|---|---|---|---|---|")
        for n in names:
            x, y = b[n], c.get(n)
            if y is None:
                continue
            if a.changed_only and not (x["warm"][1] < y["warm"][0] or y["warm"][1] < x["warm"][0]):
                continue
            print(f"| {n[5:]} | {rng(x['first'])} | {rng(y['first'])} | {rng(x['warm'])} | {rng(y['warm'])} | {x['grow']} | {y['grow']} |")
    if unstable:
        print(f"\nanswers that differ between passes of one run: {unstable}")


if __name__ == "__main__":
    main()
