#!/usr/bin/env python3
"""Import an original FHIRsmith SNOMED binary cache into an immutable local edition directory."""

import argparse
import hashlib
import json
from pathlib import Path
import os
import shutil
import sqlite3
import struct
import subprocess
import tempfile


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def _read_treader_string(f):
    tag = f.read(1)
    if not tag:
        raise ValueError("Unexpected EOF reading SNOMED cache string")
    value_type = tag[0]
    if value_type == 6:
        length = f.read(1)[0]
    elif value_type == 12:
        length = struct.unpack("<I", f.read(4))[0]
    else:
        raise ValueError(f"Unknown SNOMED cache string type: {value_type}")
    return f.read(length).decode("utf-8") if length else ""


def _read_treader_int(f):
    tag = f.read(1)
    if not tag:
        raise ValueError("Unexpected EOF reading SNOMED cache integer")
    value_type = tag[0]
    if value_type == 2:
        return struct.unpack("<b", f.read(1))[0]
    if value_type == 3:
        return struct.unpack("<h", f.read(2))[0]
    if value_type == 4:
        return struct.unpack("<i", f.read(4))[0]
    raise ValueError(f"Unknown SNOMED cache integer type: {value_type}")


def _skip_bytes(f):
    n = _read_treader_int(f)
    if n < 0:
        raise ValueError(f"Negative SNOMED cache section length: {n}")
    f.seek(n, os.SEEK_CUR)


def read_cache_refset_order(cache_path: Path) -> list[str]:
    """Return refset concept IDs in exact JS SnomedReferenceSetIndex iteration order."""
    with cache_path.open("rb") as f:
        cache_version = _read_treader_string(f)
        ver = int(cache_version)
        _version_uri = _read_treader_string(f)
        _version_date = _read_treader_string(f)
        if ver >= 21:
            _skip_bytes(f)  # license
        _skip_bytes(f)  # strings
        _skip_bytes(f)  # refs
        _skip_bytes(f)  # desc
        if ver < 21:
            _skip_bytes(f)  # words
            _skip_bytes(f)  # stems
        concept_len = _read_treader_int(f)
        concept_pos = f.tell()
        f.seek(concept_len, os.SEEK_CUR)
        _skip_bytes(f)  # rel
        rs_len = _read_treader_int(f)
        rs_buf = f.read(rs_len)
        rec_size = 32 if ver >= 17 else 28
        if len(rs_buf) % rec_size != 0:
            raise ValueError(
                f"{cache_path}: refSetIndex size {len(rs_buf)} is not a multiple of {rec_size}"
            )
        codes = []
        for off in range(0, len(rs_buf), rec_size):
            definition = struct.unpack_from("<I", rs_buf, off)[0]
            if definition + 8 > concept_len:
                raise ValueError(
                    f"{cache_path}: refset definition offset {definition} out of range ({concept_len})"
                )
            f.seek(concept_pos + definition)
            concept_id = struct.unpack("<Q", f.read(8))[0]
            codes.append(str(concept_id))
        return codes


def write_refset_order(db_path: Path, refset_order: list[str]) -> None:
    """Write meta.refsetOrder into a tx-terminology/1 SNOMED edition database."""
    with sqlite3.connect(db_path) as con:
        system, version = con.execute("SELECT uri, version FROM code_system").fetchone()
        if system != "http://snomed.info/sct" or not version:
            raise ValueError(f"{db_path}: missing SNOMED edition identity")
        con.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('refsetOrder', ?)",
            (json.dumps(refset_order),),
        )
        con.commit()
        check = con.execute("PRAGMA integrity_check").fetchone()[0]
        if check != "ok":
            raise ValueError(f"{db_path}: integrity check failed: {check}")


def patch_refset_order(cache_path: Path, source_db: Path, destination: Path) -> dict:
    """Copy an existing SNOMED tx-terminology/1 DB and populate meta.refsetOrder from cache."""
    source_cache = cache_path.resolve(strict=True)
    src_db = source_db.resolve(strict=True)
    refset_order = read_cache_refset_order(source_cache)
    if destination.suffix == ".db":
        dest_db = destination.resolve()
        dest_db.parent.mkdir(parents=True, exist_ok=True)
    else:
        destination.mkdir(parents=True, exist_ok=True)
        dest_db = destination.resolve() / src_db.name
    tmp_db = dest_db.with_name(dest_db.name + ".tmp")
    tmp_db.unlink(missing_ok=True)
    try:
        subprocess.run(
            ["cp", "--reflink=auto", str(src_db), str(tmp_db)],
            check=True,
        )
    except (OSError, subprocess.CalledProcessError):
        shutil.copy2(src_db, tmp_db)
    write_refset_order(tmp_db, refset_order)
    os.replace(tmp_db, dest_db)
    with sqlite3.connect(dest_db.as_uri() + "?mode=ro", uri=True) as con:
        system, version = con.execute("SELECT uri, version FROM code_system").fetchone()
    return {
        "path": str(dest_db),
        "source": source_cache.name,
        "source_db": str(src_db),
        "system": system,
        "version": version,
        "sha256": sha(dest_db),
        "fileBytes": dest_db.stat().st_size,
        "refsetCount": len(refset_order),
        "refsetOrder": refset_order,
    }


def run(args):
    if args.patch_refset_order is not None:
        info = patch_refset_order(args.cache, args.patch_refset_order, args.destination)
        print(json.dumps(info, indent=2))
        return

    if args.fhirsmith is None:
        raise SystemExit("--fhirsmith is required unless --patch-refset-order is used")
    source = args.cache.resolve(strict=True)
    module = (args.fhirsmith / "tx/importers/import-sct-v2-cache.module.js").resolve(
        strict=True
    )
    args.destination.mkdir(parents=True, exist_ok=True)
    digest = sha(source)
    target = args.destination / (
        f"{digest}-upstream-order" if args.upstream_order else digest
    )
    if not target.is_dir():
        with tempfile.TemporaryDirectory(dir=args.destination) as tmp:
            out = Path(tmp) / "release"
            out.mkdir()
            db = out / "edition.db"
            js = """const [m, source, dest] = process.argv.slice(1);
require(m).importSnomedV2FromCache({source, dest, log:console.error})
 .catch(e=>{console.error(e);process.exitCode=1});"""
            subprocess.run(
                [
                    "node",
                    "--max-old-space-size=6144",
                    "-e",
                    js,
                    str(module),
                    str(source),
                    str(db),
                ],
                check=True,
            )
            if args.upstream_order:
                refset_order = read_cache_refset_order(source)
                write_refset_order(db, refset_order)
            with sqlite3.connect(db.as_uri() + "?mode=ro", uri=True) as con:
                system, version = con.execute(
                    "SELECT uri,version FROM code_system"
                ).fetchone()
                if system != "http://snomed.info/sct" or not version:
                    raise ValueError("Missing SNOMED edition identity")
            record = {
                "source": source.name,
                "source_sha256": digest,
                "system": system,
                "version": version,
                "upstream_order": bool(args.upstream_order),
                "edition": {
                    "path": "edition.db",
                    "sha256": sha(db),
                },
            }
            (out / "edition.json").write_text(json.dumps(record, indent=2) + "\n")
            try:
                os.rename(out, target)
            except OSError:
                if not (target / "edition.json").is_file():
                    raise
    print((target / "edition.json").read_text(), end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument(
        "--fhirsmith",
        type=Path,
        help="FHIRsmith checkout with cache importer and installed Node dependencies (required unless --patch-refset-order is used)",
    )
    parser.add_argument(
        "--destination", type=lambda p: Path(p).resolve(), required=True
    )
    parser.add_argument(
        "--upstream-order",
        action="store_true",
        help="record meta.refsetOrder from the binary cache's SnomedReferenceSetIndex order",
    )
    parser.add_argument(
        "--patch-refset-order",
        type=Path,
        metavar="SOURCE_DB",
        help="copy an existing SNOMED tx-terminology/1 DB to --destination and populate meta.refsetOrder from the cache without re-importing",
    )
    run(parser.parse_args())
