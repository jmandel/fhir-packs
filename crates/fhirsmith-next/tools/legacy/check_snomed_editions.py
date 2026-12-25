#!/usr/bin/env python3
"""Verify version routing, lookup, validation and random-access expansion for every installed SNOMED edition."""

import argparse
import json
from pathlib import Path
import sqlite3
import struct
from urllib.request import Request, urlopen

SCT = "http://snomed.info/sct"
BLOCK = 1024


def post(base, route, parameters):
    request = Request(
        base + "/" + route,
        json.dumps({"resourceType": "Parameters", "parameter": parameters}).encode(),
        {"Content-Type": "application/fhir+json"},
    )
    with urlopen(request, timeout=60) as response:
        return json.load(response)


def param(name, field, value):
    return {"name": name, field: value}


def value(params, name):
    return next(
        v
        for item in params["parameter"]
        if item["name"] == name
        for k, v in item.items()
        if k.startswith("value")
    )


def verify(args):
    manifest = args.manifest.resolve()
    versions = {}
    for entry in json.loads(manifest.read_text())["editions"]:
        base = manifest.parent
        if isinstance(entry, dict) and "receipt" in entry:
            receipt = base / entry["receipt"]
            entry = json.loads(receipt.read_text())["edition"]
            base = receipt.parent
        path = base / (entry["path"] if isinstance(entry, dict) else entry)
        with sqlite3.connect(path.resolve().as_uri() + "?mode=ro&immutable=1", uri=True) as db:
            tables = {row[0] for row in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}
            if {"Information", "Concepts", "Designations", "Properties"} <= tables and "code_system" not in tables:
                continue  # Original CPT database in a mixed-edition catalog.
            system, version = db.execute(
                "SELECT uri,version FROM code_system WHERE served=1"
            ).fetchone()
            if system != SCT:
                continue
            # ix_order 'walk': little-endian u32 concept ids, BLOCK per row (tx-terminology/1)
            reached = db.execute(
                "SELECT sum(length(data))/4 FROM ix_order WHERE name='walk'"
            ).fetchone()[0]
            offset = min(200000, reached // 2)
            n = min(3, reached - offset)
            assert n, version
            ids = []
            for place in range(offset, offset + n):
                block, = db.execute(
                    "SELECT data FROM ix_order WHERE name='walk' AND block=?",
                    (place // BLOCK,),
                ).fetchone()
                ids += struct.unpack_from("<I", block, place % BLOCK * 4)
            expected = [
                db.execute("SELECT code FROM concept WHERE id=?", (i,)).fetchone()[0]
                for i in ids
            ]
        assert version not in versions
        versions[version] = expected[0]
        vs = {
            "resourceType": "ValueSet",
            "status": "active",
            "compose": {"include": [{"system": SCT, "version": version}]},
        }
        expansion = post(
            args.base,
            "ValueSet/$expand",
            [
                param("valueSet", "resource", vs),
                param("excludeNested", "valueBoolean", True),
                param("offset", "valueInteger", offset),
                param("count", "valueInteger", n),
            ],
        )["expansion"]
        got = [c["code"] for c in expansion["contains"]]
        assert got == expected, (version, offset, got, expected)
        params = [
            param("system", "valueUri", SCT),
            param("version", "valueString", version),
            param("code", "valueCode", got[0]),
        ]
        look = post(args.base, "CodeSystem/$lookup", params)
        assert value(look, "version") == version and value(look, "code") == got[0]
        result = post(args.base, "CodeSystem/$validate-code", params)
        assert value(result, "result") and value(result, "version") == version, (
            version,
            result,
        )
        print(version, offset, *got)
    assert versions, "No SNOMED editions configured"
    # Replaying a family hint must pick the latest within that family regardless of manifest order.
    for family in sorted({v.rsplit("/version/", 1)[0] for v in versions}):
        latest = max(v for v in versions if v.rsplit("/version/", 1)[0] == family)
        lookup = post(
            args.base,
            "CodeSystem/$lookup",
            [
                param("system", "valueUri", SCT),
                param("code", "valueCode", versions[latest]),
                param("system-version", "valueCanonical", SCT + "|" + family),
                param("default-to-latest-version", "valueBoolean", True),
            ],
        )
        assert value(lookup, "version") == latest, (
            family,
            latest,
            value(lookup, "version"),
        )
    print(f"{len(versions)} edition releases passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--manifest", type=Path, default=Path("config/replay.t1.local.json")
    )
    parser.add_argument("--base", default="http://127.0.0.1:19730/r4")
    verify(parser.parse_args())
