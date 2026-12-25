#!/usr/bin/env python3
"""Time inline ECL requests, check SQL membership and compare complete normalized FHIR bodies."""

import argparse
from collections import defaultdict
import hashlib
import http.client
import json
from pathlib import Path
import random
import time

from graph_bench import P, Q, connect, prop, quant


def digest(obj):
    return hashlib.sha256(
        json.dumps(obj, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def fixtures(db, banks, af):
    system, version = db.execute(
        "SELECT uri,version FROM code_system WHERE id=1"
    ).fetchone()
    p, q = prop(db, P), prop(db, Q)
    sql = """SELECT a.source_id,a.target_id,b.target_id FROM concept_link a JOIN concept_link b
             ON a.target_id=b.source_id WHERE a.property_id=? AND b.property_id=? AND a.active AND b.active"""
    paths = list(db.execute(sql, (p, q)))
    roots = sorted({s for s, m, t in paths})
    mids = sorted({m for s, m, t in paths})
    ends = sorted({t for s, m, t in paths})
    codes = {}
    for i, c in db.execute(
        "SELECT concept_id,code FROM concept WHERE concept_id IN (SELECT value FROM json_each(?))",
        (json.dumps(sorted(set(roots + mids + ends))),),
    ):
        codes[i] = c

    def group(ids):
        return "(" + " OR ".join(codes[i] for i in sorted(ids)) + ")"

    versioned = lambda expr, pname="constraint": af.expand(
        [
            {
                "system": system,
                "version": version,
                "filter": [{"property": pname, "op": "=", "value": expr}],
            }
        ],
        ("count", "valueInteger", 1000),
    )
    rows = []

    def add(family, idx, expr, expected, **extra):
        rows.append(
            dict(
                id=f"{family}-{idx}",
                family=family,
                body=versioned(expr),
                expected=sorted(expected),
                **extra,
            )
        )

    isa = prop(db, "116680003")
    finding = db.execute(
        "SELECT concept_id FROM concept WHERE code=?", ("404684003",)
    ).fetchone()[0]
    for bank in range(banks):
        rng = random.Random(260626 + bank)
        s, m, t = rng.choice(paths)
        narrow = {s}
        broad = set(rng.sample(roots, 47)) | narrow
        medium = set(rng.sample(mids, 95)) | {m}
        several = set(rng.sample(ends, 63)) | {t}
        for family, ss, tt in [
            ("one-narrow-many", narrow, medium),
            ("one-broad-one", broad, {m}),
        ]:
            result = db.execute(
                """SELECT DISTINCT a.source_id FROM concept_link a WHERE a.active AND a.property_id=?
                                  AND a.source_id IN (SELECT value FROM json_each(?))
                                  AND a.target_id IN (SELECT value FROM json_each(?))""",
                (p, json.dumps(sorted(ss)), json.dumps(sorted(tt))),
            )
            add(
                family,
                bank,
                f"{group(ss)} : {P} = {group(tt)}",
                [codes[x] for x, in result],
            )
        # Oracle follows SNOMED is-a parent edges starting at each value actually
        # reached by the focus. The server instead decodes its descendant posting.
        result = db.execute(
            """WITH RECURSIVE ancestry(s,v) AS (
            SELECT source_id,target_id FROM concept_link WHERE source_id=? AND property_id=? AND active
            UNION SELECT a.s,l.target_id FROM ancestry a JOIN concept_link l
            ON l.source_id=a.v AND l.property_id=? AND l.active)
            SELECT DISTINCT s FROM ancestry WHERE v=?""",
            (s, p, isa, finding),
        )
        add(
            "one-narrow-hierarchy",
            bank,
            f"{codes[s]} : {P} = (<< 404684003)",
            [codes[x] for x, in result],
        )
        ss = set(rng.sample(roots, 7)) | narrow
        mm = set(rng.sample(mids, 15)) | {m}
        result = db.execute(
            "SELECT DISTINCT a.source_id FROM concept_link a JOIN concept_link b ON a.target_id=b.source_id "
            "WHERE a.active AND b.active AND a.property_id=? AND b.property_id=? "
            "AND a.source_id IN (SELECT value FROM json_each(?)) "
            "AND a.target_id IN (SELECT value FROM json_each(?)) "
            "AND b.target_id IN (SELECT value FROM json_each(?))",
            (
                p,
                q,
                json.dumps(sorted(ss)),
                json.dumps(sorted(mm)),
                json.dumps(sorted(several)),
            ),
        )
        add(
            "two-hop-membership",
            bank,
            f"{group(ss)} : {P} = ({group(mm)} : {Q} = {group(several)})",
            [codes[x] for x, in result],
        )
    for raw in af.graph_cases(db):
        f = raw["body"]["parameter"][0]["resource"]["compose"]["include"][0]["filter"][
            0
        ]
        add(raw["case"], 0, f["value"], raw["relational_codes"])
    # Same two constraints as graph-group-41355003, now without role grouping.
    ungrouped = db.execute(
        """SELECT DISTINCT c.code FROM concept c JOIN concept_link a ON c.concept_id=a.source_id
           JOIN concept_link b ON a.source_id=b.source_id JOIN concept x ON x.concept_id=a.target_id JOIN concept y ON y.concept_id=b.target_id
           WHERE c.code='10075000' AND a.property_id=? AND b.property_id=? AND a.active AND b.active
           AND x.code='360270004' AND y.code='41355003'""",
        (prop(db, "260686004"), prop(db, "424244007")),
    )
    add(
        "cross-group-ungrouped",
        0,
        "10075000 : 260686004=360270004,424244007=41355003",
        [c for c, in ungrouped],
    )
    for threshold in (1, 3):
        expr = f"371145003 : 1142135004 > #{threshold}"
        result = db.execute(
            """SELECT DISTINCT c.code FROM concept c JOIN concept_literal v ON v.concept_id=c.concept_id
              WHERE c.code=? AND v.property_id=? AND v.active AND CAST(v.value AS REAL)>?""",
            ("371145003", prop(db, "1142135004"), threshold),
        )
        add("literal-" + str(threshold), 0, expr, [c for c, in result])
    # This is an intentionally unsupported FHIR compose.filter.property spelling.
    # Never count an error body as a successful graph traversal.
    rows.append(
        dict(
            id="raw-dotted-property",
            family="raw-dotted-property",
            body=versioned("1", P + "." + Q),
            expected=None,
        )
    )
    return rows


def main():
    parser = argparse.ArgumentParser()
    for arg in ["repo", "manifest", "baseline", "candidate", "out"]:
        parser.add_argument("--" + arg, type=Path, required=True)
    parser.add_argument("--banks", type=int, default=20)
    parser.add_argument("--repeats", type=int, default=2)
    parser.add_argument("--rounds", type=int, default=2)
    args = parser.parse_args()
    import sys

    sys.path.insert(0, str(args.repo / "tools"))
    import architecture_fixtures as af
    from replay_r4_report import canonical

    assert args.banks >= 1 and args.repeats >= 1 and args.rounds >= 1
    config = json.loads(args.manifest.read_text())
    edition = next(e for e in config["editions"] if "sct-intl" in e["path"])
    db = connect(Path(edition["path"]))
    rows = fixtures(db, args.banks, af)
    db.close()
    out = args.out
    out.mkdir(parents=True, exist_ok=True)
    (out / "http-fixtures.json").write_text(json.dumps(rows))
    minimal = out / "http-manifest.json"
    minimal.write_text(json.dumps(dict(editions=[edition], resources=[])))
    all_samples = []
    expected_body = {}
    evidence = {}
    for rnd in range(args.rounds):
        arms = ["baseline", "candidate"] if rnd % 2 == 0 else ["candidate", "baseline"]
        for arm in arms:
            dest = out / f"{rnd}-{arm}"
            dest.mkdir(exist_ok=True)
            binary = getattr(args, arm).absolute()
            with af.server(binary, minimal, dest) as port:
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=45)
                order = rows.copy()
                random.Random(87106 + rnd).shuffle(order)
                for item in order:
                    rid = item["id"]
                    data = json.dumps(item["body"])
                    for hit in range(1 + args.repeats):
                        start = time.perf_counter_ns()
                        conn.request(
                            "POST",
                            "/r4/ValueSet/$expand",
                            data,
                            {"Content-Type": "application/fhir+json"},
                        )
                        r = conn.getresponse()
                        raw = r.read()
                        ms = (time.perf_counter_ns() - start) / 1e6
                        body = json.loads(raw)
                        exp = body.get("expansion", {})
                        if item["expected"] is None:
                            assert (
                                r.status >= 400
                                and body["resourceType"] == "OperationOutcome"
                            ), (rid, r.status, body)
                        else:
                            observed = [x["code"] for x in exp.get("contains", [])]
                            assert (r.status, exp.get("total"), sorted(observed)) == (
                                200,
                                len(item["expected"]),
                                item["expected"],
                            ), (rid, r.status, body, item["expected"])
                        norm = canonical(body, "ValueSet/$expand")
                        d = digest(norm)
                        if rid in expected_body:
                            assert expected_body[rid] == d, (rid, arm, norm)
                        expected_body[rid] = d
                        if rid not in evidence:
                            evidence[rid] = {"status": r.status, "normalized": norm}
                        all_samples.append(
                            dict(
                                round=rnd,
                                arm=arm,
                                family=item["family"],
                                id=rid,
                                stage="first" if not hit else "repeat",
                                ms=ms,
                                status=r.status,
                                body_sha256=d,
                            )
                        )
                conn.close()
            (out / "http-raw.json").write_text(json.dumps(all_samples))
    stats = defaultdict(list)
    for x in all_samples:
        stats[(x["family"], x["arm"], x["stage"])].append(x["ms"])
    summary = {
        f: {
            a: {
                s: dict(n=len(v), p50=quant(v, 0.5), p95=quant(v, 0.95))
                for (ff, aa, s), v in stats.items()
                if ff == f and aa == a
            }
            for a in arms
        }
        for f in sorted({r["family"] for r in rows})
    }
    (out / "http-summary.json").write_text(json.dumps(summary, indent=2))
    (out / "http-responses.json").write_text(json.dumps(evidence))
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
