#!/usr/bin/env python3
"""Table of ex04_k6.py results. usage: ex04_table.py WORK/ex04"""
import glob, json, sys
rows = {}
for f in glob.glob(f"{sys.argv[1]}/k6-*.json"):
    pool, arm, _ = f.rsplit("/", 1)[1][3:-5].rsplit("-", 2)
    rows.setdefault((pool, arm), []).append(json.load(open(f)))
print("| pool | server | p95 ms, lowest-highest of 3 | median ms | requests timed per 15 s cell | answers checked / differing |")
print("|---|---|---|---|---|---|")
for (pool, arm), r in sorted(rows.items(), key=lambda kv: (kv[0][0] != "published", kv[0][1])):
    p = [x["all"]["p(95)"] for x in r]; m = [x["all"]["med"] for x in r]
    print(f"| {pool} | {arm} | {min(p):.1f}-{max(p):.1f} | {min(m):.1f}-{max(m):.1f} | "
          f"{min(x['requests'] for x in r)}-{max(x['requests'] for x in r)} | "
          f"{sum(x['digest_checked'] for x in r)} / {sum(x['digest_differed'] for x in r)} |")
