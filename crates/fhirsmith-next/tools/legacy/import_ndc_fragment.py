"""Build a FHIR CodeSystem fragment from package codes in an installed NDC database."""
import argparse
import json
import sqlite3
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("codes", nargs="+")
    args = parser.parse_args()
    with sqlite3.connect(args.database.resolve().as_uri() + "?mode=ro", uri=True) as db:
        version, = db.execute("SELECT Version FROM NDCVersion").fetchone()
        concepts = []
        for code in dict.fromkeys(args.codes):
            row = db.execute("""
                SELECT p.TradeName, p.Suffix, pkg.Description, pkg.Active
                FROM NDCPackages pkg JOIN NDCProducts p ON p.NDCKey=pkg.ProductKey
                WHERE pkg.Code=?
            """, (code,)).fetchone()
            if row is None:
                parser.error(f"Unknown package code {code}")
            trade, suffix, description, active = row
            name = " ".join(t for t in (trade, suffix) if t)
            name += (", " + description if description else "") + " (package)"
            concepts.append({"code": code, "display": " ".join(name.split()),
                             "property": [{"code": "inactive", "valueBoolean": not bool(active)}]})
    result = {"resourceType": "CodeSystem", "id": "ndc-package-fragment", "status": "active",
              "url": "http://hl7.org/fhir/sid/ndc", "version": version, "content": "fragment",
              "name": "NDCPackageFragment", "concept": concepts}
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
