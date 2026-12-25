#!/usr/bin/env python3
"""Builds the measured table from the raw records run_matrix.py wrote.

  table.py --work RUN_DIRECTORY --out benchmarks/measured-round0

writes OUT.json (every number the tables use) and OUT.md.  Nothing in the
tables is typed by hand.  A range is the smallest and largest value over the
repeats; two ranges that overlap are a tie.
"""
import argparse
import json
from collections import defaultdict
from pathlib import Path

HOME = Path.home()
PUBLISHED = HOME / "hobby/.agent-scratch/fhirsmith-next/runs/healthsamurai/upstream/site/src/data/round-0.json"
CASES = ["LK01", "LK02", "LK03", "LK04", "LK05", "VC01", "VC02", "VC03", "SS01", "CM01", "CM02", "FS01",
         "EX01", "EX02", "EX03", "EX04", "EX05", "EX06", "EX07", "EX08"]
SERVERS = ["rust-off", "rust-on", "js-builtin", "js-sqlite-v2", "termbox"]
TITLE = {"rust-off": "Rust, reuse off", "rust-on": "Rust, reuse on", "js-builtin": "JS FHIRsmith built-in",
         "js-sqlite-v2": "JS FHIRsmith sqlite-v2", "termbox": "TermBox (this machine)"}


def lines(path):
    return [json.loads(l) for l in Path(path).read_text().splitlines()] if Path(path).exists() else []


def ms(value):
    if value is None:
        return "–"
    return f"{value:.0f}" if value >= 100 else f"{value:.1f}" if value >= 10 else f"{value:.2f}"


def span(values, fmt=ms):
    values = [v for v in values if v is not None]
    if not values:
        return "not run"
    return fmt(min(values)) if len(values) == 1 else f"{fmt(min(values))}–{fmt(max(values))}"


def verdict(ours, theirs):
    """Compares two lists of times.  Overlapping ranges are a tie."""
    ours, theirs = [v for v in ours if v is not None], [v for v in theirs if v is not None]
    if not ours or not theirs:
        return "no comparison"
    if max(ours) < min(theirs):
        return f"Rust faster ({min(theirs) / max(ours):.1f}x at closest)"
    if min(ours) > max(theirs):
        return f"Rust slower ({min(ours) / max(theirs):.1f}x at closest)"
    return "tie"


def agreement(work, pools, case, other):
    """Answers of another server against the Rust answers for the same requests."""
    def load(server):
        rows = {}
        path = Path(work) / "capture" / server / pools / f"{case}.jsonl"
        if not path.exists():
            return rows
        for line in path.read_text().splitlines():
            try:
                row = json.loads(line)
            except ValueError:
                continue
            rows.setdefault(row["key"], row)
        return rows
    ours, theirs = load("rust"), load(other)
    both = [k for k in ours if k in theirs]
    if not both:
        return None
    out = {"compared": len(both), "same_class": 0, "same_content": 0, "same_order": 0, "other_error": 0,
           "same_count": 0, "both_give_total": 0, "same_total": 0}
    for key in both:
        a, b = ours[key], theirs[key]
        out["same_class"] += a["class"] == b["class"]
        out["other_error"] += b["class"] == "error"
        ma, mb = a.get("meaning") or {}, b.get("meaning") or {}
        if a["class"] != b["class"] or a["class"] == "error":
            continue
        if "set" in ma or "set" in mb:
            out["same_count"] += ma.get("n") == mb.get("n")
            if ma.get("total") is not None and mb.get("total") is not None:
                out["both_give_total"] += 1
                out["same_total"] += ma["total"] == mb["total"]
            out["same_content"] += ma.get("set") == mb.get("set")
            out["same_order"] += ma.get("ordered", ma.get("set")) == mb.get("ordered", mb.get("set"))
        else:
            keep = lambda m: {k: m.get(k) for k in ("result", "outcome", "targets")}
            same = keep(ma) == keep(mb)
            out["same_content"] += same
            out["same_order"] += same
    return out


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--work", required=True)
    p.add_argument("--out", required=True)
    args = p.parse_args()
    work = Path(args.work)
    run = json.loads((work / "run.json").read_text())
    cells = lines(work / "results.jsonl")
    servers = lines(work / "servers.jsonl")
    captures = lines(work / "captures.jsonl")
    published = {s["id"]: s for s in json.loads(PUBLISHED.read_text())["servers"]}
    pool_sets = list(run["pool_sets"])

    by = defaultdict(list)
    for cell in cells:
        by[(cell["server"], cell["pools"], cell["case"])].append(cell)

    def stat(server, pools, case):
        rows = sorted(by.get((server, pools, case), []), key=lambda r: r["repeat"])
        good = [r for r in rows if r["result"]]
        out = {"repeats": len(rows), "repeats_without_result": len(rows) - len(good),
               "p95_ms": [r["result"]["all"]["p(95)"] for r in good],
               "median_ms": [r["result"]["all"]["med"] for r in good],
               "requests_per_second": [round(r["result"]["requests"] / r["seconds"], 1) for r in good],
               "load_average_before": [r["load_average_before"] for r in rows],
               "classes": {}, "digest_checked": sum(r["result"]["digest_checked"] for r in good),
               "digest_differed": sum(r["result"]["digest_differed"] for r in good)}
        total = sum(r["result"]["requests"] for r in good)
        for name in ("full", "empty", "negative", "error"):
            count = sum(r["result"]["classes"][name]["count"] for r in good)
            times = [r["result"]["classes"][name]["time"]["p(95)"] for r in good if r["result"]["classes"][name]["time"]]
            out["classes"][name] = {"count": count, "share": round(count / total, 4) if total else None, "p95_ms": times}
        reuse = defaultdict(lambda: {"hits": 0, "misses": 0, "bypassed": 0})
        for r in good:
            for layer, d in (r.get("reuse") or {}).items():
                for k in ("hits", "misses", "bypassed"):
                    reuse[layer][k] += d[k]
        out["reuse"] = {layer: {**d, "hit_rate": round(d["hits"] / (d["hits"] + d["misses"]), 4) if d["hits"] + d["misses"] else None}
                        for layer, d in reuse.items() if d["hits"] + d["misses"] + d["bypassed"]}
        return out

    data = {"run": {k: run[k] for k in ("label", "cpu_model", "logical_cpus", "started", "tool_commit")},
            "arguments": run["arguments"], "pool_entries": {n: r["pool_entries"] for n, r in run["pool_sets"].items()},
            "cells": {}, "published_50_clients_p95_ms": {}, "servers": {}, "agreement": {}, "captures": captures}
    for case in CASES:
        data["cells"][case] = {f"{s}/{n}": stat(s, n, case) for s in SERVERS for n in pool_sets}
        data["published_50_clients_p95_ms"][case] = {
            sid: (published[sid]["benchmark"].get(case, {}).get("50") or {}).get("p95") for sid in ("termbox", "fhirsmith")}
        data["agreement"][case] = {f"{s}/{n}": agreement(work, n, case, s)
                                   for s in ("js-builtin", "js-sqlite-v2", "termbox") for n in pool_sets}
    for name in SERVERS:
        rows = [r for r in servers if r["server"] == name]
        ok = [r for r in rows if "failed" not in r]
        timed = [r for r in ok if r["purpose"].startswith("timed")]
        data["servers"][name] = {
            "sessions": len(rows), "failed": [r["failed"] for r in rows if "failed" in r],
            "startup_seconds": [r["startup_seconds"] for r in ok],
            "ready_for_lookup_seconds": [r["ready_for_lookup_seconds"] for r in ok if "ready_for_lookup_seconds" in r],
            "resident_at_load_mib": [r["memory_at_load"]["resident_mib"] for r in ok],
            "peak_resident_mib": [r["memory_at_end"]["peak_resident_mib"] for r in timed]}
    Path(args.out + ".json").write_text(json.dumps(data, indent=1))

    a = run["arguments"]
    cell = lambda case, server, pools, what="p95_ms": data["cells"][case][f"{server}/{pools}"][what]
    out = []
    w = out.append
    w("# Round 0 cases measured on one machine")
    w("")
    w(f"Status: **{run['label']}**.")
    w("")
    w(f"Generated by `tools/measure/table.py` from the raw records of one `tools/measure/run_matrix.py` run "
      f"(started {run['started']}, tools at commit {run['tool_commit'][:7]}). Numbers are not edited by hand; "
      f"`{Path(args.out).name}.json` holds every value. The rules are in `docs/measurement-rules.md`.")
    w("")
    w(f"- Machine: {run['cpu_model']}, {run['logical_cpus']} logical CPUs. Server on CPUs {a['server_cpus']}, k6 on CPUs {a['k6_cpus']}.")
    w(f"- Each cell: {a['warm']} s unrecorded at 10 clients, then {a['seconds']} s recorded at {a['clients']} clients. "
      f"{a['repeats']} repeats, each after a server restart, servers taken in turn.")
    w("- A time is the number of milliseconds within which 95 of every 100 requests finished, shown as smallest–largest over the repeats. Ranges that overlap are a tie.")
    loads = [l for c in cells for l in [c["load_average_before"]]]
    if loads:
        w(f"- One-minute load average just before the cells, from other work on the machine plus this run: {min(loads):.1f} to {max(loads):.1f}.")
    w("")
    for pools in pool_sets:
        w(f"## {'Published pools (requests repeat)' if pools == 'published' else 'Non-repeating pools' if pools == 'nonrepeating' else pools}")
        w("")
        head = ["Case", "Pool entries", "Rust, reuse off", "Rust, reuse on", "Reuse hit rate (on)", "JS built-in", "JS sqlite-v2",
                "TermBox here", "Rust off vs TermBox here", "Rust off vs JS sqlite-v2"]
        if pools == "published":
            head += ["TermBox published (context)", "FHIRsmith published (context)"]
        w("| " + " | ".join(head) + " |")
        w("|" + "---|" * len(head))
        for case in CASES:
            reuse = cell(case, "rust-on", pools, "reuse")
            hit = ", ".join(f"{layer} {d['hit_rate'] * 100:.0f}%" for layer, d in reuse.items() if d["hit_rate"] is not None) or "no layer consulted"
            row = [case, str(data["pool_entries"][pools][case]), span(cell(case, "rust-off", pools)), span(cell(case, "rust-on", pools)), hit,
                   span(cell(case, "js-builtin", pools)), span(cell(case, "js-sqlite-v2", pools)), span(cell(case, "termbox", pools)),
                   verdict(cell(case, "rust-off", pools), cell(case, "termbox", pools)),
                   verdict(cell(case, "rust-off", pools), cell(case, "js-sqlite-v2", pools))]
            if pools == "published":
                row += [ms(data["published_50_clients_p95_ms"][case]["termbox"]), ms(data["published_50_clients_p95_ms"][case]["fhirsmith"])]
            w("| " + " | ".join(row) + " |")
        w("")
        counts = defaultdict(int)
        for case in CASES:
            for other in ("termbox", "js-sqlite-v2", "js-builtin"):
                counts[(other, verdict(cell(case, "rust-off", pools), cell(case, other, pools)).split(" (")[0])] += 1
        for other in ("termbox", "js-sqlite-v2", "js-builtin"):
            w(f"Rust with reuse off against {TITLE[other]}, {len(CASES)} cases: " + ", ".join(
                f"{counts[(other, v)]} {v}" for v in ("Rust faster", "tie", "Rust slower", "no comparison") if counts[(other, v)]) + ".")
        w("")
        w("Requests completed per second (smallest–largest over repeats):")
        w("")
        w("| Case | " + " | ".join(TITLE[s] for s in SERVERS) + " |")
        w("|" + "---|" * (len(SERVERS) + 1))
        for case in CASES:
            w(f"| {case} | " + " | ".join(span(cell(case, s, pools, "requests_per_second"), lambda v: f"{v:.0f}") for s in SERVERS) + " |")
        w("")

    w("## Responses that were not full answers")
    w("")
    w("Every response in a timed cell is classed: full, empty (a well-formed answer with no members or matches), negative "
      "(a 200 answer whose result is false; for LK05 also a not-found answer), or error (any status other than 200, no response, or a body "
      "that is not the expected resource; a 404 for a code the server does not carry counts here except in LK05). "
      "Only cells where something other than full answers was seen are listed. LK05 asks for codes that do not exist, so all of its answers are negative by design.")
    w("")
    w("| Pools | Case | Server | Full | Empty | Negative | Error | Time of full | Time of empty | Time of negative | Time of error |")
    w("|" + "---|" * 11)
    for pools in pool_sets:
        for case in CASES:
            for server in SERVERS:
                c = cell(case, server, pools, "classes")
                if not sum(v["count"] for v in c.values()) or (case != "LK05" and c["full"]["share"] == 1) or \
                        (case == "LK05" and c["negative"]["share"] == 1):
                    continue
                share = lambda n: f"{c[n]['share'] * 100:.1f}%" if c[n]["count"] else "0"
                w(f"| {pools} | {case} | {TITLE[server]} | " + " | ".join(share(n) for n in ("full", "empty", "negative", "error")) + " | "
                  + " | ".join(span(c[n]["p95_ms"]) if c[n]["count"] else "–" for n in ("full", "empty", "negative", "error")) + " |")
    w("")
    w("## Answers checked during the timed cells")
    w("")
    w("Before timing, each server answered a sample of each pool one request at a time and a digest of every answer was kept "
      "(ids and timestamps blanked). During timing, every response whose request is in that sample is digested and compared. "
      "The Rust sample was taken with reuse off, so the reuse-on rows compare stored answers with freshly computed ones.")
    w("")
    w("| Server | Pools | Responses compared | Different | Cases with a difference |")
    w("|---|---|---|---|---|")
    for server in SERVERS:
        for pools in pool_sets:
            checked = sum(cell(c, server, pools, "digest_checked") for c in CASES)
            bad = {c: cell(c, server, pools, "digest_differed") for c in CASES if cell(c, server, pools, "digest_differed")}
            w(f"| {TITLE[server]} | {pools} | {checked} | {sum(bad.values())} | "
              + (", ".join(f"{c} {n} of {cell(c, server, pools, 'digest_checked')}" for c, n in bad.items()) or "none") + " |")
    w("")
    w("## Whether the servers gave the same answers")
    w("")
    w("For requests sampled on both servers: how many got the same class of answer as Rust, and of those how many had the same "
      "content (the same set of codes or resources on the returned page for expansions and searches; the same result and mapped targets for the others) and the same order. "
      "Expansions and searches return one page, so two servers that agree on the full membership but order it differently return different pages; "
      "for those cases the table also gives how many pages had the same number of entries and, where both servers state a total, how many totals were equal. "
      "A server that answers a different question quickly is not faster, so read the timing tables with this one.")
    w("")
    w("| Pools | Case | Server | Compared | Same class | Same content | Same order | Same page length | Same total / both state one | Errors on the other server |")
    w("|" + "---|" * 10)
    for pools in pool_sets:
        for case in CASES:
            for other in ("js-builtin", "js-sqlite-v2", "termbox"):
                g = data["agreement"][case][f"{other}/{pools}"]
                if g:
                    w(f"| {pools} | {case} | {TITLE[other]} | {g['compared']} | {g['same_class']} | {g['same_content']} | {g['same_order']} | "
                      + (f"{g['same_count']} | {g['same_total']} / {g['both_give_total']}" if case[:2] in ("EX", "FS") else "– | –") + f" | {g['other_error']} |")
    w("")
    w("## Startup and memory")
    w("")
    w("Startup is the time from launching the server until it answered `metadata`. Memory at load is resident memory right after "
      "that; peak is the largest resident memory by the end of a timed session of all cases on both pool sets. For TermBox the figures "
      "are the sum of its two containers from `docker stats`, sampled after each cell.")
    w("")
    w("| Server | Sessions | Startup, s | Memory at load, MiB | Peak memory, MiB | Failed starts |")
    w("|---|---|---|---|---|---|")
    num = lambda v: f"{v:.0f}"
    for name in SERVERS:
        s = data["servers"][name]
        w(f"| {TITLE[name]} | {s['sessions']} | {span(s['startup_seconds'], lambda v: f'{v:.1f}')} | {span(s['resident_at_load_mib'], num)} | "
          f"{span(s['peak_resident_mib'], num)} | {len(s['failed'])} |")
    w("")
    missing = [(s, n, c, len(by.get((s, n, c), []))) for s in SERVERS for n in pool_sets for c in CASES if len(by.get((s, n, c), [])) < a["repeats"]]
    w("## Cells not completed")
    w("")
    if not missing:
        w("None.")
    else:
        group = defaultdict(list)
        for s, n, c, have in missing:
            group[(s, n, have)].append(c)
        for (s, n, have), cs in group.items():
            w(f"- {TITLE[s]}, {n}: {have} of {a['repeats']} repeats for {', '.join(cs)}.")
    noresult = [(s, n, c) for s in SERVERS for n in pool_sets for c in CASES if cell(c, s, n, "repeats_without_result")]
    if noresult:
        w("")
        w("Cells where k6 produced no summary (timeout): " + ", ".join(f"{s}/{n}/{c}" for s, n, c in noresult) + ".")
    w("")
    Path(args.out + ".md").write_text("\n".join(out))
    print(f"wrote {args.out}.md and {args.out}.json: {len(cells)} cells")


if __name__ == "__main__":
    main()
