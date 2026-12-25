#!/usr/bin/env python3
"""Prepare a current-source Round 0 manifest and validate its promised VSAC coverage."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
CDCREC = "urn:oid:2.16.840.1.113883.6.238"
CDC_BASE = "https://www.cdc.gov/nhsn/cdaportal/terminology/codesystem/"
SYSTEMS = {
    ("https://nahdo.org/sopt", "9.2"): "complete",
    (CDC_BASE + "cdcnhsn.html", "2023-04"): "complete",
    (CDC_BASE + "hsloc.html", "2022"): "complete",
    (CDCREC, "1.4"): None,  # Use the content mode of the current NLM publication.
}
NLM_PREFIX = "http://cts.nlm.nih.gov/fhir/ValueSet/"
RACE = NLM_PREFIX + "2.16.840.1.113883.1.11.14914"
RACE_CATEGORIES = NLM_PREFIX + "2.16.840.1.113883.3.2074.1.1.3"
CDCREC_13_SHA256 = "042b3455d5c944722b063f60a0274295ecd7933f09bbaf80fbc88704da88320c"
CDCREC_13_FILE = REPO / "state/CodeSystem-CDCREC-1.3.json"


def read(path):
    return json.loads(path.read_bytes())


def resolve_input(item, base):
    if isinstance(item, str):
        return os.path.abspath(base / item)
    entry = dict(item)
    if "source" in entry:
        entry["source"] = resolve_input(entry["source"], base)
    for field in ("path", "receipt"):
        if field in entry:
            entry[field] = os.path.abspath(base / entry[field])
    return entry


def input_path(entry):
    if isinstance(entry, str):
        return Path(entry)
    if "source" in entry:
        return input_path(entry["source"])
    return Path(entry["path"]) if "path" in entry else None


def source_dir(path):
    return path / "package" if (path / "package").is_dir() else path


def package_name(directory):
    meta = source_dir(directory) / "package.json"
    return read(meta).get("name") if meta.is_file() else None


def required_values(pools, base_manifest):
    urls = {r["url"] for r in read(pools / "vsac/vsac-entries.json")}
    # Preserve the catalog already bound to this current-source profile on refresh.
    # A historical us.nlm.vsac npm input has a different deployment scope.
    base_manifest = Path(base_manifest).resolve()
    manifest = read(base_manifest)
    for field in ("resources", "r5_resources"):
        for item in manifest.get(field, []):
            path = input_path(resolve_input(item, base_manifest.parent))
            if path and path.is_dir() and package_name(path) == "local.nlm.vsac":
                index = read(source_dir(path) / ".index.json")
                urls.update(
                    r["url"] for r in index["files"] if r["resourceType"] == "ValueSet"
                )
    return urls | {RACE, RACE_CATEGORIES}


def concepts(rows):
    for row in rows:
        if "code" in row:
            yield row
        yield from concepts(row.get("concept", []))


def validate_nlm(package, expected_urls):
    directory = source_dir(package)
    if package_name(package) != "local.nlm.vsac":
        raise ValueError(
            f"{package} is not an adapter-generated local.nlm.vsac package"
        )
    index = read(directory / ".index.json")["files"]
    values = {r["url"] for r in index if r["resourceType"] == "ValueSet"}
    missing = expected_urls - values
    if missing:
        raise ValueError(f"NLM package is missing required ValueSets {sorted(missing)}")
    for url in (RACE, RACE_CATEGORIES):
        if not any(
            r.get("url") == url and r.get("version") == "20240606" for r in index
        ):
            raise ValueError(f"NLM package is missing required ValueSet {url}|20240606")
    files = {
        (r["url"], r["version"]): r["filename"]
        for r in index
        if r["resourceType"] == "CodeSystem"
    }
    modes = {}
    for identity, required_mode in SYSTEMS.items():
        if identity not in files:
            raise ValueError(f"NLM package is missing CodeSystem {'|'.join(identity)}")
        doc = read(directory / files[identity])
        kind = doc.get("content")
        if (doc.get("resourceType"), doc.get("url"), doc.get("version")) != (
            "CodeSystem",
            *identity,
        ):
            raise ValueError(
                f"CodeSystem source identity differs from index for {'|'.join(identity)}"
            )
        if required_mode and kind != required_mode:
            raise ValueError(
                f"Expected {required_mode} content for {'|'.join(identity)}, found {kind}"
            )
        if not required_mode and kind not in (
            "fragment",
            "complete",
            "not-present",
            "example",
        ):
            raise ValueError(
                f"Unexpected source content mode for {'|'.join(identity)}: {kind}"
            )
        if kind == "complete":
            codes = [row["code"] for row in concepts(doc.get("concept", []))]
            if (
                not codes
                or len(set(codes)) != len(codes)
                or doc.get("count", len(codes)) != len(codes)
            ):
                raise ValueError(
                    f"Incomplete or duplicate concept material for {'|'.join(identity)}"
                )
        modes[identity] = kind
    identities = {(r["resourceType"], r.get("url"), r.get("version")) for r in index}
    return identities, modes


def prepare(base_manifest, receipt_path, pools, fallback=CDCREC_13_FILE):
    base_manifest, receipt_path = (
        Path(base_manifest).resolve(),
        Path(receipt_path).resolve(),
    )
    manifest = read(base_manifest)
    receipt = read(receipt_path)["resource"]
    entry = resolve_input(receipt, receipt_path.parent)
    identities, modes = validate_nlm(
        Path(entry["path"]), required_values(pools, base_manifest)
    )
    fallback = Path(fallback).resolve()
    digest = hashlib.sha256(fallback.read_bytes()).hexdigest()
    doc = read(fallback)
    if digest != CDCREC_13_SHA256 or (
        doc.get("url"),
        doc.get("version"),
        doc.get("content"),
    ) != (CDCREC, "1.3", "complete"):
        raise ValueError(
            "Expected the pinned complete CDCREC 1.3 from fhir.tx.support#1.0.0"
        )
    manifest.setdefault("default_code_system_versions", {})[CDCREC] = (
        "1.4" if modes[CDCREC, "1.4"] == "complete" else "1.3"
    )
    for field in ("editions", "resources", "r5_resources"):
        if field in manifest:
            manifest[field] = [
                resolve_input(x, base_manifest.parent) for x in manifest[field]
            ]
    for field in (
        "language_registry",
        "media_type_registry",
        "ucum_essence",
        "ucum_common_enumeration",
        "supplement_index_dir",
    ):
        if field in manifest and manifest[field] is not None:
            manifest[field] = resolve_input(manifest[field], base_manifest.parent)
    if manifest.get("session_db") not in (None, ":memory:"):
        manifest["session_db"] = resolve_input(
            manifest["session_db"], base_manifest.parent
        )
    for field in ("resources", "r5_resources"):
        if field == "r5_resources" and not manifest.get(field):
            continue
        kept = []
        for item in manifest.get(field, []):
            path = input_path(item)
            if (
                path
                and path.is_dir()
                and package_name(path) in ("local.nlm.vsac", "us.nlm.vsac")
            ):
                continue
            if path and path.is_file() and path.suffix == ".json":
                old = read(path)
                identity = old.get("resourceType"), old.get("url"), old.get("version")
                if identity in identities or identity == ("CodeSystem", CDCREC, "1.3"):
                    continue
            kept.append(item)
        manifest[field] = [*kept, entry, {"path": str(fallback), "sha256": digest}]
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-manifest", type=Path, required=True)
    parser.add_argument(
        "--pools", type=Path, required=True, help="Original k6/pools directory"
    )
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument(
        "--receipt", type=Path, help="Previously generated NLM package receipt"
    )
    group.add_argument(
        "--fetch",
        type=Path,
        metavar="PACKAGE_DIR",
        help="Fetch current data through the standalone API adapter",
    )
    parser.add_argument(
        "--current-only",
        action="store_true",
        help="Fetch only current ValueSet definitions instead of their available business versions",
    )
    parser.add_argument(
        "--extra-valuesets",
        type=Path,
        help="Additional canonical URLs, one per line, when fetching",
    )
    parser.add_argument("--cdcrec-1-3", type=Path, default=CDCREC_13_FILE)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if (args.extra_valuesets or args.current_only) and not args.fetch:
        parser.error("--extra-valuesets and --current-only apply to --fetch")
    if args.fetch:
        urls = required_values(args.pools, args.base_manifest)
        if args.extra_valuesets:
            urls.update(
                s.strip()
                for s in args.extra_valuesets.read_text().splitlines()
                if s.strip()
            )
        cmd = [
            sys.executable,
            str(REPO / "tools/import_vsac.py"),
            "--env-file",
            str(REPO / ".env"),
            "--output",
            str(args.fetch.resolve()),
        ]
        if args.current_only:
            cmd.append("--current-only")
        for url in sorted(urls):
            cmd.extend(["--canonical", url])
        for url, version in SYSTEMS:
            cmd.extend(["--code-system", f"{url}|{version}"])
        response = subprocess.run(cmd, check=True, stdout=subprocess.PIPE)
        result = json.loads(response.stdout)
        snapshot = Path(result["resource"]["path"])
        args.receipt = snapshot.parent / (snapshot.name + "-receipt.json")
        args.receipt.write_bytes(response.stdout)
    result = prepare(args.base_manifest, args.receipt, args.pools, args.cdcrec_1_3)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(args.output)


if __name__ == "__main__":
    main()
