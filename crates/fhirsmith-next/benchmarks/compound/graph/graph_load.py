#!/usr/bin/env python3
"""Verify and time a finite distinct-input burst at 50 persistent HTTP clients with a synchronized start."""

import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
from pathlib import Path
import random
import sys
import threading
import time
from graph_bench import connect, prop, quant
from graph_http import fixtures, digest
from shared_site import cohorts, query, FINDING_SITE, DIRECT_PROCEDURE_SITE


def cases(db, count, af):
    rows = fixtures(db, 2 * count, af)
    needed = [
        "one-narrow-many",
        "one-broad-one",
        "one-narrow-hierarchy",
        "two-hop-membership",
    ]
    version = db.execute("SELECT version FROM code_system WHERE id=1").fetchone()[0]
    system = "http://snomed.info/sct"

    def body(expr):
        return af.expand(
            [
                dict(
                    system=system,
                    version=version,
                    filter=[dict(property="constraint", op="=", value=expr)],
                )
            ],
            ("count", "valueInteger", 1000),
        )

    def group(ids):
        return "(" + " OR ".join(codes[v] for v in sorted(ids)) + ")"

    codes = dict(db.execute("SELECT concept_id,code FROM concept"))
    # Deliberately antagonistic: highest outbound-degree sources and largely
    # singleton reverse destinations, on an actual typed relation.
    attr = "127489000"
    pid = prop(db, attr)
    attrrows = list(
        db.execute(
            "SELECT source_id,target_id FROM concept_link WHERE property_id=? AND active",
            (pid,),
        )
    )
    src = defaultdict(list)
    dst = defaultdict(list)
    for s, t in attrrows:
        src[s].append(t)
        dst[t].append(s)
    rank = sorted(src, key=lambda s: (-len(src[s]), s))
    light = sorted(t for t, links in dst.items() if len(links) == 1)
    sprop, tprop = prop(db, FINDING_SITE), prop(db, DIRECT_PROCEDURE_SITE)
    site = cohorts(db, sprop, tprop)["popular-64"]
    for i in range(2 * count):
        rng = random.Random(260626 + i)
        # Vary real high-degree sources while keeping a near-tie in input counts.
        ss = set(rng.sample(rank[:80], 32))
        ts = set(rng.sample(light, 33))
        if i % 2:
            ts.add(rng.choice(src[min(ss)]))
        expected = {
            s
            for s, in db.execute(
                """SELECT DISTINCT source_id FROM concept_link WHERE property_id=? AND active
          AND source_id IN (SELECT value FROM json_each(?)) AND target_id IN (SELECT value FROM json_each(?))""",
                (pid, json.dumps(sorted(ss)), json.dumps(sorted(ts))),
            )
        }
        rows.append(
            dict(
                family="high-out-low-in",
                id=f"high-out-low-in-{i}",
                expected=sorted(codes[s] for s in expected),
                body=body(group(ss) + " : " + attr + " = " + group(ts)),
                work=dict(
                    outgoing=sum(len(src[s]) for s in ss),
                    incoming=sum(len(dst[t]) for t in ts),
                ),
            )
        )
        ss = set(rng.sample(site["sources"], 4))
        ts = set(rng.sample(site["targets"], 4))
        truth = query(db, ss, ts, sprop, tprop)
        rows.append(
            dict(
                family="shared-site",
                id=f"shared-site-{i}",
                expected=sorted(codes[s] for s in truth),
                body=body(
                    group(ss)
                    + " : "
                    + FINDING_SITE
                    + " = ("
                    + group(ts)
                    + " . "
                    + DIRECT_PROCEDURE_SITE
                    + ")"
                ),
            )
        )
    needed += ["high-out-low-in", "shared-site"]
    result = {}
    for family in needed:
        seen = set()
        picked = []
        for item in rows:
            if item["family"] == family and (key := digest(item["body"])) not in seen:
                picked.append(item)
                seen.add(key)
                if len(picked) == count:
                    break
        assert len(picked) == count
        result[family] = picked
    return result


def stage(port, rows, workers):
    barrier = threading.Barrier(workers)

    # One persistent connection and equally many requests per client.
    def client(worker):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=45)
        conn.connect()
        barrier.wait()
        out = []
        for item in rows[worker::workers]:
            req = json.dumps(item["body"])
            start = time.perf_counter_ns()
            conn.request(
                "POST",
                "/r4/ValueSet/$expand",
                req,
                {"Content-Type": "application/fhir+json"},
            )
            result = conn.getresponse()
            raw = result.read()
            ms = (time.perf_counter_ns() - start) / 1e6
            out.append((item, result.status, raw, ms))
        conn.close()
        return out

    with ThreadPoolExecutor(max_workers=workers) as pool:
        return [x for group in pool.map(client, range(workers)) for x in group]


def main():
    ap = argparse.ArgumentParser()
    for key in ["repo", "manifest", "baseline", "candidate", "out"]:
        ap.add_argument("--" + key, type=Path, required=True)
    ap.add_argument("--clients", type=int, default=50)
    ap.add_argument("--distinct", type=int, default=100)
    ap.add_argument("--rounds", type=int, default=2)
    args = ap.parse_args()
    assert args.distinct >= args.clients and args.distinct % args.clients == 0
    sys.path.insert(0, str(args.repo / "tools"))
    import architecture_fixtures as af
    from replay_r4_report import canonical

    config = json.loads(args.manifest.read_text())
    ed = next(e for e in config["editions"] if "sct-intl" in e["path"])
    db = connect(Path(ed["path"]))
    families = cases(db, args.distinct, af)
    db.close()
    out = args.out
    out.mkdir(parents=True, exist_ok=True)
    (out / "load-fixtures.json").write_text(json.dumps(families))
    manifest = out / "manifest.json"
    manifest.write_text(json.dumps(dict(editions=[ed], resources=[])))
    observations = []
    normalized = {}
    for n in range(args.rounds):
        arms = ["baseline", "candidate"] if n % 2 == 0 else ["candidate", "baseline"]
        for arm in arms:
            dest = out / f"{n}-{arm}"
            dest.mkdir(exist_ok=True)
            with af.server(getattr(args, arm).absolute(), manifest, dest) as port:
                for family, rows in families.items():
                    rows = rows.copy()
                    random.Random(260626 + n).shuffle(rows)
                    for phase in ["first", "repeat"]:
                        results = stage(port, rows, args.clients)
                        for item, status, raw, ms in results:
                            body = json.loads(raw)
                            ex = body.get("expansion", {})
                            assert (
                                status == 200
                                and ex.get("total") == len(item["expected"])
                                and sorted(x["code"] for x in ex.get("contains", []))
                                == item["expected"]
                            ), (item["id"], body)
                            digest_body = digest(canonical(body, "ValueSet/$expand"))
                            rid = item["id"]
                            assert (
                                normalized.setdefault(rid, digest_body) == digest_body
                            ), (arm, rid)
                            observations.append(
                                dict(
                                    arm=arm,
                                    round=n,
                                    family=family,
                                    id=rid,
                                    phase=phase,
                                    ms=ms,
                                    sha=digest_body,
                                )
                            )
                    print(n, arm, family, flush=True)
            (out / "raw.json").write_text(json.dumps(observations))
    summary = {}
    for family in families:
        summary[family] = {}
        for arm in arms:
            summary[family][arm] = {}
            for phase in ["first", "repeat"]:
                values = [
                    x["ms"]
                    for x in observations
                    if x["arm"] == arm and x["family"] == family and x["phase"] == phase
                ]
                summary[family][arm][phase] = dict(
                    n=len(values), p50=quant(values, 0.5), p95=quant(values, 0.95)
                )
    (out / "summary.json").write_text(json.dumps(summary, indent=1))
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
