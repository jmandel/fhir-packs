"""Rebuild the pinned BCP 47 validation display translations."""
import argparse
import csv
import hashlib
import io
import json
from pathlib import Path

SOURCE_HASHES = {
    "languages": "e2399dbca8d40d36ea1f1545053054a44cf06f6ad3a15cae91934edabb12eba4",
    "regions": "5b6ebd8de32dda7ea2912007ff5b2702c64e65dfe7060714b14c9daad42423a0",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_dir", type=Path, help="FHIRsmith tx/data directory")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    tables = {}
    for name, expected in SOURCE_HASHES.items():
        path = args.source_dir / f"{name}.csv"
        raw = path.read_bytes()
        if hashlib.sha256(raw).hexdigest() != expected:
            parser.error(f"Unexpected source digest for {path}")
        table = {}
        for row in csv.DictReader(io.StringIO(raw.decode("utf-8-sig").strip())):
            code = row.pop("code").strip()
            row.pop("en")
            table[code] = {("ja" if lang == "jp" else lang): term.strip()
                           for lang, term in row.items() if term and term.strip()}
        tables[name] = table
    args.output.write_text(json.dumps(tables, ensure_ascii=False, sort_keys=True, indent=2) + "\n",
                           encoding="utf-8")


if __name__ == "__main__":
    main()
