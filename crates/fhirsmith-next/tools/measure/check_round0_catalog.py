#!/usr/bin/env python3
"""Check the published LK03 pool and the edition-sensitive VSAC dependencies over HTTP."""

import argparse
from collections import Counter, defaultdict
import hashlib
from http.client import HTTPConnection, HTTPSConnection
import json
from pathlib import Path
import sys
from urllib.parse import urlencode, urlsplit

from round0_catalog import (
    CDCREC,
    CDC_BASE,
    RACE,
    RACE_CATEGORIES,
    concepts,
    input_path,
    read,
    resolve_input,
    source_dir,
)


def sources(manifest_path, wanted):
    """Read original CodeSystems and ValueSets from the same pinned deployment inputs."""
    manifest = read(manifest_path)
    by_identity = defaultdict(list)
    for entry in manifest["resources"]:
        path = input_path(resolve_input(entry, manifest_path.parent))
        if path is None:
            continue
        if path.is_dir():
            folder = source_dir(path)
            index = folder / ".index.json"
            if index.is_file():
                candidates = [
                    folder / x["filename"]
                    for x in read(index)["files"]
                    if (x.get("resourceType"), x.get("url"), x.get("version")) in wanted
                ]
            else:
                candidates = [
                    *folder.glob("CodeSystem-*.json"),
                    *folder.glob("ValueSet-*.json"),
                ]
        else:
            candidates = [path]
        for p in candidates:
            v = read(p)
            identity = (v.get("resourceType"), v.get("url"), v.get("version"))
            if identity in wanted:
                by_identity[identity].append(v)
    return by_identity


def identity_labels(documents, code):
    labels = set()
    found = False
    for doc in documents:
        for concept in concepts(doc.get("concept", [])):
            if concept["code"] == code:
                found = True
                labels.update(
                    d["value"] for d in concept.get("designation", []) if d.get("value")
                )
                if concept.get("display"):
                    labels.add(concept["display"])
    return found, labels


def parameters(doc):
    return {
        p["name"]: v
        for p in doc.get("parameter", [])
        for k, v in p.items()
        if k.startswith("value")
    }


def expansion_codes(doc, system=None):
    for item in doc:
        system_here = item.get("system", system)
        if "code" in item:
            yield (system_here, item["code"])
        yield from expansion_codes(item.get("contains", []), system_here)


def run(base_url, manifest_path, pool_dir):
    endpoint = urlsplit(base_url)
    connection = (HTTPSConnection if endpoint.scheme == "https" else HTTPConnection)(
        endpoint.hostname, endpoint.port, timeout=30
    )
    pool = read(pool_dir / "fhir-pkg/tuples.json")
    hsloc = CDC_BASE + "hsloc.html"
    wanted = {("CodeSystem", s, v) for s, c, v in pool}
    wanted.update(
        {
            ("CodeSystem", hsloc, "2022"),
            ("CodeSystem", CDCREC, "1.3"),
            ("CodeSystem", CDCREC, "1.4"),
            ("ValueSet", RACE, "20240606"),
            ("ValueSet", RACE_CATEGORIES, "20240606"),
        }
    )
    documents = sources(manifest_path, wanted)
    ledger = []

    def query(op, params):
        path = op + "?" + urlencode(params)
        connection.request(
            "GET",
            endpoint.path.rstrip("/") + "/" + path,
            headers={"Accept": "application/fhir+json"},
        )
        r = connection.getresponse()
        return path, r.status, json.loads(r.read())

    def lookup(label, system, version, code, effective_version=None):
        expected_version = effective_version or version
        found, accepted = identity_labels(
            documents["CodeSystem", system, expected_version], code
        )
        params = {"system": system, "code": code}
        if version is not None:
            params["version"] = version
        path, status, doc = query("CodeSystem/$lookup", params)
        fields = parameters(doc)
        # FHIR allows a CodeSystem concept without a display. A fallback to its code is valid.
        if found and not accepted:
            accepted.add(code)
        ok = (
            status == 200
            and doc.get("resourceType") == "Parameters"
            and found
            and fields.get("system") == system
            and fields.get("code") == code
            and fields.get("version") == expected_version
            and fields.get("display") in accepted
        )
        ledger.append(
            dict(
                case=label,
                request=path,
                status=status,
                fields={
                    k: fields.get(k) for k in ("system", "code", "version", "display")
                },
                source_has_code=found,
                source_labels=sorted(accepted),
                passed=ok,
            )
        )

    try:
        for system, code, version in pool:
            lookup("LK03", system, version, code)
        lookup("HSLOC", hsloc, "2022", "1005-8")
        fallback = next(
            doc
            for doc in reversed(documents["CodeSystem", CDCREC, "1.3"])
            if doc.get("content") == "complete"
        )
        current = documents["CodeSystem", CDCREC, "1.4"][0]
        serving = current if current["content"] == "complete" else fallback
        lookup("default-CDCREC", CDCREC, None, "1002-5", serving["version"])
        lookup("explicit-complete-CDCREC", CDCREC, "1.3", "1002-5")
        supplied = {row["code"] for row in concepts(current.get("concept", []))}
        if supplied:
            lookup("explicit-current-CDCREC", CDCREC, "1.4", min(supplied))
        path, status, doc = query("CodeSystem", {"url": CDCREC, "version": "1.4"})
        rows = [v["resource"] for v in doc.get("entry", []) if v.get("resource")]
        ok = (
            status == 200
            and len(rows) == 1
            and rows[0].get("content") == current["content"]
            and rows[0].get("version") == "1.4"
        )
        ledger.append(
            dict(
                case="current-content-declaration",
                request=path,
                status=status,
                source_content=current["content"],
                passed=ok,
            )
        )
        if serving is fallback:
            # A known 1.3 code absent from the supplied 1.4 material must not leak into explicit 1.4.
            missing = next(
                (
                    r["code"]
                    for r in concepts(fallback["concept"])
                    if r["code"] not in supplied
                ),
                None,
            )
            if missing:
                path, status, doc = query(
                    "CodeSystem/$lookup",
                    {"system": CDCREC, "version": "1.4", "code": missing},
                )
                ok = (
                    doc.get("resourceType") == "OperationOutcome"
                    and 400 <= status < 500
                )
                ledger.append(
                    dict(
                        case="unprovided-in-current-source",
                        request=path,
                        status=status,
                        issue=doc.get("issue"),
                        passed=ok,
                    )
                )
        for url in (RACE, RACE_CATEGORIES):
            vs = documents["ValueSet", url, "20240606"][0]
            rule = vs["compose"]["include"][0]
            if url == RACE:
                (anchor,) = rule["filter"]
                if anchor["op"] != "descendent-of" or anchor["property"] != "concept":
                    raise ValueError(f"Unexpected race hierarchy definition in {url}")
                roots = [
                    r
                    for r in concepts(serving["concept"])
                    if r["code"] == anchor["value"]
                ]
                (root,) = roots
                expected = Counter(
                    (CDCREC, c["code"]) for c in concepts(root.get("concept", []))
                )
            else:
                expected = Counter((CDCREC, c["code"]) for c in rule["concept"])
            if (
                rule["system"] != CDCREC
                or rule.get("version")
                or vs["compose"].get("exclude")
                or len(vs["compose"]["include"]) != 1
            ):
                raise ValueError(
                    f"Unexpected unversioned CDCREC source definition in {url}"
                )
            for count in (0, sum(expected.values()) + 1):
                path, status, doc = query(
                    "ValueSet/$expand",
                    {"url": url, "valueSetVersion": "20240606", "count": count},
                )
                expansion = doc.get("expansion", {})
                actual = Counter(expansion_codes(expansion.get("contains", [])))
                wanted_page = expected if count else Counter()
                ok = (
                    status == 200
                    and doc.get("resourceType") == "ValueSet"
                    and doc.get("version") == "20240606"
                    and expansion.get("total") == sum(expected.values())
                    and actual == wanted_page
                )
                ledger.append(
                    dict(
                        case="race-expansion",
                        request=path,
                        status=status,
                        expected_total=sum(expected.values()),
                        actual_total=expansion.get("total"),
                        returned=sum(actual.values()),
                        missing=list((wanted_page - actual).elements())[:10],
                        extra=list((actual - wanted_page).elements())[:10],
                        passed=ok,
                    )
                )
    finally:
        connection.close()
    return {
        "pool_sha256": hashlib.sha256(
            (pool_dir / "fhir-pkg/tuples.json").read_bytes()
        ).hexdigest(),
        "manifest_sha256": hashlib.sha256(manifest_path.read_bytes()).hexdigest(),
        "base_url": base_url,
        "lk03_total": len(pool),
        "lk03_passed": sum(r["passed"] for r in ledger if r["case"] == "LK03"),
        "failed": sum(not r["passed"] for r in ledger),
        "checks": ledger,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--base-url", required=True)
    p.add_argument("--manifest", type=Path, required=True)
    p.add_argument("--pools", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    out = run(args.base_url, args.manifest.resolve(), args.pools)
    args.output.write_text(json.dumps(out, indent=2) + "\n")
    print(
        f"LK03 {out['lk03_passed']}/{out['lk03_total']}, {out['failed']} failing checks overall"
    )
    if out["failed"]:
        sys.exit(1)


if __name__ == "__main__":
    main()
