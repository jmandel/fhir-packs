#!/usr/bin/env python3
"""Rebuild the March 2025 US RF2 Snapshot from the licensed September 2025 Full history."""

import argparse
import hashlib
import json
import sqlite3
import subprocess
import tempfile
from pathlib import Path



# Confirmed by the US ModuleDependency refset and NLM March release notes.
CUTOFF = {
    b"731000124108": b"20250301",      # US extension
    b"5991000124107": b"20250301",    # US ICD-10-CM mapping module
    b"900000000000207008": b"20250101",  # International core
    b"900000000000012004": b"20250101",  # International model
    b"449080006": b"20250101",        # International ICD-10 mapping module
}
RECEIPT = Path(__file__).with_name("us_20250301_rf2_hashes.json")


def project(full, output, expected):
    latest = {}
    digest = hashlib.sha256()
    with full.open("rb") as source:
        header = source.readline()
        digest.update(header)
        alternate = header.startswith(b"alternateIdentifier\t")
        for line in source:
            digest.update(line)
            component, date, _, module, rest = line.split(b"\t", 4)
            if date > CUTOFF[module]:
                continue
            key = (component, rest.split(b"\t", 1)[0]) if alternate else (component,)
            prior = latest.get(key)
            if prior is None or date > prior[0]:
                latest[key] = (date, line)
            elif date == prior[0] and line != prior[1]:
                raise ValueError(f"Conflicting same-date component revisions in {full}")
    if digest.hexdigest() != expected["full_sha256"]:
        raise ValueError(f"Full file digest mismatch for {full}")
    if len(latest) != expected["snapshot_rows"]:
        raise ValueError(f"Snapshot count mismatch for {full}")
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("wb") as snapshot:
        snapshot.write(header)
        for key in sorted(latest):
            snapshot.write(latest[key][1])
    with output.open("rb") as snapshot:
        if hashlib.file_digest(snapshot, "sha256").hexdigest() != expected["snapshot_sha256"]:
            raise ValueError(f"Snapshot digest mismatch for {output}")


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def install(snapshot, destination, checkout):
    digest = file_hash(RECEIPT)
    target = destination / digest
    if target.exists():
        raise FileExistsError(target)
    destination.mkdir(parents=True, exist_ok=True)
    module = (checkout / "tx/importers/import-sct-v2.module.js").resolve(strict=True)
    system = "http://snomed.info/sct"
    version = system + "/731000124108/version/20250301"
    with tempfile.TemporaryDirectory(dir=destination) as tmp:
        release = Path(tmp) / "release"
        release.mkdir()
        db = release / "edition.db"
        script = """
const [modulePath, source, dest] = process.argv.slice(1);
require(modulePath).importSnomedV2({
    source, dest, edition: "731000124108", version: "20250301", log: console.log
}).catch(e => { console.error(e); process.exitCode = 1; });
"""
        subprocess.run(
            ["node", "--max-old-space-size=8192", "-e", script, module, snapshot, db],
            check=True,
        )
        with sqlite3.connect(db.resolve().as_uri() + "?mode=ro", uri=True) as conn:
            found = conn.execute("SELECT uri, version FROM code_system").fetchall()
            if found != [(system, version)]:
                raise ValueError(f"Native edition identity mismatch: {found}")
        receipt = {
            "source": "September 2025 US RF2 Full history, projected to March 2025",
            "source_sha256": digest,
            "version": version,
            "system": system,
            "edition": {
                "path": db.name,
                "sha256": file_hash(db),
            },
        }
        (release / "edition.json").write_text(json.dumps(receipt, indent=2) + "\n")
        release.rename(target)
    print(target / "edition.json")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="Unzipped September US RF2 package root")
    parser.add_argument("output", type=Path, help="New Snapshot directory")
    parser.add_argument("--fhirsmith", type=Path, help="Pinned FHIRsmith checkout with native dependencies")
    parser.add_argument("--install", type=Path, help="Publish the imported edition below this directory")
    args = parser.parse_args()
    if bool(args.fhirsmith) != bool(args.install):
        parser.error("--fhirsmith and --install must be provided together")
    source = args.package / "Full"
    hashes = json.loads(RECEIPT.read_text())
    files = {str(p.relative_to(source)) for p in source.rglob("*.txt")}
    if files != set(hashes):
        parser.error("Source Full directory differs from the 23-family release inventory")
    if args.output.exists():
        parser.error("Output directory must be new")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        stage = Path(tmp) / "Snapshot"
        for name in sorted(files):
            target = name.replace("Full", "Snapshot").replace("20250901", "20250301")
            project(source / name, stage / target, hashes[name])
            print(target, flush=True)
        stage.rename(args.output)
    if args.install:
        install(args.output.resolve(), args.install.resolve(), args.fhirsmith)


if __name__ == "__main__":
    main()
