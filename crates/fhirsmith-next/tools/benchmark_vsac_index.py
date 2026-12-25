#!/usr/bin/env python3
"""Compare cold and warm pages from the EX04 extensional VSAC pool."""

import argparse
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import subprocess
import time
from urllib.parse import urlencode

from benchmark_mixed import ranks
from benchmark_release import EDITION, snapshot
from benchmark_wire_releases import wait_ready


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


VERSION_CONTROL = "urn:fhirsmith:ex04:edition-membership"
LOINC_283_ONLY = "115505-0"


def edition_fixture(resource, path):
    source = resource["compose"]["include"][0]
    concepts = [{"code": LOINC_283_ONLY}, *source["concept"][:1024]]
    value = {
        "resourceType": "ValueSet",
        "url": VERSION_CONTROL,
        "status": "active",
        "compose": {"include": [{"system": source["system"], "concept": concepts}]},
    }
    path.write_text(json.dumps(value))
    return str(path)


def control(conn, canonical, resource):
    def request(route, parameters=None, session=None):
        headers = {"Content-Type": "application/fhir+json"}
        if session:
            headers["X-Cache-Id"] = session
        body = None
        if parameters is not None:
            body = json.dumps({"resourceType": "Parameters", "parameter": parameters})
        conn.request("GET" if body is None else "POST", "/r4/" + route, body, headers)
        response = conn.getresponse()
        value = json.loads(response.read())
        return response.status, value

    def session():
        status, body = request("$cache-control?mode=start")
        assert status == 200, body
        return next(p["valueId"] for p in body["parameter"] if p["name"] == "cache-id")

    route = "ValueSet/$expand"
    url = {"name": "url", "valueUri": canonical}
    count = {"name": "count", "valueInteger": 2}
    private = session()
    override = session()
    supplemental = session()
    try:
        status, public = request(route, [url, count])
        assert status == 200, public
        rows = resource["compose"]["include"][0]["concept"]
        allowed = {row["code"] for row in public["expansion"]["contains"]}
        assert {row["code"] for row in rows[:2]} == allowed
        rows[0], rows[1] = rows[1], rows[0]
        status, uploaded = request(
            route, [url, count, {"name": "tx-resource", "resource": resource}], private
        )
        assert status == 200, uploaded
        status, resumed = request(route, [url, count], private)
        assert status == 200, resumed
        public_codes = [row["code"] for row in public["expansion"]["contains"]]
        for scoped in (uploaded, resumed):
            assert [
                row["code"] for row in scoped["expansion"]["contains"]
            ] == public_codes[::-1]
        status, restored = request(route, [url, count])
        assert status == 200, restored
        assert restored["expansion"]["contains"] == public["expansion"]["contains"]

        code_system = "http://loinc.org"
        local = {
            "resourceType": "CodeSystem",
            "url": code_system,
            "version": "2.83",
            "status": "active",
            "caseSensitive": True,
            "content": "complete",
            "concept": [
                {"code": code, "display": "Private local code"} for code in allowed
            ],
        }
        status, blocked = request(
            route, [url, count, {"name": "tx-resource", "resource": local}], override
        )
        assert status == 422 and blocked["resourceType"] == "OperationOutcome", blocked

        supplement_url = "urn:fhirsmith:ex04:private-supplement"
        supplement = {
            "resourceType": "CodeSystem",
            "url": supplement_url,
            "version": "1",
            "status": "active",
            "content": "supplement",
            "supplements": code_system + "|2.83",
            "concept": [
                {
                    "code": public_codes[0],
                    "designation": [
                        {
                            "language": "en",
                            "value": "isolationexampledesignation",
                        }
                    ],
                }
            ],
        }
        text = {"name": "filter", "valueString": "isolationexampledesignation"}
        layer = {"name": "useSupplement", "valueCanonical": supplement_url}
        status, augmented = request(
            route,
            [url, count, text, layer, {"name": "tx-resource", "resource": supplement}],
            supplemental,
        )
        assert status == 200, augmented
        assert [
            row["code"] for row in augmented["expansion"]["contains"]
        ] == public_codes[:1]
        status, unlayered = request(route, [url, count, text])
        assert status == 200 and unlayered["expansion"]["total"] == 0, unlayered

        explicit = []
        for version in ("2.82", "2.83", "2.82"):
            binding = {
                "name": "system-version",
                "valueCanonical": code_system + "|" + version,
            }
            offset = {"name": "offset", "valueInteger": 610}
            status, selected = request(route, [url, count, binding, offset])
            assert status == 200, selected
            exp = selected["expansion"]
            exp.pop("identifier", None)
            exp.pop("timestamp", None)
            assert any(
                p.get("name") == "used-codesystem" and version in str(p)
                for p in exp["parameter"]
            ), exp
            explicit.append(exp)
        assert explicit[0] == explicit[2]
        displays = []
        for exp in explicit:
            assert exp["contains"][0]["code"] == "10328-3", exp
            displays.append(exp["contains"][0]["display"])
        assert displays == [
            "Lymphocytes/Leukocytes in Cerebral spinal fluid by Manual count",
            "Lymphocytes/Leukocytes in Cerebrospinal Fluid by Manual count",
            "Lymphocytes/Leukocytes in Cerebral spinal fluid by Manual count",
        ], displays
        membership = []
        for version in ("2.82", "2.83", "2.82"):
            binding = {
                "name": "system-version",
                "valueCanonical": code_system + "|" + version,
            }
            endpoint = {"name": "url", "valueUri": VERSION_CONTROL}
            status, sample = request(route, [endpoint, count, binding])
            assert status == 200, sample
            expansion = sample["expansion"]
            membership.append([expansion["total"], expansion["contains"][0]["code"]])
            warning = any(
                LOINC_283_ONLY in issue["details"]["text"]
                for outcome in sample.get("contained", [])
                for issue in outcome.get("issue", [])
            )
            assert warning == (version == "2.82"), sample
        assert membership == [
            [1024, public_codes[0]],
            [1025, LOINC_283_ONLY],
            [1024, public_codes[0]],
        ]

        return {
            "session_codes": public_codes[::-1],
            "private_native_override": "HTTP 422",
            "private_designation_code": public_codes[0],
            "explicit_version_totals": [exp["total"] for exp in explicit],
            "explicit_version_displays": displays,
            "edition_specific_membership": membership,
        }
    finally:
        for token in (private, override, supplemental):
            request("$cache-control?mode=end", session=token)


def selected_valueset(package, oid):
    directory = package / "package" if (package / "package").is_dir() else package
    canonical = "http://cts.nlm.nih.gov/fhir/ValueSet/" + oid
    index = directory / ".index.json"
    if not index.exists():
        path = directory / f"ValueSet-{oid}.json"
    else:
        entries = [row for row in json.loads(index.read_bytes())["files"]
                   if row.get("resourceType") == "ValueSet" and row.get("url") == canonical]
        if not entries:
            raise ValueError(f"Missing {canonical} in {directory}")
        if len(entries) > 1 and not all(
            len(row["version"]) == 8 and row["version"].isdigit() for row in entries
        ):
            raise ValueError(f"Ambiguous business versions for {canonical}")
        path = directory / max(entries, key=lambda row: row.get("version", ""))["filename"]
    if json.loads(path.read_bytes()).get("url") != canonical:
        raise ValueError(f"Wrong ValueSet in {path}")
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("prototype", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--samples", type=int, default=10)
    parser.add_argument("--port", type=int, default=19937)
    sources = parser.add_mutually_exclusive_group(required=True)
    sources.add_argument("--vsac-receipt", type=Path, help="Current NLM API adapter package receipt")
    sources.add_argument("--package", type=Path, help="Explicit package directory, including historical snapshots")
    args = parser.parse_args()
    if args.vsac_receipt:
        source = json.loads(args.vsac_receipt.read_bytes())["resource"]["path"]
        package = args.vsac_receipt.parent / source
    else:
        package = args.package
    args.output = args.output.resolve()
    args.output.mkdir(parents=True)
    rxnorm = EDITION.parent / "rxnorm-03022026-disp.db"
    cases = (
        ("loinc", "2.16.840.1.113762.1.4.1267.17", EDITION, 14_000, "hemoglobin"),
        ("rxnorm", "2.16.840.1.113883.3.88.12.80.16", rxnorm, 24_000, "aspirin"),
    )
    result = {}
    reference = {}
    for arm, binary in (("before", args.before), ("prototype", args.prototype)):
        result[arm] = {"binary_sha256": sha256(binary), "cases": {}}
        for case, oid, edition, offset, term in cases:
            directory = args.output / arm / case
            directory.mkdir(parents=True)
            tmp = directory / "tmp"
            tmp.mkdir()
            resource = selected_valueset(package, oid).resolve()
            resource_value = json.loads(resource.read_bytes())
            canonical = resource_value["url"]
            path = directory / "manifest.json"
            resources = [str(resource)]
            if case == "loinc":
                resources.append(
                    edition_fixture(resource_value, directory / "edition-fixture.json")
                )
            path.write_text(
                json.dumps(
                    {
                        "listen": f"127.0.0.1:{args.port}",
                        "session_db": str(directory / "session.sqlite"),
                        "editions": [str(edition)]
                        + (
                            [str(edition.parent / "loinc-2.82.db")]
                            if case == "loinc"
                            else []
                        ),
                        "default_code_system_versions": (
                            {"http://loinc.org": "2.83"} if case == "loinc" else {}
                        ),
                        "resources": resources,
                        "workers": 2,
                    }
                )
            )
            cells = {
                "deep": {"offset": offset, "count": 20},
                "first": {"count": 100},
                "filtered": {"filter": term, "count": 20},
            }
            with (directory / "server.log").open("w") as log:
                process = subprocess.Popen(
                    [str(binary.resolve()), "--manifest", str(path)],
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    env={**os.environ, "TMPDIR": str(tmp)},
                )
                try:
                    wait_ready(process, f"http://127.0.0.1:{args.port}/r4/")
                    conn = HTTPConnection("127.0.0.1", args.port, timeout=30)
                    metrics = {}
                    for label, parameters in cells.items():
                        dims = urlencode({"url": canonical, **parameters})
                        latencies = []
                        for sample in range(args.samples):
                            start = time.perf_counter()
                            conn.request("GET", f"/r4/ValueSet/$expand?{dims}")
                            response = conn.getresponse()
                            raw = response.read()
                            latencies.append((time.perf_counter() - start) * 1000)
                            assert response.status == 200, (case, label, raw[:1000])
                            body = json.loads(raw)
                            exp = body["expansion"]
                            assert len(exp["contains"]) > 0
                            exp.pop("identifier", None)
                            exp.pop("timestamp", None)
                            checksum = hashlib.sha256(
                                json.dumps(body, sort_keys=True).encode()
                            ).hexdigest()
                            identity = {
                                "total": exp["total"],
                                "offset": exp.get("offset", 0),
                                "rows": len(exp["contains"]),
                                "normalized_response": checksum,
                            }
                            assert identity == reference.setdefault(
                                (case, label), identity
                            ), (arm, case, label, identity, reference[case, label])
                            if sample == 0:
                                (directory / f"{label}.json").write_bytes(raw)
                        metrics[label] = {
                            **identity,
                            "first_ms": latencies[0],
                            "warm_ms": ranks(latencies[1:]),
                            "all_ms": latencies,
                        }
                    controls = (
                        control(conn, canonical, resource_value)
                        if case == "loinc"
                        else {}
                    )
                    assert controls == reference.setdefault(
                        (case, "controls"), controls
                    )
                    conn.close()
                    result[arm]["cases"][case] = {
                        "value_set": canonical,
                        "value_set_version": resource_value["version"],
                        "value_set_sha256": sha256(resource),
                        "edition": str(edition),
                        "edition_sha256": sha256(edition),
                        "metrics": metrics,
                        "controls": controls,
                        "after": snapshot(process.pid),
                    }
                finally:
                    process.terminate()
                    process.wait(timeout=10)
    (args.output / "report.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
