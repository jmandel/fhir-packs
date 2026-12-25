#!/usr/bin/env python3
"""Run deterministic SNOMED two-hop semijoin alternatives. All clock samples include SQL+client set construction."""

import argparse
import collections
import hashlib
import json
import math
from pathlib import Path
import random
import sqlite3
import time
from urllib.parse import quote

P = "363702006"  # Has focus
Q = "363714003"  # Interprets


def connect(path):
    return sqlite3.connect(
        "file:" + quote(str(path.absolute())) + "?mode=ro&immutable=1", uri=True
    )


def prop(db, code):
    return db.execute(
        "SELECT property_id FROM property_def WHERE code=?", (code,)
    ).fetchone()[0]


def selection(db, p, q):
    paths = list(
        db.execute(
            """
        SELECT a.source_id,a.target_id,b.target_id FROM concept_link a
        JOIN concept_link b ON b.source_id=a.target_id AND b.property_id=? AND b.active=1
        WHERE a.property_id=? AND a.active=1""",
            (q, p),
        )
    )
    starts = sorted({s for s, m, t in paths})
    random.Random(260626).shuffle(starts)
    freq = collections.Counter(t for s, m, t in paths)
    ends = sorted(freq)
    random.Random(260626).shuffle(ends)
    cases = {}
    for n in sorted({min(len(starts), n) for n in [1, 16, 256, 8192]}):
        ss = set(starts[:n])
        reachable = {t for s, m, t in paths if s in ss}
        rare = min(reachable, key=lambda t: (freq[t], t))
        broad = set(ends[:128]) | {min(reachable, key=lambda t: (-freq[t], t))}
        for label, ts in [("rare", {rare}), ("broad", broad)]:
            cases[f"{n}-{label}"] = dict(sources=sorted(ss), targets=sorted(ts))
    return cases, dict(
        paths=len(paths),
        sources=len(starts),
        mids=len({m for s, m, t in paths}),
        targets=len(ends),
    )


def edges(db, keys, pid, inverse):
    if inverse:
        sql = """SELECT l.target_id,l.source_id FROM json_each(?) j CROSS JOIN link_order l INDEXED BY link_order_target
                 ON l.target_id=j.value WHERE l.property_id=? AND l.active=1"""
    else:
        sql = """SELECT l.source_id,l.target_id FROM json_each(?) j CROSS JOIN concept_link l
                 ON l.source_id=j.value WHERE l.property_id=? AND l.active=1"""
    return list(db.execute(sql, (json.dumps(sorted(keys)), pid)))


def run(db, strategy, ss, ts, p, q):
    if strategy == "reverse":
        b = edges(db, ts, q, True)
        mids = {m for _, m in b}
        a = edges(db, mids, p, True)
        result = {s for _, s in a if s in ss}
        work = [len(ts), len(b), len(mids), len(a)]
    else:
        a = edges(db, ss, p, False)
        mids = {m for _, m in a}
        if strategy == "forward":
            b = edges(db, mids, q, False)
            matched = {m for m, t in b if t in ts}
            work = [len(ss), len(a), len(mids), len(b)]
        else:
            b = edges(db, ts, q, True)
            matched = {m for _, m in b} & mids
            work = [len(ss), len(a), len(ts), len(b)]
        result = {s for s, m in a if m in matched}
    return result, work


def oracle(db, ss, ts, p, q):
    return {
        r[0]
        for r in db.execute(
            """
        SELECT DISTINCT a.source_id FROM concept_link a JOIN concept_link b ON b.source_id=a.target_id
        WHERE a.property_id=? AND b.property_id=? AND a.active=1 AND b.active=1
        AND a.source_id IN (SELECT value FROM json_each(?))
        AND b.target_id IN (SELECT value FROM json_each(?))""",
            (p, q, json.dumps(sorted(ss)), json.dumps(sorted(ts))),
        )
    }


def quant(values, fraction):
    return round(sorted(values)[max(0, math.ceil(len(values) * fraction) - 1)], 4)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--database", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--repeats", type=int, default=24)
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    db = connect(args.database)
    p, q = prop(db, P), prop(db, Q)
    cases, counts = selection(db, p, q)
    (args.out / "cohorts.json").write_text(
        json.dumps(dict(properties=[P, Q], universe=counts, cases=cases), indent=1)
    )
    methods = ["forward", "reverse", "intersect"]
    output = []
    for name, case in cases.items():
        ss, ts = set(case["sources"]), set(case["targets"])
        truth = oracle(db, ss, ts, p, q)
        result = {}
        clients = {s: connect(args.database) for s in methods}
        times = collections.defaultdict(list)
        for rep in range(1 + args.repeats):
            order = methods.copy()
            random.Random(260626 + rep).shuffle(order)
            for strategy in order:
                start = time.perf_counter_ns()
                actual, work = run(clients[strategy], strategy, ss, ts, p, q)
                ms = (time.perf_counter_ns() - start) / 1e6
                assert actual == truth, (name, strategy, actual ^ truth)
                if rep == 0:
                    result[strategy] = dict(first_ms=round(ms, 4), work=work)
                else:
                    times[strategy].append(ms)
        for strategy in methods:
            clients[strategy].close()
            values = times[strategy]
            result[strategy].update(
                p50_ms=quant(values, 0.5), p95_ms=quant(values, 0.95), samples_ms=values
            )
        output.append(
            dict(
                cohort=name,
                sources=len(ss),
                targets=len(ts),
                matches=len(truth),
                sql_sha256=hashlib.sha256(
                    json.dumps(sorted(truth)).encode()
                ).hexdigest(),
                plans=result,
            )
        )
    (args.out / "provider.json").write_text(json.dumps(output, indent=2))


if __name__ == "__main__":
    main()
