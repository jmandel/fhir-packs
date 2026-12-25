#!/usr/bin/env python3
"""Generate compact finite-country and area rows from the pinned BSD providers."""

import argparse
import hashlib
import json
from pathlib import Path

import import_iso3166 as country
import import_m49 as area


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("country", type=Path)
    parser.add_argument("area", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    tables = []
    for path, expected, read in [
        (args.country, country.SOURCE_SHA256, country.data_rows),
        (args.area, area.PIN, area.data_rows),
    ]:
        raw = path.read_bytes()
        if hashlib.sha256(raw).hexdigest() != expected:
            parser.error(f"Provider source hash does not match: {path}")
        rows = read(raw)
        code_column = 1 if read == country.data_rows else 0
        codes = [r[code_column] for r in rows]
        if len(codes) != len(set(codes)):
            parser.error(f"Provider table contains duplicate codes: {path}")
        tables.append(rows)
    args.output.write_text(
        json.dumps(tables, ensure_ascii=False, separators=(",", ":")) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
