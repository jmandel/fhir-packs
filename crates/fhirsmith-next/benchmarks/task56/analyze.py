#!/usr/bin/env python3
"""Task 56 tables per RULES.md. usage: analyze.py SCRATCH FINAL.json > tables.md ; also writes SCRATCH/analysis.json"""
import json, os, sys, statistics, collections
S, FINAL = sys.argv[1:3]
ORDER = ["rust-off", "rust-on", "rust-ord", "js-builtin", "js-sqlite-v2", "termbox"]
final = json.load(open(FINAL))["lists"]
res = {}
for n in ORDER:
    reps = []
    for r in range(3):
        f = f"{S}/results/{n}.r{r}.json"
        if os.path.exists(f) and os.path.exists(f"{S}/results/{n}.r{r}.info.json"):
            reps.append({(l["pool"], l["case"]): l for l in json.load(open(f))["lists"]})
    if len(reps) == 3:
        res[n] = reps
servers = [n for n in ORDER if n in res]
EXP = {"EX01", "EX02", "EX03", "EX04", "EX05", "EX06", "EX07", "EX08"}
PASSNAME = {"A": "first use, 1 client", "B": "repeat, 1 client", "C": "first use, 8 clients"}


def fmt(x):
    return f"{x:.2f}" if x < 10 else (f"{x:.1f}" if x < 100 else f"{x:.0f}")


def rng(lo, hi):
    return fmt(lo) if fmt(lo) == fmt(hi) else f"{fmt(lo)}-{fmt(hi)}"


cells = {}   # (pool, case, pass, class) -> {server: cell}
for l in final:
    key = (l["pool"], l["case"])
    for p in "ABC":
        items = l["L2"] if p == "C" else l["L"]
        done = {n: [{r[0]: r for r in rep[key][p]} for rep in res[n]] for n in servers}
        slow = {n: min(len(d) for d in done[n]) < 10 for n in servers}
        live = [n for n in servers if not slow[n]]
        common = set(range(len(items)))
        for n in live:
            for d in done[n]:
                common &= set(d)
        for cls in ("full", "empty", "negative", "error"):
            idx = sorted(i for i in common if items[i]["class"] == cls)
            total_cls = sum(1 for it in items if it["class"] == cls)
            if not total_cls:
                continue
            row = {}
            for n in servers:
                if slow[n]:
                    row[n] = {"slow": True, "done": [len(d) for d in done[n]],
                              "wall": [rep[key]["wall"][p] for rep in res[n]]}
                    continue
                if not idx:
                    row[n] = {"n": 0}
                    continue
                meds = [statistics.median(d[i][1] for i in idx) for d in done[n]]
                allt = [d[i][1] for d in done[n] for i in idx]
                med = statistics.median(allt)
                kinds, bad, ex = collections.Counter(), set(), None
                for d in done[n]:
                    for i in idx:
                        if d[i][3]:
                            bad.add(i)
                            for k in d[i][3]:
                                kinds[k] += 1
                            if ex is None:
                                ex = {"wire": items[i]["wire"], "kinds": d[i][3], "got": d[i][4], "oracle": items[i]["oracle"]}
                row[n] = {"n": len(idx), "lo": min(meds), "hi": max(meds), "max": max(allt),
                          "over10x": sum(1 for t in allt if t > 10 * med), "samples": len(allt),
                          "diff": len(bad), "kinds": dict(kinds), "example": ex}
            cells[(l["pool"], l["case"], p, cls)] = {"row": row, "of": total_cls}


def verdict(row, a, b):
    """a = rust side, b = other; returns text"""
    ra, rb = row.get(a), row.get(b)
    if ra is None or rb is None:
        return "not run"
    if ra.get("slow") or rb.get("slow"):
        who = a if ra.get("slow") else b
        r = ra if ra.get("slow") else rb
        return f"{who} too slow ({min(r['done'])} requests in {max(r['wall']):.0f} s)"
    if ra["n"] < 10:
        return "too few requests"
    if ra["diff"] or rb["diff"]:
        parts = []
        for nm, r in ((a, ra), (b, rb)):
            if r["diff"]:
                parts.append(f"{nm} {r['diff']} of {r['n']}")
        return "answers differ (" + "; ".join(parts) + ")"
    if ra["lo"] <= rb["hi"] and rb["lo"] <= ra["hi"]:
        return "tie"
    ma, mb = (ra["lo"] + ra["hi"]) / 2, (rb["lo"] + rb["hi"]) / 2
    return f"Rust faster {mb / ma:.1f}x" if ma < mb else f"Rust slower {ma / mb:.1f}x"


def rust_side(row, case):
    """rust-off, or rust-ord under the stated rule"""
    ro, rd = row.get("rust-off"), row.get("rust-ord")
    if case in EXP and ro and rd and not ro.get("slow") and not rd.get("slow") and ro.get("diff") \
            and set(ro["kinds"]) <= {"codes (truncated page)", "order"} and not rd.get("diff"):
        return "rust-ord"
    return "rust-off"


def cell(r):
    if r is None:
        return "not run"
    if r.get("slow"):
        return f"too slow ({min(r['done'])} in {max(r['wall']):.0f} s)"
    if not r["n"]:
        return "-"
    return rng(r["lo"], r["hi"])


out = []
others = [n for n in servers if not n.startswith("rust")]
tally = collections.defaultdict(collections.Counter)
for pool in ("published", "generated"):
    for p in "ABC":
        out.append(f"\n### {pool} pools, {PASSNAME[p]} (median ms per request, lowest-highest of 3 repeats)\n")
        out.append("| case | n | " + " | ".join(servers) + " | " + " | ".join(f"Rust vs {n}" for n in others) + " |")
        out.append("|---|---|" + "---|" * (len(servers) + len(others)))
        for l in final:
            if l["pool"] != pool:
                continue
            c = cells.get((pool, l["case"], p, "full"))
            if not c:
                out.append(f"| {l['case']} | 0 | no request with a full answer |")
                continue
            row = c["row"]
            rs = rust_side(row, l["case"])
            n = next((r["n"] for r in row.values() if "n" in r), 0)
            vs = []
            for o in others:
                v = verdict(row, rs, o)
                if rs == "rust-ord":
                    v = f"{v} [with rust-ord; rust-off: {verdict(row, 'rust-off', o)}]"
                key = "answers differ" if v.startswith("answers differ") else ("too slow" if "too slow" in v else v.split(" [")[0].rsplit(" ", 1)[0] if v.startswith("Rust") else v.split(" [")[0])
                tally[(pool, p, o)][key] += 1
                vs.append(v)
            out.append(f"| {l['case']} | {n} of {c['of']} | " + " | ".join(cell(row.get(s)) for s in servers) + " | " + " | ".join(vs) + " |")

out.append("\n### Verdict counts (cases out of 20)\n")
out.append("| pools | pass | against | Rust faster | tie | Rust slower | answers differ | too slow | other |")
out.append("|---|---|---|---|---|---|---|---|---|")
for (pool, p, o), c in tally.items():
    known = ["Rust faster", "tie", "Rust slower", "answers differ", "too slow"]
    out.append(f"| {pool} | {PASSNAME[p]} | {o} | " + " | ".join(str(c.get(k, 0)) for k in known) + f" | {sum(v for k, v in c.items() if k not in known)} |")

out.append("\n### Answer check: requests whose answer differs from the oracle, class full, by pass (requests differing in any repeat / requests compared)\n")
out.append("| pools | case | " + " | ".join(servers) + " |")
out.append("|---|---|" + "---|" * len(servers))
examples = {}
for l in final:
    cs = []
    for s in servers:
        parts, kinds = [], collections.Counter()
        for p in "ABC":
            c = cells.get((l["pool"], l["case"], p, "full"))
            r = c["row"].get(s) if c else None
            if not r or r.get("slow") or not r.get("n"):
                parts.append("-")
                continue
            parts.append(f"{r['diff']}/{r['n']}")
            kinds.update(r["kinds"])
            if r["example"] and (l["pool"], l["case"], s) not in examples:
                examples[(l["pool"], l["case"], s)] = r["example"]
        cs.append(" ".join(parts) + (" (" + ", ".join(sorted(kinds)) + ")" if kinds else ""))
    out.append(f"| {l['pool']} | {l['case']} | " + " | ".join(cs) + " |")

out.append("\n### Other answer classes, timed separately (median ms lowest-highest; differing/compared)\n")
out.append("| pools | case | pass | class | n | " + " | ".join(servers) + " |")
out.append("|---|---|---|---|---|" + "---|" * len(servers))
for (pool, case, p, cls), c in cells.items():
    if cls == "full":
        continue
    row = c["row"]
    n = next((r["n"] for r in row.values() if "n" in r), 0)
    out.append(f"| {pool} | {case} | {p} | {cls} | {n} of {c['of']} | " + " | ".join(
        (cell(row[s]) + (f" ({row[s]['diff']}/{row[s]['n']} differ: {', '.join(sorted(row[s]['kinds']))})" if row[s].get("diff") else "")) for s in servers) + " |")

out.append("\n### Slow requests (class full): requests over 10x the server's median for the case / samples; slowest request in ms\n")
out.append("| pools | case | pass | " + " | ".join(servers) + " |")
out.append("|---|---|---|" + "---|" * len(servers))
for (pool, case, p, cls), c in cells.items():
    if cls != "full":
        continue
    row = c["row"]
    if not any(r.get("over10x") or (r.get("max", 0) > 1000) for r in row.values()):
        continue
    out.append(f"| {pool} | {case} | {p} | " + " | ".join(
        ("-" if row[s].get("slow") or not row[s].get("n") else f"{row[s]['over10x']}/{row[s]['samples']}; {fmt(row[s]['max'])}") for s in servers) + " |")

out.append("\n### Startup and memory (lowest-highest of 3 starts)\n")
out.append("| server | startup s | memory after startup MiB | peak memory MiB | run seconds |")
out.append("|---|---|---|---|---|")
for s in servers:
    infos = [json.load(open(f"{S}/results/{s}.r{r}.info.json")) for r in range(3)]
    if s == "termbox":
        m0 = [i["mem_start"]["termbox.memory.current"] + i["mem_start"]["postgres.memory.current"] for i in infos]
        m1 = [(i["mem_end"]["termbox.memory.peak"] or 0) + (i["mem_end"]["postgres.memory.peak"] or 0) for i in infos]
    else:
        m0 = [i["mem_start"]["VmRSS"] for i in infos]
        m1 = [i["mem_end"]["VmHWM"] for i in infos]
    st = [i["startup_s"] for i in infos]
    dr = [i["drive_s"] for i in infos]
    out.append(f"| {s} | {rng(min(st), max(st))} | {min(m0)}-{max(m0)} | {min(m1)}-{max(m1)} | {rng(min(dr), max(dr))} |")
print("\n".join(out))
json.dump({"examples": [{"pool": k[0], "case": k[1], "server": k[2], **v} for k, v in examples.items()]},
          open(f"{S}/analysis.json", "w"), indent=1)
