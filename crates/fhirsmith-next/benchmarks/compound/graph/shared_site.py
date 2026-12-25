#!/usr/bin/env python3
"""Physical traversal alternatives for findings and procedures sharing an anatomical site."""

import argparse
import collections
import json
from pathlib import Path
import random
import time
from graph_bench import connect, edges, prop, quant

FINDING_SITE = "363698007"
DIRECT_PROCEDURE_SITE = "405813007"


def cohorts(db, p, q):
    by_prop = {}
    for key in [p, q]:
        buckets = collections.defaultdict(set)
        for src, dst in db.execute(
            "SELECT source_id,target_id FROM concept_link WHERE property_id=? AND active=1",
            (key,),
        ):
            buckets[dst].add(src)
        by_prop[key] = buckets
    both = sorted(
        by_prop[p].keys() & by_prop[q].keys(),
        key=lambda m: (-min(len(by_prop[p][m]), len(by_prop[q][m])), m),
    )
    cs = {}
    for n in [1, 8, 64]:
        for mode in ["popular", "sparse"]:
            mids = (
                both[:8]
                if mode == "popular"
                else [
                    m
                    for m in reversed(both)
                    if min(len(by_prop[p][m]), len(by_prop[q][m])) >= 2
                ][:8]
            )
            rng = random.Random(260626 + n)
            ss = set()
            ts = set()
            for i in range(n):
                s = rng.choice(sorted(by_prop[p][mids[i % 6]]))
                t = rng.choice(sorted(by_prop[q][mids[i % 8]]))
                ss.add(s)
                ts.add(t)
            cs[f"{mode}-{n}"] = dict(sources=sorted(ss), targets=sorted(ts))
    return cs


def query(db, ss, ts, p, q):
    return {
        r[0]
        for r in db.execute(
            """SELECT DISTINCT a.source_id FROM concept_link a JOIN concept_link b ON a.target_id=b.target_id
          WHERE a.property_id=? AND b.property_id=? AND a.active AND b.active AND a.source_id IN (SELECT value FROM json_each(?))
          AND b.source_id IN (SELECT value FROM json_each(?))""",
            (p, q, json.dumps(sorted(ss)), json.dumps(sorted(ts))),
        )
    }


def execute(db, how, ss, ts, p, q):
    if how == "reverse":
        b = edges(db, ts, q, False)
        mids = {m for _, m in b}
        a = edges(db, mids, p, True)
        return {s for _, s in a if s in ss}, [len(ts), len(b), len(mids), len(a)]
    a = edges(db, ss, p, False)
    mids = {m for _, m in a}
    if how == "forward":
        b = edges(db, mids, q, True)
        matched = {m for m, t in b if t in ts}
        work = [len(ss), len(a), len(mids), len(b)]
    else:
        b = edges(db, ts, q, False)
        matched = {m for _, m in b} & mids
        work = [len(ss), len(a), len(ts), len(b)]
    return {s for s, m in a if m in matched}, work


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--database", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--repeats", type=int, default=24)
    args = parser.parse_args()
    db = connect(args.database)
    p, q = prop(db, FINDING_SITE), prop(db, DIRECT_PROCEDURE_SITE)
    cs = cohorts(db, p, q)
    strategies = ["forward", "reverse", "intersect"]
    rows = []
    for name, c in cs.items():
        ss, ts = set(c["sources"]), set(c["targets"])
        truth = query(db, ss, ts, p, q)
        clients = {s: connect(args.database) for s in strategies}
        out = {}
        samples = collections.defaultdict(list)
        for rep in range(1 + args.repeats):
            order = strategies.copy()
            random.Random(260626 + rep).shuffle(order)
            for how in order:
                start = time.perf_counter_ns()
                result, work = execute(clients[how], how, ss, ts, p, q)
                ms = (time.perf_counter_ns() - start) / 1e6
                assert result == truth, (name, how, result ^ truth)
                if rep == 0:
                    out[how] = dict(first_ms=round(ms, 4), work=work)
                else:
                    samples[how].append(ms)
        for how in strategies:
            clients[how].close()
            out[how].update(
                p50_ms=quant(samples[how], 0.5),
                p95_ms=quant(samples[how], 0.95),
                samples_ms=samples[how],
            )
        rows.append(
            dict(
                cohort=name,
                sources=len(ss),
                targets=len(ts),
                matches=len(truth),
                expected=sorted(truth),
                plans=out,
            )
        )
    (args.out / "shared-sites.json").write_text(
        json.dumps(
            dict(
                properties=[FINDING_SITE, DIRECT_PROCEDURE_SITE],
                cohorts=cs,
                results=rows,
            ),
            indent=1,
        )
    )


if __name__ == "__main__":
    main()
