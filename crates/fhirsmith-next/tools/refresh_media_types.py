#!/usr/bin/env python3
"""Download the IANA media types registry into a new pinned file for `media_type_registry`.

FHIRsmith (tx/cs/cs-mimetypes.js `MimeTypeServicesFactory.load`) downloads
https://www.iana.org/assignments/media-types/media-types.xml at every start (15 s timeout),
checks that it parses into at least one type/subtype name, and replaces its cached copy
(`<cache>/media-types.xml`, written to a temporary file and renamed); when the download fails
it reads the cached copy, and with no copy at all the `registered` filter is refused. This
server reads only manifest inputs pinned by SHA-256, so the refresh is a step of its own: this
script does the same download and check, writes the registry to DEST/media-types-YYYYMMDD.xml
(a new file; an existing one is never replaced), and prints the manifest entry. With
--manifest IN --out OUT it also writes a copy of the manifest that uses the new file.

    python3 -I tools/refresh_media_types.py DEST [--manifest IN --out OUT] [--timeout 15]
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import sys
import urllib.request
import xml.etree.ElementTree as ET

URL = "https://www.iana.org/assignments/media-types/media-types.xml"
NS = "{http://www.iana.org/assignments}"


def names(xml):
    """cs-mimetypes.js parseRegistry: lower-cased type/subtype names; fails when there are none"""
    root = ET.fromstring(xml)
    if root.tag != NS + "registry":
        raise ValueError("not an IANA registry document (no registry element)")
    out = set()
    for registry in root.findall(NS + "registry"):
        kind = (registry.get("id") or "").strip().lower()
        for record in registry.findall(NS + "record"):
            name = (record.findtext(NS + "file") or "").strip()
            if not name and kind and record.findtext(NS + "name"):
                name = kind + "/" + record.findtext(NS + "name").strip()
            name = name.split()[0].lower() if name.split() else ""
            if "/" in name:
                out.add(name)
    if not out:
        raise ValueError("no media types found - this does not look like the IANA registry")
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("dest", type=Path)
    ap.add_argument("--manifest", type=Path)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--timeout", type=float, default=15)
    args = ap.parse_args()
    if bool(args.manifest) != bool(args.out):
        ap.error("--manifest and --out go together")
    with urllib.request.urlopen(URL, timeout=args.timeout) as r:
        data = r.read()
    count = len(names(data))
    args.dest.mkdir(parents=True, exist_ok=True)
    target = args.dest / f"media-types-{datetime.date.today():%Y%m%d}.xml"
    if target.exists():
        sys.exit(f"{target} exists; not replaced")
    temp = target.with_suffix(".xml.tmp")
    temp.write_bytes(data)
    os.replace(temp, target)
    entry = {"path": str(target.resolve()), "sha256": hashlib.sha256(data).hexdigest()}
    if args.manifest:
        m = json.loads(args.manifest.read_text())
        m["media_type_registry"] = entry
        args.out.write_text(json.dumps(m, indent=2) + "\n")
    print(json.dumps({"media_type_registry": entry, "registered": count}))


if __name__ == "__main__":
    main()
