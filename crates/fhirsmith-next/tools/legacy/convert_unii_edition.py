#!/usr/bin/env python3
"""Convert FHIRsmith's UNII database (unii_YYYYMMDD.db) into one tx-terminology/1 file.

Reads the database read-only and writes <dest>/unii-<version>.db with what FHIRsmith's provider
(tx/cs/cs-unii.js) reports: a concept per UNII code, every one active; its designations are the
code's own display (Unii.Display, when not blank) and then each distinct description
(UniiDesc, trimmed, in table order), all English; the display is the first of them. No
properties, no hierarchy, no filters. That a whole-system include lists nothing (the provider has
no iterator) and the reason given for an unknown code are this server's UNII rules
(src/edition/omop.rs). Index tables come from the JS index builder of the checkout given with
--js (tools/tx_terminology.py).

    python3 -I tools/convert_unii_edition.py SOURCE DEST --js JS_CHECKOUT [--name unii-2024-06-22.db]
"""
import argparse
import contextlib
import json
from pathlib import Path
import sqlite3
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from convert_icd11_editions import sha256  # noqa: E402
from tx_terminology import Writer  # noqa: E402

SYSTEM = "http://fdasis.nlm.nih.gov"


def version_of(src):
    """cs-unii.js load: UniiVersion.Version"""
    row = src.execute("SELECT Version FROM UniiVersion").fetchone()
    return str(row[0]).strip() if row else "unknown"


def convert(src, dest, source_info, js):
    t0 = time.time()
    version = version_of(src)
    codes = src.execute("SELECT UniiKey, Code, Display FROM Unii ORDER BY Code").fetchall()
    names = {}
    for key, text in src.execute("SELECT UniiKey, Display FROM UniiDesc ORDER BY UniiKey, UniiDescKey"):
        text = (text or "").strip()
        if text:
            seen = names.setdefault(key, [])
            if text not in seen:
                seen.append(text)
    n = len(codes)
    w = Writer(dest, js)
    db = w.db
    resource = {"resourceType": "CodeSystem", "id": "x-unii", "url": SYSTEM, "version": version,
                "name": "UNII Codes", "status": "active", "content": "complete"}
    db.execute("INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,case_sensitive,"
               "default_language,served,concept_count,active_count,resource) "
               "VALUES (1,?,?,?,NULL,?,?,'complete',1,'en',1,?,?,?)",
               (SYSTEM, version, "UNII Codes", "UNII Codes", version, n, n, json.dumps(resource)))
    w.behaviour("versionAlgorithm", "date")
    # designations as stored: English, no use (none is preferred)
    w.behaviour("preferredForLanguage", True)
    concept_rows, item_rows = [], []
    for i, (key, code, display) in enumerate(codes):
        c = i + 1
        own = (display or "").strip()
        texts = ([own] if own else []) + [t for t in names.get(key, []) if t != own]
        concept_rows.append((c, code.strip(), 1, texts[0] if texts else None))
        for t in texts:
            item_rows.append((c, t))
    db.executemany("INSERT INTO concept VALUES (?,1,?,?,?)", concept_rows)
    db.executemany("INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) "
                   "VALUES (?,?,0,NULL,1,'en',NULL,?,1,0,NULL)",
                   [(n + 1 + i, c, t) for i, (c, t) in enumerate(item_rows)])
    w.order("walk", list(range(1, n + 1)), reached=n)
    summary = {"concepts": n, "designations": len(item_rows)}
    done = w.finish("fhirsmith-next tools/convert_unii_edition.py", [source_info], summary)
    summary.update(done, seconds=round(time.time() - t0, 1))
    return version, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="the FHIRsmith UNII database (opened read-only)")
    parser.add_argument("dest", type=Path, help="directory for the edition file")
    parser.add_argument("--name", help="file name of the edition (default unii-<version>.db)")
    parser.add_argument("--js", type=Path, required=True, help="FHIRsmith checkout with tx/importers/sqlite-v2")
    args = parser.parse_args()
    args.dest.mkdir(parents=True, exist_ok=True)
    info = {"name": args.source.name, "size": args.source.stat().st_size, "sha256": sha256(args.source)}
    uri = args.source.resolve().as_uri() + "?mode=ro&immutable=1"
    with contextlib.closing(sqlite3.connect(uri, uri=True)) as src:
        dest = args.dest / (args.name or f"unii-{version_of(src)}.db")
        version, summary = convert(src, dest, info, args.js)
    print(json.dumps({"path": str(dest), "version": version, **summary}), flush=True)


if __name__ == "__main__":
    main()
