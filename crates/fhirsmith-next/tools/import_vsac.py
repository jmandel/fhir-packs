#!/usr/bin/env python3
"""Publish an immutable, unpacked FHIR R4 resource package from NLM VSAC or its FHIRsmith mirror."""

import argparse
from contextlib import closing
import errno
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile

NLM_BASE = "https://cts.nlm.nih.gov/fhir"
PACKAGE_NAME = "local.nlm.vsac"


def encoded(value):
    return (
        json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
        + "\n"
    ).encode()


def sqlite_valuesets(path, canonicals):
    # A read transaction keeps all versions in one view if the mirror is actively syncing.
    uri = path.resolve(strict=True).as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        db.execute("BEGIN")
        statement = "SELECT url, version, content FROM valuesets"
        if canonicals:
            statement += " WHERE url IN (SELECT value FROM json_each(?))"
        args = [json.dumps(canonicals)] if canonicals else []
        for url, version, content in db.execute(statement, args):
            resource = json.loads(content)
            if (resource.get("url"), resource.get("version")) != (url, version):
                raise ValueError(
                    f"Mirror identity disagrees with the stored resource for {url}|{version}"
                )
            yield resource


def api_key(env_file):
    value = os.environ.get("VSAC_API_KEY")
    if not value and env_file.is_file():
        for line in env_file.read_text().splitlines():
            name, _, candidate = line.partition("=")
            if name.strip() == "VSAC_API_KEY":
                value = candidate.strip()
                if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
                    value = value[1:-1]
                break
    if not value:
        raise ValueError(
            "Set VSAC_API_KEY in the environment or the selected .env file"
        )
    return value


def file_digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").digest()


def manifest_hash(files):
    """Same ordered filename, NUL and binary digest sequence as src/manifest.rs::verify."""
    digest = hashlib.sha256()
    for name in sorted(files):
        digest.update(name.encode())
        digest.update(b"\0")
        digest.update(files[name])
    return digest.hexdigest()


def verify_existing(target, files):
    directory = target / "package"
    actual = {p.name: file_digest(p) for p in directory.iterdir() if p.is_file()}
    if actual != files:
        raise ValueError(
            f"Existing immutable package has different contents at {target}"
        )


def system_selector(text):
    url, sep, version = text.partition("|")
    if not url or (sep and (not version or "|" in version)):
        raise ValueError(
            f"Expected a CodeSystem canonical or canonical|version: {text}"
        )
    return url, version


def referenced_systems(resource, system_versions):
    for kind in ("include", "exclude"):
        for rule in resource.get("compose", {}).get(kind, []):
            if rule.get("system"):
                version = rule.get("version") if system_versions == "authored" else None
                yield rule["system"], version or ""


def with_api_codesystems(
    valuesets, source, explicit=(), all_current=False, system_versions="authored"
):
    """Stream the selected definitions followed by unique NLM CodeSystem editions."""
    required = {system_selector(text) for text in explicit}
    wanted = set(required)
    for resource in valuesets:
        wanted.update(referenced_systems(resource, system_versions))
        yield resource
    current = {}
    if all_current:
        for entry in source.catalog():
            url, version = entry["url"], entry["version"]
            if current.setdefault(url, version) != version:
                raise ValueError(f"Ambiguous current CodeSystem edition for {url}")
            wanted.add((url, version))
            required.add((url, version))
    # A reference without a version requests the current edition. If the
    # inventory already resolved it, fetch that exact edition just once.
    resolved = {}
    for url, version in wanted:
        key = (url, version or current.get(url, ""))
        resolved[key] = resolved.get(key, False) or (url, version) in required
    fetched = set()
    for (url, version), mandatory in sorted(resolved.items()):
        if (url, version) in fetched:
            continue
        resource = source.fetch(url, version or None)
        if resource is None:
            if mandatory:
                raise ValueError(f"Missing requested CodeSystem {url}|{version}")
            continue  # A native or separately installed package can supply this dependency.
        if resource["url"] != url or (version and resource["version"] != version):
            raise ValueError(f"Unexpected edition returned for {url}|{version}")
        fetched.add((url, resource["version"]))
        yield resource


def publish(
    resources, output, system_versions="authored", canonicals=None, label=None, finish=None
):
    """Write the resources as an unpacked package under ``output`` and return a receipt.

    The package is built in a hidden staging directory and renamed into place, so a
    directory under ``output`` that is not hidden is always complete. Its name is the
    package digest, or ``<label>-<first 16 hex of it>`` with a label. ``finish(staging,
    receipt)`` runs on the complete staging directory just before the rename, to add
    files beside ``package/`` or to check it; an exception there publishes nothing.
    """
    if system_versions not in {"authored", "server-default"}:
        raise ValueError("Invalid system version policy")
    output = output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    requested = set(canonicals or ())
    seen = set()
    systems = {}
    references = set()
    stripped = 0
    with tempfile.TemporaryDirectory(dir=output, prefix=".vsac-build-") as temp:
        staging = Path(temp) / "snapshot"
        directory = staging / "package"
        directory.mkdir(parents=True)
        files = {}
        index = {}
        for resource in resources:
            url, version = resource.get("url"), resource.get("version")
            kind = resource.get("resourceType")
            if (
                kind not in {"ValueSet", "CodeSystem"}
                or not isinstance(url, str)
                or not url
                or not isinstance(version, str)
                or not version
            ):
                raise ValueError(
                    "VSAC input must contain versioned ValueSet or CodeSystem resources with a canonical URL"
                )
            if any(
                t.get("code") == "SUBSETTED"
                for t in resource.get("meta", {}).get("tag", [])
            ):
                raise ValueError(f"VSAC returned only a subset of {url}|{version}")
            if kind == "ValueSet" and requested and url not in requested:
                raise ValueError(f"Unexpected canonical {url}")
            # Do not use untrusted upstream IDs as paths. A FHIR logical id may also repeat across versions.
            identity = hashlib.sha256(encoded([url, version])).hexdigest()
            name = f"{kind}-{identity}.json"
            removed = 0
            if (
                kind == "ValueSet"
                and system_versions == "server-default"
                and "compose" in resource
            ):
                compose = dict(resource["compose"])
                for clause_type in ("include", "exclude"):
                    if clause_type in compose:
                        removed += sum(
                            "version" in clause for clause in compose[clause_type]
                        )
                        compose[clause_type] = [
                            {k: v for k, v in clause.items() if k != "version"}
                            for clause in compose[clause_type]
                        ]
                resource = {**resource, "compose": compose}
            raw = encoded(resource)
            digest = hashlib.sha256(raw).digest()
            if name in files:
                if files[name] != digest:
                    raise ValueError(f"Conflicting content for {url}|{version}")
                continue
            if kind == "ValueSet":
                seen.add(url)
                references.update(referenced_systems(resource, system_versions))
            else:
                from vsac_source import codesystem_concept_count, validate_codesystem

                validate_codesystem(resource)
                systems[url, version] = {
                    "url": url,
                    "version": version,
                    "content": resource["content"],
                    "returned_concepts": codesystem_concept_count(resource),
                }
            (directory / name).write_bytes(raw)
            files[name] = digest
            index[name] = {
                "filename": name,
                **{
                    key: resource[key]
                    for key in ("resourceType", "id", "url", "version", "content")
                    if isinstance(resource.get(key), str)
                },
            }
            stripped += removed
        if requested - seen:
            raise ValueError(
                "Missing requested VSAC content: " + ", ".join(sorted(requested - seen))
            )
        if not files:
            raise ValueError("The VSAC source returned no definitions")
        inventory_digest = manifest_hash(files)
        package_version = "0.0.0-vsac.h" + inventory_digest
        metadata = encoded(
            {
                "name": PACKAGE_NAME,
                "version": package_version,
                "type": "Conformance",
                "author": "FHIRsmith local VSAC importer",
                "description": (
                    "Local snapshot of NLM VSAC terminology"
                    if systems
                    else "Local snapshot of NLM VSAC ValueSets"
                ),
                "fhirVersions": ["4.0.1"],
                "dependencies": {"hl7.fhir.r4.core": "4.0.1"},
            }
        )
        all_files = dict(files)
        package_index = encoded(
            {"index-version": 2, "files": [index[name] for name in sorted(index)]}
        )
        for name, data in [("package.json", metadata), (".index.json", package_index)]:
            (directory / name).write_bytes(data)
            all_files[name] = hashlib.sha256(data).digest()
        digest = manifest_hash(all_files)
        target = output / (f"{label}-{digest[:16]}" if label else digest)
        if finish is not None:
            finish(
                staging,
                {
                    "name": target.name,
                    "package": PACKAGE_NAME + "#" + package_version,
                    "package_sha256": inventory_digest,
                    "files": len(files),
                },
            )
        try:
            staging.rename(target)
        except OSError as error:
            if error.errno not in {errno.EEXIST, errno.ENOTEMPTY}:
                raise
            verify_existing(target, all_files)
        editions_by_url = {}
        for url, version in sorted(systems):
            editions_by_url.setdefault(url, []).append(version)
        return {
            "resource": {"path": str(target), "sha256": inventory_digest},
            "package": PACKAGE_NAME + "#" + package_version,
            "canonicals": len(seen),
            "versions": len(files) - len(systems),
            "system_versions": system_versions,
            "version_pins_removed": stripped,
            "code_system_editions": [systems[key] for key in sorted(systems)],
            "referenced_code_systems": [
                {
                    "url": url,
                    "version": version or None,
                    "packaged_editions": [
                        v
                        for v in editions_by_url.get(url, ())
                        if not version or v == version
                    ],
                }
                for url, version in sorted(references)
            ],
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--sqlite", type=Path, help="read a FHIRsmith vsac-valuesets.db mirror"
    )
    parser.add_argument(
        "--base-url",
        default=NLM_BASE,
        help="NLM FHIR endpoint for authenticated imports",
    )
    parser.add_argument("--env-file", type=Path, default=Path(".env"))
    parser.add_argument(
        "--output",
        required=True,
        type=Path,
        help="parent directory for immutable snapshots",
    )
    parser.add_argument(
        "--canonical",
        action="append",
        help="limit to this canonical and its versions (repeatable)",
    )
    parser.add_argument(
        "--system-versions",
        choices=("authored", "server-default"),
        default="authored",
        help="preserve source compose version pins, or remove them as FHIRsmith does on serving",
    )
    parser.add_argument(
        "--code-system",
        action="append",
        default=[],
        metavar="URL[|VERSION]",
        help="include this NLM CodeSystem in addition to referenced editions (repeatable)",
    )
    parser.add_argument(
        "--all-code-systems",
        action="store_true",
        help="include every current CodeSystem returned by the NLM catalog",
    )
    parser.add_argument(
        "--current-only",
        action="store_true",
        help="read only the current ValueSet version for each canonical",
    )
    args = parser.parse_args()
    try:
        from vsac_source import CodeSystemSource, api_current_valuesets, api_valuesets

        key = None
        if not args.sqlite or args.code_system or args.all_code_systems:
            key = api_key(args.env_file)
        if args.sqlite:
            if args.current_only:
                parser.error(
                    "--current-only needs the current NLM inventory; the SQLite input contains history"
                )
            resources = sqlite_valuesets(args.sqlite, args.canonical)
        else:
            read_valuesets = (
                api_current_valuesets if args.current_only else api_valuesets
            )
            resources = read_valuesets(args.base_url, key, args.canonical)
        if key:
            resources = with_api_codesystems(
                resources,
                CodeSystemSource(args.base_url, key),
                args.code_system,
                args.all_code_systems,
                args.system_versions,
            )
        receipt = publish(resources, args.output, args.system_versions, args.canonical)
        print(json.dumps(receipt, indent=2))
    except (OSError, ValueError, RuntimeError, sqlite3.Error) as error:
        print(f"VSAC import failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
