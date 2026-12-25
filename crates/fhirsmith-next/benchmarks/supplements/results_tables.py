#!/usr/bin/env python3
"""Write the before/after tables of RESULTS.md from two run.py runs (same workload).

    benchmarks/supplements/results_tables.py BEFORE_RUN AFTER_RUN > tables.md

One table per base system: a row per effect, a column pair per supply mode and size
(warm ms, smallest-largest over three fresh-start repeats, before -> after), and the
no-supplement control. Bold where the ranges do not overlap.
"""
import sys
from collections import OrderedDict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from table import load, rng  # noqa: E402


def cell(x, y):
    a, b = x["warm"], y["warm"]
    s = f"{rng(a)} → {rng(b)}"
    if b[1] < a[0]:
        return f"**{s}**"
    if b[0] > a[1]:
        return f"{s} (slower)"
    return s


def main():
    before, after = load(sys.argv[1]), load(sys.argv[2])
    same = sum(before[n]["digests"] == after[n]["digests"] for n in before)
    print(f"Answers: {same} of {len(before)} requests have the same normalised body digest before and after "
          f"(every pass of every repeat).\n")
    for base, title in [("sct", "SNOMED CT International 20260701"), ("loinc", "LOINC 2.82"), ("atc", "ATC 2026 (package CodeSystem)")]:
        rows = OrderedDict()
        cols = OrderedDict()
        for n in sorted(before, key=lambda n: int(n.split("-")[0])):
            _, b, mode, size, effect = n.split("-", 4)
            if b != base:
                continue
            col = "control" if mode == "none" else f"{mode} {int(size):,}"
            cols[col] = 1
            rows.setdefault(effect, {})[col] = n
        print(f"### {title}\n")
        print("Warm ms, before → after (smallest-largest of three repeats). `inst` installed, `req` with the request, `uz` the Uzbek pack.\n")
        print("| effect | " + " | ".join(cols) + " |")
        print("|---|" + "---|" * len(cols))
        for effect, by in rows.items():
            print(f"| {effect} | " + " | ".join(
                cell(before[by[c]], after[by[c]]) if c in by else ""
                for c in cols) + " |")
        print()
    grow = [(n, before[n].get("grow"), after[n].get("grow")) for n in before]
    grow = sorted([g for g in grow if g[1] is not None and g[2] is not None], key=lambda g: -max(g[1], g[2]))[:12]
    print("### Largest memory growth during one request (MiB, peak minus resident before; largest over all passes)\n")
    print("| request | before | after |\n|---|---|---|")
    for n, a, b in grow:
        print(f"| {n[5:]} | {a} | {b} |")


if __name__ == "__main__":
    main()
