#!/usr/bin/env python3
"""Export the pinned FHIRsmith country provider's data as a generic FHIR CodeSystem."""

import argparse
import ast
import hashlib
import io
import json
import re
import tokenize
from pathlib import Path

SOURCE_SHA256 = "aecb8b0569d7ea4d504081c53aebcb1d8da3561f3d4142c24ba335a7983de28d"
FORMER_ROWS = re.compile(
    r"^\s*\.\.\.FORMER_CODES\.map\(.*?\]\),\s*$", re.MULTILINE | re.DOTALL
)


def array_body(source, constant):
    value = source.split(f"const {constant} = [", 1)[1]
    return re.split(r"^\s*\];", value, maxsplit=1, flags=re.MULTILINE)[0]


def literal_rows(body):
    body = "\n".join(
        line for line in body.splitlines() if not line.lstrip().startswith("//")
    )
    json_words = {"true": "True", "false": "False", "null": "None"}
    tokens = tokenize.generate_tokens(io.StringIO("[" + body + "]").readline)
    return ast.literal_eval(
        tokenize.untokenize(
            (
                token.type,
                (
                    json_words.get(token.string, token.string)
                    if token.type == tokenize.NAME
                    else token.string
                ),
            )
            for token in tokens
        )
    )


def data_rows(raw):
    source = raw.decode("utf-8")
    former = [
        [
            False,
            code,
            display,
            None,
            True,
            f"Formerly used for {display}, until {until}: no longer assigned (ISO 3166-3: {iso3})",
        ]
        for code, display, until, iso3 in literal_rows(
            array_body(source, "FORMER_CODES")
        )
    ]
    data = array_body(source, "data")
    segments = FORMER_ROWS.split(data)
    if len(segments) != 2:
        raise ValueError(
            "Pinned country table does not have the expected former-code insertion"
        )
    rows = literal_rows(segments[0]) + former + literal_rows(segments[1])
    return [[*row, *([None] * (6 - len(row)))] for row in rows]


def export(raw):
    rows = data_rows(raw)
    preferred = {
        "system": "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
        "code": "preferredForLanguage",
        "display": "Preferred For Language",
    }
    concepts = []
    seen = set()
    for user_assigned, code, display, french, inactive, definition in rows:
        if code in seen:
            raise ValueError(f"Duplicate country code: {code}")
        seen.add(code)
        concept = {
            "code": code,
            "display": display,
            "designation": [{"language": "en", "use": preferred, "value": display}],
        }
        if french:
            concept["designation"].append(
                {"language": "fr", "use": preferred, "value": french}
            )
        if definition:
            concept["definition"] = definition
        properties = []
        if inactive:
            properties.append({"code": "inactive", "valueBoolean": True})
        if user_assigned:
            properties.append({"code": "user-assigned", "valueBoolean": True})
        if properties:
            concept["property"] = properties
        concepts.append(concept)
    return {
        "resourceType": "CodeSystem",
        "id": "countries",
        "url": "urn:iso:std:iso:3166",
        "version": "2018",
        "name": "CountryCodes",
        "title": "Country Codes",
        "description": "ISO Country Codes",
        "language": "en",
        "status": "active",
        "content": "complete",
        "caseSensitive": True,
        "count": len(concepts),
        "property": [
            {
                "code": "inactive",
                "uri": "http://hl7.org/fhir/concept-properties#inactive",
                "type": "boolean",
            },
            {
                "code": "user-assigned",
                "description": "ISO 3166-1 user-assigned range",
                "type": "boolean",
            },
        ],
        "filter": [
            {
                "code": "code",
                "operator": ["regex"],
                "value": "Full code regular expression",
            }
        ],
        "concept": concepts,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="the pinned tx/cs/cs-country.js")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    raw = args.source.read_bytes()
    if hashlib.sha256(raw).hexdigest() != SOURCE_SHA256:
        parser.error(f"Unexpected country provider SHA-256 for {args.source}")
    resource = export(raw)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(
        json.dumps(resource, ensure_ascii=False, separators=(",", ":")) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
