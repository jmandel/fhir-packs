#!/usr/bin/env python3
"""Replay fixed EX07 payloads and boundary pages against two standalone binaries."""

import argparse
from collections import Counter
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import subprocess
import time

from benchmark_mixed import ranks
from benchmark_wire_releases import wait_ready

SYSTEMS = [
    "http://snomed.info/sct",
    "http://loinc.org",
    "http://www.nlm.nih.gov/research/umls/rxnorm",
]
KNOWN = dict(filter="amphetamine", systems=SYSTEMS, count=200)
POOL_FILTERS = ("tobramycin", "ribs", "griseofulvin", "pepper")


def digest(value):
    return hashlib.sha256(
        json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def payload(filter, systems, count, offset=None, flat=False):
    parameters = [
        {
            "name": "valueSet",
            "resource": {
                "resourceType": "ValueSet",
                "compose": {"include": [{"system": system} for system in systems]},
            },
        },
        {"name": "filter", "valueString": filter},
        {"name": "count", "valueInteger": count},
    ]
    if offset is not None:
        parameters.append({"name": "offset", "valueInteger": offset})
    if flat:
        parameters.append({"name": "excludeNested", "valueBoolean": True})
    return {"resourceType": "Parameters", "parameter": parameters}


def call(conn, request):
    data = json.dumps(request)
    start = time.perf_counter()
    conn.request(
        "POST",
        "/r4/ValueSet/$expand",
        body=data,
        headers={"Content-Type": "application/fhir+json"},
    )
    response = conn.getresponse()
    wire = response.read()
    latency = (time.perf_counter() - start) * 1000
    body = json.loads(wire)
    assert response.status == 200 and body["resourceType"] == "ValueSet", body
    exp = body["expansion"]
    exp.pop("identifier", None)
    exp.pop("timestamp", None)
    return body, latency


def compare(conn, request, key, slot, reference):
    body, elapsed = call(conn, request)
    checksum = digest(body)
    assert checksum == reference.setdefault(key, checksum), (
        key,
        checksum,
        reference[key],
    )
    if not slot.exists():
        slot.write_text(
            json.dumps({"request": request, "response": body}, indent=2) + "\n"
        )
    return body["expansion"], elapsed


def run(conn, cases, repeats, directory, reference):
    metrics = {}
    for case in cases:
        term = case["filter"]
        request = payload(**case)
        timings = []
        for _ in range(repeats):
            exp, took = compare(
                conn, request, term, directory / f"{term}.json", reference
            )
            assert exp["total"] >= len(exp["contains"]) > 0
            timings.append(took)
        metrics[term] = {
            "first_ms": timings[0],
            "warm_ms": ranks(timings[1:]),
            "all_ms": timings,
            "total": exp["total"],
            "rows": len(exp["contains"]),
            "returned_systems": dict(Counter(row["system"] for row in exp["contains"])),
            "used_code_system": [
                v for v in exp.get("parameter", []) if v["name"] == "used-codesystem"
            ],
            "sha256": reference[term],
        }

    for case in (cases[0], cases[2]):
        term, systems = case["filter"], case["systems"]

        def probe(label, count, offset, include=systems):
            request = payload(term, include, count, offset, flat=True)
            exp, elapsed = compare(
                conn,
                request,
                (term, label),
                directory / f"{term}-{label}.json",
                reference,
            )
            assert exp.get("offset", 0) == offset
            return exp, elapsed

        total, _ = probe("total", 0, 0)
        wide, _ = probe("wide", 10_000, 0)
        rows = wide["contains"]
        assert len(rows) == total["total"] == wide["total"]
        assert not total.get("contains")
        sizes = []
        for i, system in enumerate(systems):
            scoped, _ = probe(f"provider-{i}", 0, 0, [system])
            count = scoped["total"]
            assert not scoped.get("contains")
            assert rows[sum(sizes) : sum(sizes) + count] == [
                row for row in rows if row["system"] == system
            ]
            sizes.append(count)
        assert sum(sizes) == total["total"] and sum(bool(n) for n in sizes) >= 2
        offset = 0
        pages = {}
        for i, count in enumerate(sizes):
            offset += count
            if 0 < offset < len(rows):
                start = max(0, offset - 2)
                page, took = probe(f"boundary-{i}", 4, start)
                assert page["total"] == len(rows)
                assert page["contains"] == rows[start : start + 4]
                pages[str(start)] = {"ms": took, "rows": len(page["contains"])}
        tail, _ = probe("past-end", 5, len(rows) + 5)
        assert tail["total"] == len(rows) and not tail.get("contains")
        metrics[term]["page_controls"] = {
            "providers": dict(zip(systems, sizes)),
            "windows": pages,
        }
    return metrics


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("head", type=Path)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("pool", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--repeats", type=int, default=6)
    parser.add_argument("--port", type=int, default=19939)
    args = parser.parse_args()
    source = json.loads(args.manifest.read_text())
    pool = json.loads(args.pool.read_text())
    cases = [
        KNOWN,
        *(next(row for row in pool if row["filter"] == term) for term in POOL_FILTERS),
    ]
    out = args.output.resolve()
    out.mkdir(parents=True)
    report = {"manifest": str(args.manifest.resolve()), "cases": cases, "arms": {}}
    reference = {}
    for arm, binary in (("baseline", args.baseline), ("head", args.head)):
        directory = out / arm
        directory.mkdir()
        tmp = directory / "tmp"
        tmp.mkdir()
        cfg = {
            **source,
            "listen": f"127.0.0.1:{args.port}",
            "session_db": str(directory / "sessions.sqlite"),
        }
        path = directory / "manifest.json"
        path.write_text(json.dumps(cfg))
        with (directory / "server.log").open("w") as log:
            process = subprocess.Popen(
                [str(binary.resolve()), "--manifest", str(path)],
                stdout=log,
                stderr=subprocess.STDOUT,
                env={**os.environ, "TMPDIR": str(tmp)},
            )
            try:
                wait_ready(process, f"http://127.0.0.1:{args.port}/r4/")
                conn = HTTPConnection("127.0.0.1", args.port, timeout=45)
                try:
                    report["arms"][arm] = {
                        "sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                        "metrics": run(conn, cases, args.repeats, directory, reference),
                    }
                finally:
                    conn.close()
            finally:
                process.terminate()
                process.wait(timeout=10)
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
