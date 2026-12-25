#!/usr/bin/env python3
"""Tables from a matrix.py results dir. usage: table.py OUT [reference-server]
Median ms per request over the requests every server completed in all repeats (class `full`; LK05, which has
no full answers, uses class `error`), lowest-highest of the repeats; answer differences against the task 56
oracle are counted per server. Verdict of each other server against the reference: overlapping ranges tie."""
import json, os, sys, statistics, glob, collections
OUT = sys.argv[1]
lists = json.load(open(f"{OUT}/lists.json"))["lists"]
names = []
for f in sorted(glob.glob(f"{OUT}/*.r0.json")):
    names.append(os.path.basename(f)[:-8])
ref = sys.argv[2] if len(sys.argv) > 2 else names[0]
names.sort(key=lambda n: (n.startswith("js"), n != ref, n))
res = {}
for n in names:
    reps = [{(l["pool"], l["case"]): l for l in json.load(open(f))["lists"]} for f in sorted(glob.glob(f"{OUT}/{n}.r?.json"))]
    res[n] = reps


def fmt(x):
    return f"{x:.2f}" if x < 10 else (f"{x:.1f}" if x < 100 else f"{x:.0f}")


PASS = {"A": "first use, 1 client", "B": "repeat, 1 client", "C": "first use, 8 clients"}
for p in "ABC":
    print(f"\n### {PASS[p]} (median ms per request, lowest-highest of {min(len(v) for v in res.values())} repeats)\n")
    print("| case | pool | n | " + " | ".join(names) + " | " + " | ".join(f"{ref} vs {n}" for n in names if n != ref) + " |")
    print("|---|---|---|" + "---|" * (2 * len(names) - 1))
    for l in lists:
        key = (l["pool"], l["case"])
        items = l["L2"] if p == "C" else l["L"]
        cls = "full" if any(it["class"] == "full" for it in items) else "error"
        done = {n: [{r[0]: r for r in rep[key][p]} for rep in res[n]] for n in names}
        common = set(i for i, it in enumerate(items) if it["class"] == cls)
        for n in names:
            for d in done[n]:
                common &= set(d)
        idx = sorted(common)
        row, cells = {}, []
        for n in names:
            if len(idx) < 10:
                row[n] = None
                cells.append("too few")
                continue
            meds = [statistics.median(d[i][1] for i in idx) for d in done[n]]
            bad = set(i for d in done[n] for i in idx if d[i][3])
            row[n] = (min(meds), max(meds), len(bad))
            cells.append(f"{fmt(min(meds))}-{fmt(max(meds))}" + (f" (differs {len(bad)})" if bad else ""))
        verdicts = []
        for n in names:
            if n == ref:
                continue
            a, b = row[ref], row[n]
            if a is None or b is None:
                verdicts.append("-")
            elif a[0] <= b[1] and b[0] <= a[1]:
                verdicts.append("tie")
            else:
                ma, mb = (a[0] + a[1]) / 2, (b[0] + b[1]) / 2
                verdicts.append(f"faster {mb / ma:.2f}x" if ma < mb else f"slower {ma / mb:.2f}x")
            if a and b and (a[2] or b[2]) and a[2] != b[2]:
                verdicts[-1] += " (answer counts differ)"
        print(f"| {l['case']} | {l['pool']} | {len(idx)} | " + " | ".join(cells) + " | " + " | ".join(verdicts) + " |")
print("\n### starts\n\n| server | startup s | resident MiB at start (anonymous / file) | peak MiB |\n|---|---|---|---|")
for n in names:
    infos = [json.load(open(f)) for f in sorted(glob.glob(f"{OUT}/{n}.r?.info.json"))]
    r = lambda k, f: "-".join(str(x) for x in sorted({min(f(i) for i in infos), max(f(i) for i in infos)}))
    print(f"| {n} | {r('s', lambda i: i['startup_s'])} | {r('m', lambda i: i['mem_start']['VmRSS'])} ({r('a', lambda i: i['mem_start'].get('RssAnon', 0))} / {r('f', lambda i: i['mem_start'].get('RssFile', 0))}) | {r('p', lambda i: i['mem_end']['VmHWM'])} |")
    print(f"<!-- load before: {[i['loadavg_before'] for i in infos]} -->")
