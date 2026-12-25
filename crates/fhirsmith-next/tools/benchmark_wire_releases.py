#!/usr/bin/env python3
"""Measure equal R4 and R5 terminology requests against freshly started processes."""

import argparse
from collections import defaultdict
import gzip
import json
import os
from pathlib import Path
import shutil
import sqlite3
import struct
import subprocess
import time
from urllib.error import URLError
from urllib.request import urlopen

from benchmark_mixed import ranks
from benchmark_release import (
    EDITION,
    LOINC,
    ROOT,
    SUPPLEMENT,
    answer,
    call,
    digest,
    requests,
    snapshot,
)
from check_procedural import PROPERTY, expansion_properties

DECLARATION = (
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property"
)
LAYER = "urn:fhirsmith:benchmark:typed-loinc-layer"
FIELDS = {
    "review-cohort": {"valueInteger": 7},
    "review-origin": {
        "valueCoding": {
            "system": "urn:fhirsmith:benchmark:origin",
            "version": "1",
            "code": "test",
            "display": "Test group",
        }
    },
}
COUNT = 32768
OFFSET = 19977
SIZE = 50


def property_fixture(out):
    with sqlite3.connect(f"file:{EDITION}?mode=ro&immutable=1", uri=True) as connection:
        codes = connection.execute(
            "SELECT code,display FROM concept WHERE active=1 ORDER BY id LIMIT ?",
            (COUNT,),
        ).fetchall()
        # places 200000.. of ix_order 'walk' (little-endian u32 concept ids, 1,024 per block)
        walk = b"".join(
            data
            for (data,) in connection.execute(
                "SELECT data FROM ix_order WHERE name='walk' AND block BETWEEN ? AND ? ORDER BY block",
                (200000 // 1024, (200000 + SIZE) // 1024),
            )
        )
        start = 200000 % 1024 * 4
        ordinal = [
            connection.execute("SELECT code FROM concept WHERE id=?", (i,)).fetchone()
            for (i,) in struct.iter_unpack("<I", walk[start : start + SIZE * 4])
        ]
    assert len(codes) == COUNT and len(ordinal) == SIZE
    declarations = [
        {
            "code": code,
            "type": "integer" if code == "review-cohort" else "Coding",
            "uri": f"{LAYER}:{code}",
        }
        for code in FIELDS
    ]
    concepts = [
        {
            "code": code,
            "property": [{"code": key, **value} for key, value in FIELDS.items()],
        }
        for code, _ in codes
    ]
    layer = {
        "resourceType": "CodeSystem",
        "url": LAYER,
        "version": "1",
        "status": "active",
        "content": "supplement",
        "supplements": LOINC + "|2.83",
        "property": declarations,
        "concept": concepts,
    }
    file = out / "typed-loinc.json"
    file.write_text(json.dumps(layer, separators=(",", ":")))
    return file, declarations, codes[OFFSET : OFFSET + SIZE], [x[0] for x in ordinal]


def typed_request():
    selection = {
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [
                {
                    "system": LOINC,
                    "version": "2.83",
                    "filter": [{"property": "review-cohort", "op": "=", "value": "7"}],
                }
            ]
        },
    }
    return (
        "ValueSet/$expand",
        json.dumps(
            {
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "valueSet", "resource": selection},
                    {"name": "useSupplement", "valueCanonical": LAYER + "|1"},
                    {"name": "excludeNested", "valueBoolean": True},
                    {"name": "offset", "valueInteger": OFFSET},
                    {"name": "count", "valueInteger": SIZE},
                    *[{"name": "property", "valueCode": code} for code in FIELDS],
                ],
            }
        ).encode(),
    )


def assert_typed(body, release, declarations, expected):
    expansion = body["expansion"]
    rows = expansion["contains"]
    assert expansion.get("total") in (None, COUNT) and expansion["offset"] == OFFSET, expansion
    assert [(r["code"], r["display"]) for r in rows] == expected, rows
    assert any(
        p["name"] == "used-supplement"
        and (p.get("valueUri") or p.get("valueCanonical")) == LAYER + "|1"
        for p in expansion["parameter"]
    ), expansion
    if release == "r4":
        assert "property" not in expansion and all(
            "property" not in row for row in rows
        )
        definitions = [
            {
                e["url"]: next(v for k, v in e.items() if k.startswith("value"))
                for e in declaration["extension"]
            }
            for declaration in expansion["extension"]
            if declaration["url"] == DECLARATION
        ]
    else:
        definitions = expansion["property"]
        assert all(e["url"] != DECLARATION for e in expansion.get("extension", []))
        assert all(
            e["url"] != PROPERTY for row in rows for e in row.get("extension", [])
        )
    loaded = {d["code"]: d["uri"] for d in definitions}
    assert all(loaded.get(d["code"]) == d["uri"] for d in declarations), definitions
    values = []
    for row in rows:
        facts = expansion_properties(row, release == "r5")
        selected = {
            f["code"]: {k: v for k, v in f.items() if k.startswith("value")}
            for f in facts
            if f["code"] in FIELDS
        }
        assert selected == FIELDS, (row["code"], facts)
        values.append([row["system"], row["code"], row["display"], facts])
    return {"properties": definitions, "contains": values}


def wait_ready(process, base):
    deadline = time.monotonic() + 120
    while process.poll() is None and time.monotonic() < deadline:
        try:
            with urlopen(base + "metadata", timeout=2):
                return
        except (URLError, TimeoutError):
            time.sleep(0.1)
    raise RuntimeError(f"Startup failed for {base}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument(
        "--binary", type=Path, default=ROOT.parents[1] / "target/release/fhirsmith-next"
    )
    parser.add_argument("--cpus", default="6,7")
    parser.add_argument("--port", type=int, default=19934)
    parser.add_argument("--warm", type=int, default=10)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.warm < 1 or args.repeats < 1:
        parser.error("Provide positive --warm and --repeats")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    server = out / "fhirsmith-next"
    shutil.copy2(args.binary, server)
    fixture, declarations, typed_codes, ordinal_codes = property_fixture(out)
    queries = requests()
    queries = {key: queries[key] for key in ("ordinal", "supplement", "batch")}
    queries["typed"] = typed_request()
    with gzip.open(ROOT / "benchmarks/release.jsonl.gz", "rt") as handle:
        expected = {
            row["case"]: row["sha256"]
            for row in map(json.loads, handle)
            if row["arm"] == "rust" and row["case"] in queries and row.get("sha256")
        }

    measurements = defaultdict(list)
    memory = defaultdict(list)
    hashes = {}
    with (out / "samples.jsonl").open("w") as ledger:
        # Prime the shared on-disk indexes before measuring fresh processes.
        runs = [(0, "r4")] + [
            (n, release)
            for n in range(1, args.repeats + 1)
            for release in (("r4", "r5") if n % 2 else ("r5", "r4"))
        ]
        for repetition, release in runs:
            lane = out / f"{repetition}-{release}"
            lane.mkdir()
            tmp = lane / "tmp"
            tmp.mkdir()
            active = [str(SUPPLEMENT), str(fixture)]
            manifest = lane / "manifest.json"
            manifest.write_text(
                json.dumps(
                    {
                        "listen": f"127.0.0.1:{args.port}",
                        "workers": 2,
                        "queue": 2,
                        "session_db": str(lane / "sessions.sqlite"),
                        "editions": [str(EDITION)],
                        "resources": active,
                        "r5_resources": active,
                        "global_supplements": [
                            json.loads(SUPPLEMENT.read_text())["url"] + "|2.82"
                        ],
                        "supplement_index_dir": str(out / "indexes"),
                    }
                )
            )
            base = f"http://127.0.0.1:{args.port}/{release}/"
            with (lane / "server.log").open("w") as log:
                start = time.monotonic()
                process = subprocess.Popen(
                    [
                        "taskset",
                        "-c",
                        args.cpus,
                        str(server),
                        "--manifest",
                        str(manifest),
                    ],
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    env={**os.environ, "TMPDIR": str(tmp)},
                )
                try:
                    wait_ready(process, base)
                    initial = {
                        "startup_ms": (time.monotonic() - start) * 1000,
                        **snapshot(process.pid),
                    }
                    for phase in ("first", "warm") if repetition else ("prime",):
                        for _ in range(args.warm if phase == "warm" else 1):
                            for case, query in queries.items():
                                status, milliseconds, body = call(base, query)
                                assert status == 200, (release, case, body)
                                if phase != "warm":
                                    (lane / f"{case}.json").write_text(
                                        json.dumps(body, ensure_ascii=False)
                                    )
                                if case == "ordinal":
                                    expansion = body["expansion"]
                                    # the server omits the optional total on a truncated page (as FHIRsmith)
                                    assert expansion.get("total") in (None, 257266)
                                    assert [
                                        r["code"] for r in expansion["contains"]
                                    ] == ordinal_codes
                                if case == "supplement":
                                    assert body["expansion"].get("total") in (None, 6852)
                                projected = (
                                    assert_typed(
                                        body, release, declarations, typed_codes
                                    )
                                    if case == "typed"
                                    else answer(case, body)
                                )
                                identity = digest(projected)
                                assert identity == expected.setdefault(
                                    case, identity
                                ), (case, identity)
                                if repetition and phase == "warm":
                                    measurements[release, case].append(milliseconds)
                                hashes[release, case] = identity
                                ledger.write(
                                    json.dumps(
                                        dict(
                                            repetition=repetition,
                                            release=release,
                                            phase=phase,
                                            case=case,
                                            ms=milliseconds,
                                            answer_sha256=identity,
                                        )
                                    )
                                    + "\n"
                                )
                    if repetition:
                        memory[release].append(
                            {
                                "repetition": repetition,
                                "ready": initial,
                                "after": snapshot(process.pid),
                            }
                        )
                finally:
                    process.terminate()
                    process.wait(timeout=10)

    report = {
        "binary_sha256": digest_bytes(server),
        "edition_sha256": digest_bytes(EDITION),
        "cpus": args.cpus,
    }
    for release in ("r4", "r5"):
        report[release] = {
            "memory": memory[release],
            "cases": {
                case: {
                    **ranks(measurements[release, case]),
                    "n": len(measurements[release, case]),
                    "sha256": hashes[release, case],
                }
                for case in queries
            },
        }
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")


def digest_bytes(file):
    from hashlib import file_digest

    with file.open("rb") as handle:
        return file_digest(handle, "sha256").hexdigest()


if __name__ == "__main__":
    main()
