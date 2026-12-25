#!/usr/bin/env python3
"""Cross-operation HTTP checks for the configured procedural and SQLite providers."""

import argparse
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

UCUM = "http://unitsofmeasure.org"
BCP47 = "urn:ietf:bcp:47"
MIME = "urn:ietf:bcp:13"
URI = "urn:ietf:rfc:3986"
ICF = "http://hl7.org/fhir/sid/icf"
LOINC = "http://loinc.org"
SCT = "http://snomed.info/sct"
PROPERTY = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property"

# Expected lookup values come from the installed registries, UCUM dimensions,
# the ICF Body Functions qualifier scale, and the named edition's concept data.
CASES = (
    (UCUM, "mL", "canonical", "valueString", "m3"),
    (BCP47, "sr-Latn-RS", "script", "valueCode", "Latn"),
    (MIME, "text/plain; charset=utf-8", "registered", "valueBoolean", True),
    (URI, "urn:example:boundary", None, None, None),
    (ICF, "b280.2", "extent", "valueCode", "q1-2"),
    (LOINC, "72287-6", "STATUS", "valueString", "ACTIVE"),
    (SCT, "404684003", None, None, None),
)
INVALID = (
    (UCUM, "mg/dL{unterminated"),
    (BCP47, "en-1901"),  # Registry variant only has a German prefix.
    (MIME, "text/plain; charset"),
    (ICF, "b280+2"),  # Only an environmental factor takes a facilitator.
)


def part(name, kind, value):
    return {"name": name, kind: value}


def parameters(fields):
    return {"resourceType": "Parameters", "parameter": fields}


def values(body, name, kind):
    return [
        p[kind] for p in body.get("parameter", []) if p["name"] == name and kind in p
    ]


def lookup_projection(body):
    return {
        code: child
        for p in body["parameter"]
        if p["name"] == "property"
        for code in values({"parameter": p["part"]}, "code", "valueCode")
        for child in p["part"]
        if child["name"] == "value"
    }


def expansion_properties(row, r5):
    if r5:
        return row.get("property", [])
    return [
        {
            key if item["url"] == "value" else item["url"]: value
            for item in extension["extension"]
            for key, value in item.items()
            if key.startswith("value")
        }
        for extension in row.get("extension", [])
        if extension["url"] == PROPERTY
    ]


def run(base, r5, out):
    transcript = {}

    def call(label, route, fields, status=200):
        data = json.dumps(parameters(fields)).encode()
        request = Request(
            base + "/" + route, data, {"Content-Type": "application/fhir+json"}
        )
        try:
            result = urlopen(request, timeout=30)
        except HTTPError as error:
            result = error
        with result:
            body = json.load(result)
            transcript[label] = {
                "request": parameters(fields),
                "status": result.status,
                "body": body,
            }
            assert result.status == status, (label, result.status, body)
            return body

    def coding(system, code, lookup=False):
        fields = [part("system", "valueUri", system), part("code", "valueCode", code)]
        if system == ICF:
            fields.append(
                part("version" if lookup else "systemVersion", "valueString", "2001a")
            )
        return fields

    for system, code, prop, kind, wanted in CASES:
        fields = coding(system, code, lookup=True)
        if prop:
            fields.append(part("property", "valueCode", prop))
        lookup = call("lookup " + code, "CodeSystem/$lookup", fields)
        assert values(lookup, "code", "valueCode") == [code], lookup
        if prop:
            assert lookup_projection(lookup)[prop][kind] == wanted, lookup

    for code, canonical in (("/100.g", "g"), ("/(100.g)", "g-1")):
        fields = [*coding(UCUM, code), part("property", "valueCode", "canonical")]
        lookup = call("lookup " + code, "CodeSystem/$lookup", fields)
        assert (
            lookup_projection(lookup)["canonical"]["valueString"] == canonical
        ), lookup
    equivalent = call(
        "UCUM leading division",
        "CodeSystem/$subsumes",
        [
            part("system", "valueUri", UCUM),
            part("codeA", "valueCode", "/100.g"),
            part("codeB", "valueCode", "g/100"),
        ],
    )
    assert values(equivalent, "outcome", "valueCode") == ["equivalent"], equivalent

    for code, property_code, code_value, display in (
        (
            "de-1901",
            "variant",
            "1901",
            "German (Variant=Traditional German orthography)",
        ),
        ("en-u-ca-gregory-nu-latn", "extension", "u-ca-gregory-nu-latn", "English"),
    ):
        fields = [*coding(BCP47, code), part("property", "valueCode", property_code)]
        lookup = call("lookup " + code, "CodeSystem/$lookup", fields)
        assert values(lookup, "display", "valueString") == [display], lookup
        assert (
            lookup_projection(lookup)[property_code]["valueCode"] == code_value
        ), lookup

    normalized = call(
        "mixed-case MIME",
        "CodeSystem/$validate-code",
        coding(MIME, "Text/Plain; Charset=UTF-8"),
    )
    assert values(normalized, "normalized-code", "valueCode") == [
        "text/plain; charset=utf-8"
    ]
    unspecified = call(
        "unspecified ICF qualifier",
        "CodeSystem/$lookup",
        [*coding(ICF, "b280.8", lookup=True), part("property", "valueCode", "extent")],
    )
    assert values(unspecified, "display", "valueString") == ["Sensation of pain"]
    assert lookup_projection(unspecified)["extent"]["valueCode"] == "q1-8"

    valid_codes = [(system, code) for system, code, *_ in CASES]
    all_codes = [*valid_codes, *INVALID]
    entries = [parameters(coding(system, code)) for system, code in all_codes]
    batch = call(
        "CodeSystem batch",
        "CodeSystem/$batch-validate-code",
        [part("validation", "resource", entry) for entry in entries],
    )
    assert len(values(batch, "validation", "resource")) == len(entries), batch

    for i, ((system, code), entry, response) in enumerate(
        zip(all_codes, entries, values(batch, "validation", "resource"), strict=True)
    ):
        single = call(
            "validate " + code, "CodeSystem/$validate-code", entry["parameter"]
        )
        assert response == single, (i, response, single)
        assert values(single, "result", "valueBoolean") == [i < len(CASES)], (
            code,
            single,
        )
        if i >= len(CASES):
            issues = values(single, "issues", "resource")[0]["issue"]
            assert any(
                issue["severity"] == "error" and issue["code"] == "code-invalid"
                for issue in issues
            ), (code, issues)
            diagnostic = {
                UCUM: "unterminated annotation",
                BCP47: "may only be used with 'de'",
                ICF: "only an environmental factor",
            }.get(system)
            if diagnostic:
                assert any(
                    diagnostic in issue["details"]["text"] for issue in issues
                ), (code, issues)
            call(
                "invalid lookup " + code,
                "CodeSystem/$lookup",
                coding(system, code, lookup=True),
                404,
            )

    clauses = [
        {"system": system, "concept": [{"code": code}]} for system, code in valid_codes
    ]
    clauses[-3]["version"] = "2001a"
    clauses[-2]["version"] = "2.83"
    clauses[-1]["version"] = SCT + "/900000000000207008/version/20250201"
    selection = {
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {"include": clauses},
    }
    inline = part("valueSet", "resource", selection)
    batch = call(
        "ValueSet batch",
        "ValueSet/$batch-validate-code",
        [inline, *[part("validation", "resource", entry) for entry in entries]],
    )
    for i, (entry, response) in enumerate(
        zip(entries, values(batch, "validation", "resource"), strict=True)
    ):
        single = call(
            f"ValueSet validation {i}",
            "ValueSet/$validate-code",
            [inline, *entry["parameter"]],
        )
        assert single == response, (i, single, response)
        assert values(single, "result", "valueBoolean") == [i < len(CASES)], (i, single)

    projection = {"STATUS", "canonical", "extent", "registered", "script"}
    common = [
        inline,
        part("excludeNested", "valueBoolean", True),
        *(part("property", "valueCode", prop) for prop in sorted(projection)),
    ]

    def expand(offset, count):
        return call(
            f"mixed {offset}:{count}",
            "ValueSet/$expand",
            [
                *common,
                part("offset", "valueInteger", offset),
                part("count", "valueInteger", count),
            ],
        )["expansion"]

    # Request an interior page before any other window of this ValueSet.
    direct = expand(3, 3)
    whole = expand(0, len(CASES))
    rows = whole["contains"]
    assert set((row["system"], row["code"]) for row in rows) == set(valid_codes), rows
    assert len(rows) == whole["total"] == len(CASES), rows
    for offset, count, page in [
        (3, 3, direct),
        (0, 0, expand(0, 0)),
        (2, 4, expand(2, 4)),
        (len(rows) - 1, 3, expand(len(rows) - 1, 3)),
        (len(rows) + 2, 3, expand(len(rows) + 2, 3)),
    ]:
        assert page["total"] == len(rows), page
        assert page.get("contains", []) == rows[offset : offset + count], page
    expected = {
        (system, code): (prop, kind, wanted)
        for system, code, prop, kind, wanted in CASES
        if prop in projection
    }
    projected = []
    for row in rows:
        key = row["system"], row["code"]
        properties = expansion_properties(row, r5)
        if key in expected:
            prop, kind, wanted = expected[key]
            assert any(
                p.get("code") == prop and p.get(kind) == wanted for p in properties
            ), (key, properties)
        projected.append([*key, row.get("display"), properties])
    if r5:
        assert not any(
            extension["url"] == PROPERTY
            for row in rows
            for extension in row.get("extension", [])
        ), rows
        assert {p["code"] for p in whole.get("property", [])} >= projection, whole
    else:
        assert all("property" not in row for row in rows), rows

    unbounded = {
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {"include": [{"system": URI}]},
    }
    rejected = call(
        "URI enumeration",
        "ValueSet/$expand",
        [part("valueSet", "resource", unbounded), part("count", "valueInteger", 1)],
        422,
    )
    assert any(
        issue.get("code") == "not-supported" for issue in rejected["issue"]
    ), rejected
    if out:
        out.write_text(json.dumps(transcript, ensure_ascii=False, indent=2) + "\n")
    return projected


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--r4", required=True, help="R4 base URL including /r4")
    parser.add_argument("--r5", help="Optional matching R5 base URL including /r5")
    parser.add_argument(
        "--out", type=Path, help="Output directory for raw requests and responses"
    )
    args = parser.parse_args()
    if args.out:
        args.out.mkdir(parents=True, exist_ok=False)
    r4 = run(args.r4.rstrip("/"), False, args.out / "r4.json" if args.out else None)
    if args.r5:
        r5 = run(args.r5.rstrip("/"), True, args.out / "r5.json" if args.out else None)
        assert r4 == r5, (r4, r5)
    print("Procedural lookup, validation, batch and mixed SQLite page checks passed")
