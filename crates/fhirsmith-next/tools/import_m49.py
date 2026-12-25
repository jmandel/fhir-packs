#!/usr/bin/env python3
"""Export the pinned FHIRsmith M49 table as a generic FHIR CodeSystem."""

import argparse
import ast
import hashlib
import json
from pathlib import Path

PIN = "85b822f2e3d3d1fea5d12f387bc0e905552e348b5104776b6675410e4b1f8d69"


def data_rows(raw):
    table = raw.decode().split("const data = ", 1)[1].split(";", 1)[0]
    return ast.literal_eval(
        "\n".join(
            line for line in table.splitlines() if not line.strip().startswith("//")
        )
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="the pinned tx/cs/cs-areacode.js")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    raw = args.source.read_bytes()
    if hashlib.sha256(raw).hexdigest() != PIN:
        parser.error(f"Unexpected M49 source hash for {args.source}")
    rows = data_rows(raw)
    concepts = [
        {
            "code": code,
            "display": f"{display} ({abbreviation})" if abbreviation else display,
            "property": [{"code": "class", "valueCode": category}],
        }
        for code, display, abbreviation, category in rows
    ]
    resource = {
        "resourceType": "CodeSystem",
        "id": "areas",
        "url": "http://unstats.un.org/unsd/methods/m49/m49.htm",
        "name": "RegionCodes",
        "title": "Region Codes",
        "description": "International area/region Codes",
        "status": "active",
        "content": "complete",
        "caseSensitive": True,
        "property": [{"code": "class", "type": "code"}],
        "filter": [{"code": "class", "operator": ["="], "value": "country or region"}],
        "concept": concepts,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(
        json.dumps(resource, ensure_ascii=False, separators=(",", ":")) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
