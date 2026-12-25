#!/usr/bin/env python3
"""Extract currency and state rows from pinned FHIRsmith provider literals (FHIRsmith 5ae37b26), and the
withdrawn currency codes (ISO 4217 list three) cs-currency.js reports as retired."""
import argparse
import hashlib
import json
import re
from pathlib import Path

from import_iso3166 import array_body, literal_rows

SOURCES = {
    "currency": ("cs-currency.js", "3a1b292c54d8e847dead4dbca74b480101d01a3daaecf0fe0fb25706f6c2060d"),
    "states": ("cs-usstates.js", "0a3c3312312ccec2b7d39232112a3b7b542abd23fd83e2fae90907d348c8017e"),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("provider_directory", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    sections = []
    for key, (filename, digest) in SOURCES.items():
        raw = (args.provider_directory / filename).read_bytes()
        if hashlib.sha256(raw).hexdigest() != digest:
            raise ValueError(f"Unexpected digest for {filename}")
        rows = literal_rows(array_body(raw.decode(), "data"))
        if len({row[0] for row in rows}) != len(rows):
            raise ValueError(f"Duplicate codes in {filename}")
        lines = [json.dumps(row, ensure_ascii=False, separators=(",", ":")) for row in rows]
        sections.append('  "' + key + '": [\n    ' + ',\n    '.join(lines) + '\n  ]')
        if key == "currency":
            withdrawn = literal_rows(re.search(r"const withdrawn = new Set\(\[(.*?)\]\)", raw.decode()).group(1))
            if not set(withdrawn) <= {row[0] for row in rows}:
                raise ValueError("A withdrawn currency code is not in the table")
            sections.append('  "withdrawn": ' + json.dumps(withdrawn))
    args.output.write_text('{\n' + ',\n'.join(sections) + '\n}\n')


if __name__ == "__main__":
    main()
