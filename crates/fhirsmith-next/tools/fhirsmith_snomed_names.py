#!/usr/bin/env python3
"""Emit a manifest whose SNOMED CT editions are named and numbered as FHIRsmith does.

    python3 tools/fhirsmith_snomed_names.py config/replay.t1.local.json > manifest-fhirsmith.json

Reads a manifest, opens each edition file it lists read-only (a `path`, or the edition
an import `receipt` names) and, for every SNOMED CT edition, sets the entry's `id`,
`name` and `lookup_name` to FHIRsmith's (docs/edition-providers.md "Edition names and ids in
the manifest"). Nothing else in the manifest changes, and no edition file is written.
Paths stay relative to the manifest's directory, so write the result beside the input.
A plain-string edition entry has no place for the names; pin it (`path` and `sha256`).

FHIRsmith's names (HealthIntersections/FHIRsmith main, fac66577):
- resource `name`: `SCT <code>` from the module table in tx/sct/editions.js, the
  edition's module being meta `edition`, else the module of its version URI;
  `SCT Unknown Edition` for a module the table does not have; `SNOMED CT Test Set` for
  an edition under http://snomed.info/xsct/ (tx/cs/cs-snomed.js SnomedServicesFactory
  name()).
- `$lookup` `name`: `SNOMED CT <edition name>`, `SNOMED CT Unknown Edition` for an
  unknown module (SnomedServices getDescription(), SnomedProvider lookupName()).
- id: `SCT-<module>-<date>`, `xSCT-<module>-<date>` under xsct (SnomedServicesFactory
  id()), listed as `x-` and that (tx/workers/search.js, read.js).
"""
import argparse
import json
import re
import sqlite3
import sys
from pathlib import Path

SCT = "http://snomed.info/sct"

# module id: (edition name, short code), as tx/sct/editions.js EDITIONS at fac66577.
EDITIONS = {
    "900000000000207008": ("International Edition", "Intl"),
    "31000003106": ("Test Edition", "Test"),
    "449081005": ("International Spanish Edition", "es"),
    "11000221109": ("Argentinian Edition", "AR-es"),
    "32506021000036107": ("Australian Edition (with drug extension)", "AU+"),
    "11000234105": ("Austrian Edition", "AT"),
    "11000172109": ("Belgian Edition", "BE"),
    "20621000087109": ("Canadian English Edition", "CA-en"),
    "20611000087101": ("Canadian Canadian French Edition", "CA-fr"),
    "554471000005108": ("Danish Edition", "DK"),
    "11000279109": ("Czech Edition", "CZ"),
    "11000181102": ("Estonian Edition", "ET"),
    "11000229106": ("Finnish Edition", "FI"),
    "11000274103": ("German Edition", "DE"),
    "1121000189102": ("Indian Edition", "IN"),
    "827022005": ("IPS Terminology", "IPS"),
    "11000220105": ("Irish Edition", "IE"),
    "11000146104": ("Netherlands Edition", "NL"),
    "21000210109": ("New Zealand Edition", "NZ"),
    "51000202101": ("Norwegian Edition", "NO"),
    "11000267109": ("Republic of Korea Edition (South Korea)", "KR"),
    "900000001000122104": ("Spanish National Edition", "ES-es"),
    "45991000052106": ("Swedish Edition", "SE"),
    "2011000195101": ("Swiss Edition", "CH"),
    "83821000000107": ("UK Edition", "UK"),
    "999000021000000109": ("UK Clinical Edition", "UK-Clinical"),
    "5631000179106": ("Uruguay Edition", "UY"),
    "731000124108": ("US Edition", "US"),
    "21000325107": ("Chilean Edition", "CL"),
    "5991000124107": ("US Edition (with ICD-10-CM maps)", "US+"),
}

VERSION = re.compile(r"^http://snomed\.info/(x?)sct/(\d+)(?:/version/(\d{8}))?$")


def edition_file(entry, base):
    """The edition file an entry names."""
    if isinstance(entry, str):
        return base / entry
    if "receipt" in entry:
        receipt = base / entry["receipt"]
        return receipt.parent / json.loads(receipt.read_text())["edition"]["path"]
    return base / entry["path"]


def fhirsmith_names(path):
    """(version, id, name, lookup_name) FHIRsmith gives a SNOMED CT edition, else None."""
    if not path.is_file():
        sys.exit(f"{path}: no such edition file")
    db = sqlite3.connect(f"file:{path}?mode=ro&immutable=1", uri=True)
    try:
        if not db.execute("SELECT 1 FROM sqlite_master WHERE name='code_system'").fetchone():
            return None  # not a terminology file (CPT's FHIRsmith database)
        uri, version = db.execute(
            "SELECT uri, version FROM code_system WHERE served=1"
        ).fetchone()
        module = db.execute("SELECT value FROM meta WHERE key='edition'").fetchone()
        module = module and module[0]
    finally:
        db.close()
    if uri != SCT:
        return None
    m = VERSION.match(version)
    if not m:
        sys.exit(f"{path}: SNOMED CT version {version!r} is not an edition URI")
    test, version_module, date = m.groups()
    name, code = EDITIONS.get(module or version_module, ("Unknown Edition", "Unknown Edition"))
    ident = f"x-{'x' if test else ''}SCT-{version_module}-{date}" if date else None
    return version, ident, ("SNOMED CT Test Set" if test else f"SCT {code}"), f"SNOMED CT {name}"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("manifest", type=Path)
    ap.add_argument("-o", "--output", type=Path, help="write here instead of stdout")
    args = ap.parse_args()
    base = args.manifest.resolve().parent
    manifest = json.loads(args.manifest.read_text())
    for i, entry in enumerate(manifest.get("editions", [])):
        path = edition_file(entry, base)
        names = fhirsmith_names(path)
        if names is None:
            continue
        version, ident, name, lookup_name = names
        if isinstance(entry, str):
            sys.exit(f"editions[{i}] {entry}: pin it with path and sha256 to name it")
        if ident:
            entry["id"] = ident
        entry["name"] = name
        entry["lookup_name"] = lookup_name
        print(f"{version}: {ident}, {name!r}, $lookup {lookup_name!r}", file=sys.stderr)
    text = json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"
    if args.output:
        args.output.write_text(text)
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
