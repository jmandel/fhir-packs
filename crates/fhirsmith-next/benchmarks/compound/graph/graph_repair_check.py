#!/usr/bin/env python3
"""Repeat the two slow 50-client first-use graph cohorts after the ECL type correction."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import sys
import time

from graph_bench import connect, quant
from graph_http import digest
from graph_load import cases, stage

FAMILIES = ("one-narrow-hierarchy", "two-hop-membership")


def main():
    cli = argparse.ArgumentParser()
    for arg in ("repo", "manifest", "fix-only", "graph-fixed", "out"):
        cli.add_argument("--" + arg, type=Path, required=True)
    cli.add_argument("--previous-raw", type=Path)
    cli.add_argument("--allocator", default="/usr/lib/libjemalloc.so.2")
    args = cli.parse_args()
    sys.path.insert(0, str(args.repo / "tools"))
    import architecture_fixtures as af
    from replay_r4_report import canonical

    args.out.mkdir(exist_ok=True, parents=True)
    config = json.loads(args.manifest.read_text())
    ed = next(e for e in config["editions"] if "sct-intl" in e["path"])
    db = connect(Path(ed["path"]))
    all_cases = cases(db, 100, af)
    db.close()
    families = {f: all_cases[f] for f in FAMILIES}
    assert all(
        len({digest(x["body"]) for x in rows}) == 100 for rows in families.values()
    )
    manifest = args.out / "manifest.json"
    manifest.write_text(json.dumps(dict(editions=[ed], resources=[])))
    hashes = {}
    if args.previous_raw:
        for row in json.loads(args.previous_raw.read_text()):
            if row["family"] in families:
                assert hashes.setdefault(row["id"], row["sha"]) == row["sha"]
        assert set(hashes) == {c["id"] for rows in families.values() for c in rows}
    arms = {
        "fix-only": args.fix_only.absolute(),
        "graph-fixed": args.graph_fixed.absolute(),
    }
    measurements = []
    durations = {}
    for n, order in enumerate([list(arms), list(reversed(arms))]):
        for arm in order:
            dest = args.out / f"{n}-{arm}"
            dest.mkdir(exist_ok=True)
            # af.server's only subprocess is the new Rust instance. The Python
            # interpreter was started normally; only its child loads jemalloc.
            before = os.environ.get("LD_PRELOAD")
            try:
                os.environ["LD_PRELOAD"] = args.allocator
                with af.server(arms[arm], manifest, dest) as port:
                    for family, rows in families.items():
                        ordered = list(rows)
                        random.Random(260626 + n).shuffle(ordered)
                        start = time.monotonic()
                        batch = stage(port, ordered, 50)
                        durations[f"{n}/{arm}/{family}"] = time.monotonic() - start
                        for item, status, raw, elapsed in batch:
                            answer = json.loads(raw)
                            result = answer["expansion"]
                            actual = sorted(
                                x["code"] for x in result.get("contains", [])
                            )
                            assert (status, result["total"], actual) == (
                                200,
                                len(item["expected"]),
                                item["expected"],
                            ), item["id"]
                            wire = digest(canonical(answer, "ValueSet/$expand"))
                            assert hashes.setdefault(item["id"], wire) == wire, item[
                                "id"
                            ]
                            measurements.append(
                                dict(
                                    round=n,
                                    arm=arm,
                                    family=family,
                                    id=item["id"],
                                    ms=elapsed,
                                    digest=wire,
                                )
                            )
            finally:
                if before is None:
                    del os.environ["LD_PRELOAD"]
                else:
                    os.environ["LD_PRELOAD"] = before

    def distribution(values):
        return dict(
            n=len(values), p50_ms=quant(values, 0.50), p95_ms=quant(values, 0.95)
        )

    summary = {
        family: {
            arm: {
                "pooled": distribution(
                    [
                        x["ms"]
                        for x in measurements
                        if x["family"] == family and x["arm"] == arm
                    ]
                ),
                "by_server_order": [
                    distribution(
                        [
                            x["ms"]
                            for x in measurements
                            if x["family"] == family
                            and x["arm"] == arm
                            and x["round"] == n
                        ]
                    )
                    for n in range(2)
                ],
            }
            for arm in arms
        }
        for family in FAMILIES
    }
    (args.out / "raw.json").write_text(json.dumps(measurements))
    result = dict(
        source_edition_sha256=ed["sha256"],
        binary_sha256={
            k: hashlib.sha256(v.read_bytes()).hexdigest() for k, v in arms.items()
        },
        methodology="AB then BA, one fresh process for each arm in each pair. Each cohort has 100 distinct anonymous ECL requests at 50 clients, each used exactly once per server. Warm host page cache. Server-only jemalloc. p50/p95 use nearest rank.",
        cpu_affinity=sorted(os.sched_getaffinity(0)),
        timed_burst_wall_s=round(sum(durations.values()), 3),
        durations_s=durations,
        exact_source_and_whole_body_matches=len(measurements),
        previous_normalized_wire_digests_checked=bool(args.previous_raw),
        raw_sha256=hashlib.sha256((args.out / "raw.json").read_bytes()).hexdigest(),
        summary=summary,
    )
    (args.out / "summary.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
