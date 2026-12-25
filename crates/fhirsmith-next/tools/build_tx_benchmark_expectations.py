"""Build the pinned five-family expectation fixture from edition and package source data."""

import argparse
import gzip
import json
from pathlib import Path

from tx_benchmark_sources import (
    FILES,
    INTERNATIONAL,
    JS_ORACLE,
    SCT,
    UPSTREAM,
    SnomedMembership,
    associations,
    digest,
    map_targets,
    read,
    source_inventory,
)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("manifest", "pools", "output"):
        ap.add_argument(arg, type=Path)
    ap.add_argument(
        "--vsac-reference",
        type=Path,
        default=Path(__file__).resolve().parents[1]
        / "benchmarks/tx-vsac-reference.json.gz",
    )
    args = ap.parse_args()
    pools = {k: read(args.pools / v) for k, v in FILES.items()}
    inventory, located, docs = source_inventory(args.manifest, pools)
    db = located[SCT, INTERNATIONAL]
    sct = SnomedMembership(db)
    native = associations(db)
    with gzip.open(args.vsac_reference, "rt") as fh:
        reference = json.load(fh)
    pages = reference["rows"]
    if (
        reference["worker"] != JS_ORACLE
        or reference["pool_sha256"] != digest(pools["EX04"])
        or [row["entry"] for row in pages] != pools["EX04"]
    ):
        raise ValueError(
            "Independent VSAC evidence differs from the pinned inputs or worker"
        )
    families = {}
    for case, pool in pools.items():
        facts = {}
        for i, entry in enumerate(pool):
            if case in ("EX02", "EX05"):
                fact = {
                    "system": SCT,
                    "version": INTERNATIONAL,
                    "total": len(sct.members(entry)),
                }
            elif case == "EX04":
                row = pages[i]
                total = row["total"]
                compose = docs["ValueSet", entry["url"]]["compose"]
                (system,) = {inc["system"] for inc in compose["include"]}
                versions = [version for uri, version in located if uri == system]
                version = INTERNATIONAL if system == SCT else versions[0]
                if system != SCT and len(versions) != 1:
                    raise ValueError(f"Ambiguous edition for {system}")
                if row["system"] not in (system, None) or (
                    row["system"] is None and row["codes"]
                ):
                    raise ValueError(f"Wrong reference system on row {i}")
                pairs = [[system, code] for code in row["codes"]]
                if len(pairs) != min(entry["count"], total):
                    raise ValueError(f"Incomplete independent page for row {i}")
                fact = {
                    "system": system,
                    "version": version,
                    "total": total,
                    "ordered_codes_sha256": digest(pairs),
                }
            else:
                targets = map_targets(case, entry, native, docs)
                fact = {"result": any(t[1] for t in targets), "targets": targets}
            if (
                fact.get("total") == 0
                if case.startswith("EX")
                else fact["result"] is False
            ):
                fact["negative_input"] = entry
            fingerprint = digest(entry)
            if fingerprint in facts:
                raise ValueError(f"Duplicate {case} pool entry {i}")
            facts[fingerprint] = fact
        families[case] = {
            "pool_sha256": digest(pool),
            "file": FILES[case],
            "inputs": facts,
        }
    sct.db.close()
    data = {
        "format": 1,
        "upstream": UPSTREAM,
        "vsac_worker": JS_ORACLE,
        "sources": inventory,
        "families": families,
    }
    with args.output.open("wb") as raw, gzip.GzipFile(
        filename="", fileobj=raw, mode="wb", mtime=0
    ) as gz:
        gz.write(
            (json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n").encode()
        )


if __name__ == "__main__":
    main()
