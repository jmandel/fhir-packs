#!/usr/bin/env python3
"""Capture a diverse corpus of live FHIR terminology server outputs across R3/R4/R5
(in BOTH JSON and XML) and validate them in batch with the official HL7 FHIR
Validator (`validator_cli.jar -version <3.0|4.0|5.0> -tx n/a`).

Usage:
    python3 tools/schema_validate_outputs.py \\
        --rust-url http://127.0.0.1:18511 \\
        --validator "$FHIRSMITH_VALIDATOR_JAR" \\
        --work-dir /tmp/schema-val-run \\
        --report-json /tmp/schema-val-run/report.json \\
        --report-md /tmp/schema-val-run/report.md
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Any

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness import paths
from tx_harness.fhir_diff import parse_validator_outcomes

FHIR_VERSION_FLAG = {
    "r3": "3.0",
    "r4": "4.0",
    "r5": "5.0",
}

ADMIN_GENDER_CS = "http://hl7.org/fhir/administrative-gender"
ADMIN_GENDER_VS = "http://hl7.org/fhir/ValueSet/administrative-gender"
OBS_STATUS_VS = "http://hl7.org/fhir/ValueSet/observation-status"
UCUM_CS = "http://unitsofmeasure.org"
UCUM_COMMON_VS = "http://hl7.org/fhir/ValueSet/ucum-common"
ACT_CODE_CS = "http://terminology.hl7.org/CodeSystem/v3-ActCode"
ACT_CODE_VS = "http://terminology.hl7.org/ValueSet/v3-ActCode"
SCT = "http://snomed.info/sct"
LOINC = "http://loinc.org"
BCP47 = "urn:ietf:bcp:47"


def p_uri(name: str, val: str) -> dict[str, Any]:
    return {"name": name, "valueUri": val}


def p_code(name: str, val: str) -> dict[str, Any]:
    return {"name": name, "valueCode": val}


def p_str(name: str, val: str) -> dict[str, Any]:
    return {"name": name, "valueString": val}


def p_bool(name: str, val: bool) -> dict[str, Any]:
    return {"name": name, "valueBoolean": val}


def p_int(name: str, val: int) -> dict[str, Any]:
    return {"name": name, "valueInteger": val}


def p_res(name: str, res: dict[str, Any]) -> dict[str, Any]:
    return {"name": name, "resource": res}


def params_doc(items: list[dict[str, Any]]) -> dict[str, Any]:
    return {"resourceType": "Parameters", "parameter": items}


def inline_hier_cs() -> dict[str, Any]:
    return {
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/schema-hier",
        "version": "1.0.0",
        "name": "SchemaHierCS",
        "status": "active",
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "property": [
            {
                "code": "inactive",
                "uri": "http://hl7.org/fhir/concept-properties#inactive",
                "type": "boolean",
            },
            {
                "code": "notSelectable",
                "uri": "http://hl7.org/fhir/concept-properties#notSelectable",
                "type": "boolean",
            },
            {"code": "tier", "type": "code"},
        ],
        "concept": [
            {
                "code": "ROOT",
                "display": "Root Abstract",
                "property": [{"code": "notSelectable", "valueBoolean": True}],
                "concept": [
                    {
                        "code": "A1",
                        "display": "Alpha One",
                        "designation": [
                            {"language": "de", "value": "Alpha Eins"},
                            {"language": "fr", "value": "Alpha Un"},
                        ],
                        "property": [{"code": "tier", "valueCode": "gold"}],
                    },
                    {
                        "code": "A2",
                        "display": "Alpha Two Retired",
                        "property": [
                            {"code": "inactive", "valueBoolean": True},
                            {"code": "tier", "valueCode": "silver"},
                        ],
                    },
                ],
            }
        ],
    }


def inline_concept_map(release: str) -> dict[str, Any]:
    target: dict[str, Any] = {"code": "A1", "display": "Alpha One"}
    if release == "r5":
        target["relationship"] = "equivalent"
    else:
        target["equivalence"] = "equivalent"
    return {
        "resourceType": "ConceptMap",
        "url": "http://example.org/fhir/ConceptMap/schema-cm",
        "version": "1.0.0",
        "name": "SchemaCM",
        "status": "active",
        "group": [
            {
                "source": ADMIN_GENDER_CS,
                "target": "http://example.org/fhir/CodeSystem/schema-hier",
                "element": [{"code": "male", "display": "Male", "target": [target]}],
            }
        ],
    }


@dataclass
class ProbeCase:
    case_id: str
    category: str
    expected_resource_type: str
    method: str
    path: str
    json_body: dict[str, Any] | None = None
    raw_body: str | None = None
    content_type: str | None = None
    expect_error_status: bool = False


@dataclass
class CapturedArtifact:
    case_id: str
    category: str
    release: str
    fmt: str  # "json" | "xml"
    server: str  # "rust" | "js"
    status: int
    content_type: str
    file_path: Path
    expected_resource_type: str
    error: str | None = None


def http_send(
    url: str,
    method: str,
    headers: dict[str, str],
    body_bytes: bytes | None,
    timeout: float = 30.0,
) -> tuple[int, str, bytes]:
    req = urllib.request.Request(url, data=body_bytes, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, resp.headers.get("Content-Type", ""), resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Content-Type", ""), e.read()


def probe_release_live(base_url: str, release: str) -> bool:
    url = f"{base_url.rstrip('/')}/{release}/metadata"
    try:
        status, _, _ = http_send(url, "GET", {"Accept": "application/fhir+json"}, None, timeout=10.0)
        return status == 200
    except Exception:
        return False


def probe_system_loaded(base_url: str, release: str, system: str, code: str) -> bool:
    url = f"{base_url.rstrip('/')}/{release}/CodeSystem/$lookup?system={urllib.parse.quote(system, safe='')}&code={urllib.parse.quote(code, safe='')}"
    try:
        status, _, _ = http_send(url, "GET", {"Accept": "application/fhir+json"}, None, timeout=15.0)
        return status == 200
    except Exception:
        return False


def discover_resource_id(base_url: str, release: str, resource_type: str, canonical_url: str) -> str | None:
    url = f"{base_url.rstrip('/')}/{release}/{resource_type}?url={urllib.parse.quote(canonical_url, safe='')}"
    try:
        status, _, body = http_send(url, "GET", {"Accept": "application/fhir+json"}, None, timeout=15.0)
        if status != 200:
            return None
        doc = json.loads(body.decode("utf-8"))
        for entry in doc.get("entry") or []:
            res = entry.get("resource") or {}
            if res.get("resourceType") == resource_type and res.get("id"):
                return str(res["id"])
    except Exception:
        return None
    return None


def build_probe_cases(base_url: str, release: str) -> list[ProbeCase]:
    hier_cs = inline_hier_cs()
    cm = inline_concept_map(release)
    has_sct = probe_system_loaded(base_url, release, SCT, "73211009")
    has_loinc = probe_system_loaded(base_url, release, LOINC, "29463-7")
    cs_id = discover_resource_id(base_url, release, "CodeSystem", ADMIN_GENDER_CS)
    vs_id = discover_resource_id(base_url, release, "ValueSet", ADMIN_GENDER_VS)
    vcl_url = "http://fhir.org/VCL?v1=" + urllib.parse.quote(
        f"({ADMIN_GENDER_CS})(male;female)", safe=""
    )

    inline_vs = {
        "resourceType": "ValueSet",
        "url": "http://example.org/fhir/ValueSet/schema-hier-vs",
        "version": "1.0.0",
        "name": "SchemaHierVS",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/fhir/CodeSystem/schema-hier"}]
        },
    }

    cases: list[ProbeCase] = [
        # 1. CapabilityStatement & TerminologyCapabilities
        ProbeCase("cap-metadata", "CapabilityStatement", "CapabilityStatement", "GET", "/metadata"),
        ProbeCase(
            "tc-metadata",
            "TerminologyCapabilities",
            "TerminologyCapabilities",
            "GET",
            "/metadata?mode=terminology",
        ),
        # 2. CodeSystem/$lookup -> Parameters
        ProbeCase(
            "lookup-gender",
            "Parameters/$lookup",
            "Parameters",
            "POST",
            "/CodeSystem/$lookup",
            json_body=params_doc([p_uri("system", ADMIN_GENDER_CS), p_code("code", "male")]),
        ),
        ProbeCase(
            "lookup-ucum",
            "Parameters/$lookup",
            "Parameters",
            "GET",
            f"/CodeSystem/$lookup?system={urllib.parse.quote(UCUM_CS, safe='')}&code=kg/m2",
        ),
        ProbeCase(
            "lookup-bcp47",
            "Parameters/$lookup",
            "Parameters",
            "POST",
            "/CodeSystem/$lookup",
            json_body=params_doc([p_uri("system", BCP47), p_code("code", "en-US")]),
        ),
        ProbeCase(
            "lookup-actcode",
            "Parameters/$lookup",
            "Parameters",
            "POST",
            "/CodeSystem/$lookup",
            json_body=params_doc(
                [
                    p_uri("system", ACT_CODE_CS),
                    p_code("code", "AMB"),
                    p_code("property", "display"),
                    p_code("property", "parent"),
                ]
            ),
        ),
        # 3. $validate-code -> Parameters (valid, invalid, display mismatch, CodeableConcept)
        ProbeCase(
            "cs-validate-valid",
            "Parameters/$validate-code",
            "Parameters",
            "POST",
            "/CodeSystem/$validate-code",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_CS),
                    p_code("code", "female"),
                    p_str("display", "Female"),
                ]
            ),
        ),
        ProbeCase(
            "cs-validate-wrong-display",
            "Parameters/$validate-code",
            "Parameters",
            "POST",
            "/CodeSystem/$validate-code",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_CS),
                    p_code("code", "female"),
                    p_str("display", "Wrong Display"),
                    p_bool("lenient-display-validation", False),
                ]
            ),
        ),
        ProbeCase(
            "vs-validate-valid",
            "Parameters/$validate-code",
            "Parameters",
            "POST",
            "/ValueSet/$validate-code",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_VS),
                    p_uri("system", ADMIN_GENDER_CS),
                    p_code("code", "male"),
                ]
            ),
        ),
        ProbeCase(
            "vs-validate-invalid",
            "Parameters/$validate-code",
            "Parameters",
            "POST",
            "/ValueSet/$validate-code",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_VS),
                    p_uri("system", ADMIN_GENDER_CS),
                    p_code("code", "not-a-code"),
                ]
            ),
        ),
        ProbeCase(
            "vs-validate-codeableconcept",
            "Parameters/$validate-code",
            "Parameters",
            "POST",
            "/ValueSet/$validate-code",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_VS),
                    {
                        "name": "codeableConcept",
                        "valueCodeableConcept": {
                            "coding": [
                                {"system": ADMIN_GENDER_CS, "code": "male", "display": "Male"},
                                {"system": ADMIN_GENDER_CS, "code": "other", "display": "Other"},
                            ]
                        },
                    },
                ]
            ),
        ),
        # 4. $subsumes -> Parameters
        ProbeCase(
            "subsumes-actcode",
            "Parameters/$subsumes",
            "Parameters",
            "POST",
            "/CodeSystem/$subsumes",
            json_body=params_doc(
                [
                    p_uri("system", ACT_CODE_CS),
                    p_code("codeA", "_ActEncounterCode"),
                    p_code("codeB", "AMB"),
                ]
            ),
        ),
        # 5. $translate -> Parameters
        ProbeCase(
            "translate-inline-match",
            "Parameters/$translate",
            "Parameters",
            "POST",
            "/ConceptMap/$translate",
            json_body=params_doc(
                [
                    p_res("tx-resource", cm),
                    p_uri("url", "http://example.org/fhir/ConceptMap/schema-cm"),
                    p_uri("system", ADMIN_GENDER_CS),
                    p_code("code", "male"),
                ]
            ),
        ),
        ProbeCase(
            "translate-inline-nomatch",
            "Parameters/$translate",
            "Parameters",
            "POST",
            "/ConceptMap/$translate",
            json_body=params_doc(
                [
                    p_res("tx-resource", cm),
                    p_uri("url", "http://example.org/fhir/ConceptMap/schema-cm"),
                    p_uri("system", ADMIN_GENDER_CS),
                    p_code("code", "female"),
                ]
            ),
        ),
        # 6. $batch-validate-code -> Parameters
        ProbeCase(
            "batch-validate-vs",
            "Parameters/$batch-validate-code",
            "Parameters",
            "POST",
            "/ValueSet/$batch-validate-code",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_VS),
                    p_res(
                        "validation",
                        params_doc([p_uri("system", ADMIN_GENDER_CS), p_code("code", "male")]),
                    ),
                    p_res(
                        "validation",
                        params_doc([p_uri("system", ADMIN_GENDER_CS), p_code("code", "bogus")]),
                    ),
                    p_res(
                        "validation",
                        params_doc(
                            [
                                p_uri("url", "http://example.org/fhir/ValueSet/missing"),
                                p_uri("system", ADMIN_GENDER_CS),
                                p_code("code", "male"),
                            ]
                        ),
                    ),
                ]
            ),
        ),
        ProbeCase(
            "batch-validate-cs",
            "Parameters/$batch-validate-code",
            "Parameters",
            "POST",
            "/CodeSystem/$batch-validate-code",
            json_body=params_doc(
                [
                    p_res(
                        "validation",
                        params_doc([p_uri("url", ADMIN_GENDER_CS), p_code("code", "male")]),
                    ),
                    p_res(
                        "validation",
                        params_doc([p_uri("url", UCUM_CS), p_code("code", "mg")]),
                    ),
                ]
            ),
        ),
        # 7. ValueSet/$expand -> ValueSet
        ProbeCase(
            "expand-gender",
            "ValueSet/$expand",
            "ValueSet",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc(
                [p_uri("url", ADMIN_GENDER_VS), p_bool("includeDesignations", True)]
            ),
        ),
        ProbeCase(
            "expand-gender-with-def",
            "ValueSet/$expand",
            "ValueSet",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc(
                [
                    p_uri("url", ADMIN_GENDER_VS),
                    p_bool("includeDefinition", True),
                    p_bool("includeDesignations", True),
                ]
            ),
        ),
        ProbeCase(
            "expand-obs-filter",
            "ValueSet/$expand",
            "ValueSet",
            "GET",
            f"/ValueSet/$expand?url={urllib.parse.quote(OBS_STATUS_VS, safe='')}&filter=fin",
        ),
        ProbeCase(
            "expand-ucum-paged",
            "ValueSet/$expand",
            "ValueSet",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc(
                [p_uri("url", UCUM_COMMON_VS), p_int("offset", 2), p_int("count", 5)]
            ),
        ),
        ProbeCase(
            "expand-actcode",
            "ValueSet/$expand",
            "ValueSet",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc(
                [p_uri("url", ACT_CODE_VS), p_int("count", 15), p_bool("activeOnly", True)]
            ),
        ),
        ProbeCase(
            "expand-inline-props-def",
            "ValueSet/$expand",
            "ValueSet",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc(
                [
                    p_res("tx-resource", hier_cs),
                    p_res("valueSet", inline_vs),
                    p_bool("includeDefinition", True),
                    p_bool("includeDesignations", True),
                    p_code("property", "*"),
                ]
            ),
        ),
        ProbeCase(
            "expand-vcl",
            "ValueSet/$expand",
            "ValueSet",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc([p_uri("url", vcl_url)]),
        ),
        # 8. Bundle from search (GET & POST _search) + CodeSystem/ValueSet direct read
        ProbeCase(
            "search-cs-by-url",
            "Bundle/search",
            "Bundle",
            "GET",
            f"/CodeSystem?url={urllib.parse.quote(ADMIN_GENDER_CS, safe='')}",
        ),
        ProbeCase(
            "search-vs-by-url",
            "Bundle/search",
            "Bundle",
            "GET",
            f"/ValueSet?url={urllib.parse.quote(ADMIN_GENDER_VS, safe='')}",
        ),
        ProbeCase(
            "search-cs-paged",
            "Bundle/search",
            "Bundle",
            "GET",
            "/CodeSystem?_count=5&_elements=url,version,name,status",
        ),
        ProbeCase(
            "search-cs-paged-with-content",
            "Bundle/search",
            "Bundle",
            "GET",
            "/CodeSystem?_count=5&_elements=url,version,name,status,content",
        ),
        ProbeCase(
            "search-vs-post-form",
            "Bundle/search",
            "Bundle",
            "POST",
            "/ValueSet/_search",
            raw_body=f"url={urllib.parse.quote(ADMIN_GENDER_VS, safe='')}",
            content_type="application/x-www-form-urlencoded",
        ),
        # 9. OperationOutcome from errors
        ProbeCase(
            "error-404-read",
            "OperationOutcome/error",
            "OperationOutcome",
            "GET",
            "/CodeSystem/does-not-exist-t259",
            expect_error_status=True,
        ),
        ProbeCase(
            "error-lookup-unknown-code",
            "OperationOutcome/error",
            "OperationOutcome",
            "POST",
            "/CodeSystem/$lookup",
            json_body=params_doc([p_uri("system", ADMIN_GENDER_CS), p_code("code", "no-such")]),
            expect_error_status=True,
        ),
        ProbeCase(
            "error-malformed-json",
            "OperationOutcome/error",
            "OperationOutcome",
            "POST",
            "/ValueSet/$expand",
            raw_body="{not-valid-json",
            content_type="application/fhir+json",
            expect_error_status=True,
        ),
        ProbeCase(
            "error-missing-params",
            "OperationOutcome/error",
            "OperationOutcome",
            "POST",
            "/CodeSystem/$lookup",
            json_body=params_doc([]),
            expect_error_status=True,
        ),
        ProbeCase(
            "error-unknown-vs",
            "OperationOutcome/error",
            "OperationOutcome",
            "POST",
            "/ValueSet/$expand",
            json_body=params_doc([p_uri("url", "http://example.org/fhir/ValueSet/unknown-t259")]),
            expect_error_status=True,
        ),
        ProbeCase(
            "error-405-get-batch",
            "OperationOutcome/error",
            "OperationOutcome",
            "GET",
            "/ValueSet/$batch-validate-code",
            expect_error_status=True,
        ),
    ]

    if cs_id:
        cases.append(
            ProbeCase("read-cs-gender", "CodeSystem/read", "CodeSystem", "GET", f"/CodeSystem/{cs_id}")
        )
    if vs_id:
        cases.append(
            ProbeCase("read-vs-gender", "ValueSet/read", "ValueSet", "GET", f"/ValueSet/{vs_id}")
        )

    if has_sct:
        cases.extend(
            [
                ProbeCase(
                    "lookup-sct",
                    "Parameters/$lookup",
                    "Parameters",
                    "POST",
                    "/CodeSystem/$lookup",
                    json_body=params_doc([p_uri("system", SCT), p_code("code", "73211009")]),
                ),
                ProbeCase(
                    "subsumes-sct",
                    "Parameters/$subsumes",
                    "Parameters",
                    "POST",
                    "/CodeSystem/$subsumes",
                    json_body=params_doc(
                        [
                            p_uri("system", SCT),
                            p_code("codeA", "73211009"),
                            p_code("codeB", "44054006"),
                        ]
                    ),
                ),
                ProbeCase(
                    "expand-sct-ecl",
                    "ValueSet/$expand",
                    "ValueSet",
                    "POST",
                    "/ValueSet/$expand",
                    json_body=params_doc(
                        [
                            p_res(
                                "valueSet",
                                {
                                    "resourceType": "ValueSet",
                                    "url": "http://example.org/fhir/ValueSet/schema-sct-ecl",
                                    "status": "active",
                                    "compose": {
                                        "include": [
                                            {
                                                "system": SCT,
                                                "filter": [
                                                    {
                                                        "property": "constraint",
                                                        "op": "=",
                                                        "value": "<< 44054006",
                                                    }
                                                ],
                                            }
                                        ]
                                    },
                                },
                            ),
                            p_int("count", 10),
                            p_bool("includeDesignations", True),
                            p_code("property", "inactive"),
                        ]
                    ),
                ),
            ]
        )

    if has_loinc:
        cases.extend(
            [
                ProbeCase(
                    "lookup-loinc",
                    "Parameters/$lookup",
                    "Parameters",
                    "POST",
                    "/CodeSystem/$lookup",
                    json_body=params_doc([p_uri("system", LOINC), p_code("code", "29463-7")]),
                ),
                ProbeCase(
                    "expand-loinc",
                    "ValueSet/$expand",
                    "ValueSet",
                    "POST",
                    "/ValueSet/$expand",
                    json_body=params_doc(
                        [
                            p_res(
                                "valueSet",
                                {
                                    "resourceType": "ValueSet",
                                    "url": "http://example.org/fhir/ValueSet/schema-loinc",
                                    "status": "active",
                                    "compose": {
                                        "include": [
                                            {
                                                "system": LOINC,
                                                "filter": [
                                                    {
                                                        "property": "COMPONENT",
                                                        "op": "=",
                                                        "value": "LP35925-4",
                                                    }
                                                ],
                                            }
                                        ]
                                    },
                                },
                            ),
                            p_int("count", 10),
                        ]
                    ),
                ),
            ]
        )

    return cases


def capture_closure_artifact(
    base_url: str,
    release: str,
    server: str,
    out_dir: Path,
) -> list[CapturedArtifact]:
    """Initialize a closure table, add concepts, and capture resync ConceptMap in JSON + XML."""
    artifacts: list[CapturedArtifact] = []
    rel_base = f"{base_url.rstrip('/')}/{release}"
    table = f"schema-val-{server}-{release}"

    # Init/reset
    init_body = json.dumps(params_doc([p_str("name", table), p_bool("reset", True)])).encode("utf-8")
    st, _, _ = http_send(
        f"{rel_base}/$closure",
        "POST",
        {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"},
        init_body,
    )
    if st != 200:
        return artifacts

    # Add THO hierarchy concepts (always present)
    add_body = json.dumps(
        params_doc(
            [
                p_str("name", table),
                {"name": "concept", "valueCoding": {"system": ACT_CODE_CS, "code": "_ActEncounterCode"}},
                {"name": "concept", "valueCoding": {"system": ACT_CODE_CS, "code": "IMP"}},
                {"name": "concept", "valueCoding": {"system": ACT_CODE_CS, "code": "ACUTE"}},
            ]
        )
    ).encode("utf-8")
    st, _, _ = http_send(
        f"{rel_base}/$closure",
        "POST",
        {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"},
        add_body,
    )
    if st != 200:
        return artifacts

    # Resync version=0 in both JSON and XML
    resync_body = json.dumps(params_doc([p_str("name", table), p_str("version", "0")])).encode("utf-8")
    for fmt, accept in [("json", "application/fhir+json"), ("xml", "application/fhir+xml")]:
        st, ct, raw = http_send(
            f"{rel_base}/$closure",
            "POST",
            {"Content-Type": "application/fhir+json", "Accept": accept},
            resync_body,
        )
        fpath = out_dir / f"closure-resync.{fmt}"
        fpath.write_bytes(raw)
        artifacts.append(
            CapturedArtifact(
                case_id="closure-resync",
                category="ConceptMap/$closure",
                release=release,
                fmt=fmt,
                server=server,
                status=st,
                content_type=ct,
                file_path=fpath,
                expected_resource_type="ConceptMap",
                error=None if st == 200 else f"HTTP {st}",
            )
        )
    return artifacts


def capture_corpus(
    base_url: str,
    release: str,
    server: str,
    cases: list[ProbeCase],
    capture_dir: Path,
) -> list[CapturedArtifact]:
    capture_dir.mkdir(parents=True, exist_ok=True)
    rel_base = f"{base_url.rstrip('/')}/{release}"
    artifacts: list[CapturedArtifact] = []

    for case in cases:
        for fmt, accept in [("json", "application/fhir+json"), ("xml", "application/fhir+xml")]:
            headers = {"Accept": accept}
            body_bytes: bytes | None = None
            if case.raw_body is not None:
                body_bytes = case.raw_body.encode("utf-8")
                headers["Content-Type"] = case.content_type or "application/fhir+json"
            elif case.json_body is not None:
                body_bytes = json.dumps(case.json_body).encode("utf-8")
                headers["Content-Type"] = case.content_type or "application/fhir+json"

            fpath = capture_dir / f"{case.case_id}.{fmt}"
            try:
                status, ct, raw = http_send(
                    f"{rel_base}{case.path}", case.method, headers, body_bytes
                )
                fpath.write_bytes(raw)
                err = None
                if not case.expect_error_status and status != 200:
                    err = f"unexpected HTTP {status}"
                elif case.expect_error_status and status < 400:
                    err = f"expected 4xx/5xx error, got HTTP {status}"
                artifacts.append(
                    CapturedArtifact(
                        case_id=case.case_id,
                        category=case.category,
                        release=release,
                        fmt=fmt,
                        server=server,
                        status=status,
                        content_type=ct,
                        file_path=fpath,
                        expected_resource_type=case.expected_resource_type,
                        error=err,
                    )
                )
            except Exception as exc:
                artifacts.append(
                    CapturedArtifact(
                        case_id=case.case_id,
                        category=case.category,
                        release=release,
                        fmt=fmt,
                        server=server,
                        status=0,
                        content_type="",
                        file_path=fpath,
                        expected_resource_type=case.expected_resource_type,
                        error=f"transport error: {exc}",
                    )
                )

    artifacts.extend(capture_closure_artifact(base_url, release, server, capture_dir))
    return artifacts


def run_validator_batch(
    validator_jar: Path,
    release: str,
    files: list[Path],
    out_json: Path,
    java_xmx: str = "2g",
    allow_example_urls: bool = True,
) -> dict[str, list[dict[str, Any]]]:
    """Run HL7 validator_cli.jar in one batch for `release` and map file path -> issue list."""
    if not files:
        return {}
    ver = FHIR_VERSION_FLAG[release]
    cmd = [
        "java",
        f"-Xmx{java_xmx}",
        "-jar",
        str(validator_jar),
        "-version",
        ver,
        "-tx",
        "n/a",
        "-allow-example-urls",
        "true" if allow_example_urls else "false",
        "-output",
        str(out_json),
        *[str(f) for f in files],
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if not out_json.is_file():
        raise RuntimeError(
            f"validator_cli.jar did not write {out_json} (exit={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout[-1500:]}\nSTDERR:\n{proc.stderr[-1500:]}"
        )
    fallback = os.path.abspath(str(files[0])) if len(files) == 1 else ""
    return parse_validator_outcomes(
        out_json, key_mode="abspath", single_fallback=fallback
    )


def summarize_issues(issues: list[dict[str, Any]]) -> tuple[list[dict[str, Any]], int, int]:
    errors = []
    warnings = 0
    infos = 0
    for iss in issues:
        sev = iss.get("severity", "")
        msg = (
            iss.get("details_text")
            or (iss.get("details") or {}).get("text")
            or iss.get("diagnostics")
            or ""
        )
        loc = iss.get("expression") or iss.get("location") or []
        if sev in ("error", "fatal"):
            errors.append(
                {
                    "severity": sev,
                    "code": iss.get("code", ""),
                    "location": loc,
                    "message": msg,
                }
            )
        elif sev == "warning":
            warnings += 1
        elif sev == "information":
            infos += 1
    return errors, warnings, infos


def render_markdown(report: dict[str, Any]) -> str:
    lines = [
        "# HL7 FHIR Schema / StructureDefinition Output Validation Report",
        "",
        f"- Validator: `{report['validator']}`",
        f"- Rust URL: `{report['rust_url']}`",
    ]
    if report.get("js_urls"):
        lines.append(f"- JS URLs: `{report['js_urls']}`")
    lines.append(f"- Releases validated: `{', '.join(report['releases'])}`")
    lines.append("")
    lines.append("## Summary by Server / Release / Format")
    lines.append("")
    lines.append("| Server | Release | Format | Total Files | Clean (0 errors) | With Errors | Total Errors | Warnings |")
    lines.append("|---|---|---|---:|---:|---:|---:|---:|")
    for row in report["summary_rows"]:
        lines.append(
            f"| {row['server']} | {row['release']} | {row['format']} | {row['total']} | "
            f"{row['clean']} | {row['with_errors']} | {row['total_errors']} | {row['total_warnings']} |"
        )
    lines.append("")
    lines.append("## Summary by Resource Category (Rust)")
    lines.append("")
    lines.append("| Category | Total Files | Clean | With Errors | Total Errors |")
    lines.append("|---|---:|---:|---:|---:|")
    for cat, st in sorted(report["by_category_rust"].items()):
        lines.append(
            f"| {cat} | {st['total']} | {st['clean']} | {st['with_errors']} | {st['total_errors']} |"
        )

    if report["errors"]:
        lines.append("")
        lines.append(f"## Validation Errors ({len(report['errors'])} file(s))")
        lines.append("")
        for item in report["errors"]:
            lines.append(
                f"### `{item['server']}` / `{item['release']}` / `{item['case_id']}.{item['format']}` "
                f"({item['category']}, HTTP {item['status']})"
            )
            for err in item["errors"]:
                loc = ", ".join(str(x) for x in err.get("location") or [])
                lines.append(f"- **[{err['severity']}/{err['code']}]** `{loc}`: {err['message']}")
            lines.append("")
    else:
        lines.append("")
        lines.append("## Validation Errors")
        lines.append("")
        lines.append("Zero `severity=error`/`fatal` schema violations across all validated server outputs.")
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--rust-url", required=True, help="Live Rust server base URL (e.g. http://127.0.0.1:18511)")
    ap.add_argument("--js-url", help="Optional single JS server base URL serving /r3,/r4,/r5")
    ap.add_argument("--js-r3-url", help="Optional JS server URL for /r3")
    ap.add_argument("--js-r4-url", help="Optional JS server URL for /r4")
    ap.add_argument("--js-r5-url", help="Optional JS server URL for /r5")
    ap.add_argument(
        "--validator",
        default=str(paths.validator_jar()),
        help="Path to HL7 validator_cli.jar",
    )
    ap.add_argument("--releases", default="r3,r4,r5", help="Comma-separated releases (subset of r3,r4,r5)")
    ap.add_argument("--work-dir", help="Optional scratch directory for captured JSON/XML files")
    ap.add_argument("--keep-captures", action="store_true", help="Keep captured JSON/XML files in work-dir")
    ap.add_argument("--report-json", help="Write full JSON validation report to this path")
    ap.add_argument("--report-md", help="Write Markdown validation report to this path")
    ap.add_argument("--fail-on-error", action="store_true", help="Exit non-zero if any Rust validation error occurs")
    ap.add_argument("--java-xmx", default="2g", help="JVM -Xmx heap size for validator_cli.jar")
    args = ap.parse_args()

    validator_jar = Path(args.validator)
    if not validator_jar.is_file():
        print(f"error: validator_cli.jar not found at {validator_jar}", file=sys.stderr)
        return 2

    requested_releases = [r.strip().lower() for r in args.releases.split(",") if r.strip()]
    for r in requested_releases:
        if r not in FHIR_VERSION_FLAG:
            print(f"error: unsupported release `{r}` (supported: r3, r4, r5)", file=sys.stderr)
            return 2

    js_urls: dict[str, str] = {}
    if args.js_url:
        for r in requested_releases:
            js_urls[r] = args.js_url
    if args.js_r3_url:
        js_urls["r3"] = args.js_r3_url
    if args.js_r4_url:
        js_urls["r4"] = args.js_r4_url
    if args.js_r5_url:
        js_urls["r5"] = args.js_r5_url

    owned_tmp = False
    if args.work_dir:
        work_dir = Path(args.work_dir)
        work_dir.mkdir(parents=True, exist_ok=True)
    else:
        work_dir = Path(tempfile.mkdtemp(prefix="fhirsmith-schema-val-"))
        owned_tmp = True

    try:
        active_releases = [r for r in requested_releases if probe_release_live(args.rust_url, r)]
        if not active_releases:
            print(f"error: no releases {requested_releases} responded HTTP 200 on /metadata at {args.rust_url}", file=sys.stderr)
            return 2

        all_records: list[dict[str, Any]] = []
        error_records: list[dict[str, Any]] = []
        summary_buckets: dict[tuple[str, str, str], dict[str, int]] = defaultdict(
            lambda: {"total": 0, "clean": 0, "with_errors": 0, "total_errors": 0, "total_warnings": 0}
        )
        by_category_rust: dict[str, dict[str, int]] = defaultdict(
            lambda: {"total": 0, "clean": 0, "with_errors": 0, "total_errors": 0}
        )

        for rel in active_releases:
            cases = build_probe_cases(args.rust_url, rel)
            print(
                f"[schema-validate] Capturing {len(cases)} probe cases (+ $closure) for Rust /{rel}...",
                file=sys.stderr,
            )
            artifacts = capture_corpus(
                args.rust_url, rel, "rust", cases, work_dir / f"rust-{rel}"
            )

            if rel in js_urls and probe_release_live(js_urls[rel], rel):
                js_cases = build_probe_cases(js_urls[rel], rel)
                print(
                    f"[schema-validate] Capturing {len(js_cases)} probe cases (+ $closure) for JS /{rel}...",
                    file=sys.stderr,
                )
                artifacts.extend(
                    capture_corpus(js_urls[rel], rel, "js", js_cases, work_dir / f"js-{rel}")
                )

            validatable = [a for a in artifacts if a.file_path.is_file() and a.file_path.stat().st_size > 0]
            print(
                f"[schema-validate] Running HL7 validator_cli.jar (-version {FHIR_VERSION_FLAG[rel]} -tx n/a) on {len(validatable)} files...",
                file=sys.stderr,
            )
            val_out = work_dir / f"validator-{rel}.json"
            issues_by_file = run_validator_batch(
                validator_jar,
                rel,
                [a.file_path for a in validatable],
                val_out,
                java_xmx=args.java_xmx,
            )

            for art in artifacts:
                abs_path = os.path.abspath(str(art.file_path))
                issues = issues_by_file.get(abs_path, [])
                errs, warns, infos = summarize_issues(issues)
                if art.error:
                    errs.insert(
                        0,
                        {
                            "severity": "error",
                            "code": "capture-error",
                            "location": [],
                            "message": art.error,
                        },
                    )
                if abs_path not in issues_by_file and not art.error:
                    errs.insert(
                        0,
                        {
                            "severity": "error",
                            "code": "missing-validator-outcome",
                            "location": [],
                            "message": f"Validator output did not include an OperationOutcome for {abs_path}",
                        },
                    )

                rec = {
                    "server": art.server,
                    "release": art.release,
                    "case_id": art.case_id,
                    "category": art.category,
                    "format": art.fmt,
                    "status": art.status,
                    "content_type": art.content_type,
                    "expected_resource_type": art.expected_resource_type,
                    "error_count": len(errs),
                    "warning_count": warns,
                    "info_count": infos,
                    "errors": errs,
                }
                all_records.append(rec)
                if errs:
                    error_records.append(rec)

                b = summary_buckets[(art.server, art.release, art.fmt)]
                b["total"] += 1
                b["total_errors"] += len(errs)
                b["total_warnings"] += warns
                if errs:
                    b["with_errors"] += 1
                else:
                    b["clean"] += 1

                if art.server == "rust":
                    cb = by_category_rust[art.category]
                    cb["total"] += 1
                    cb["total_errors"] += len(errs)
                    if errs:
                        cb["with_errors"] += 1
                    else:
                        cb["clean"] += 1

        summary_rows = []
        for (srv, rel, fmt), st in sorted(summary_buckets.items()):
            summary_rows.append({"server": srv, "release": rel, "format": fmt, **st})

        rust_error_files = sum(1 for r in error_records if r["server"] == "rust")
        rust_total_files = sum(1 for r in all_records if r["server"] == "rust")
        report = {
            "validator": str(validator_jar),
            "rust_url": args.rust_url,
            "js_urls": js_urls,
            "releases": active_releases,
            "rust_total_files": rust_total_files,
            "rust_clean_files": rust_total_files - rust_error_files,
            "rust_error_files": rust_error_files,
            "summary_rows": summary_rows,
            "by_category_rust": dict(by_category_rust),
            "errors": error_records,
            "records": all_records,
        }

        md = render_markdown(report)
        if args.report_json:
            Path(args.report_json).parent.mkdir(parents=True, exist_ok=True)
            Path(args.report_json).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        if args.report_md:
            Path(args.report_md).parent.mkdir(parents=True, exist_ok=True)
            Path(args.report_md).write_text(md, encoding="utf-8")

        print(md)
        if args.fail_on_error and rust_error_files > 0:
            return 1
        return 0
    finally:
        if owned_tmp and not args.keep_captures:
            shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
