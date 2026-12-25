"""Check seven generic text queries against installed and request-supplied FHIR content."""
import argparse
import datetime
import gzip
import hashlib
import http.client
import json
from pathlib import Path
import uuid

from architecture_fixtures import server


ROOT = "http://example.org/fhir"
INSTALLED = ROOT + "/CodeSystem/text-installed"
INLINE = ROOT + "/CodeSystem/text-inline"
VALUE_SET = ROOT + "/ValueSet/text-installed"
DISPLAYS = {
    "early": "History of acute appendicitis",
    "exact": "Acute appendicitis",
    "cafe": "Café noir",
    "event": "Infected wound",
    "hb": "Hepatitis B",
    "hb2": "Hepatitis beta",
    "ABC-789": "Neutral code label",
}
# These ordered answers also agree with the independent classic FHIRsmith matcher.
QUERIES = {
    "acute appendicitis": ["exact", "early"],
    "ac ap": ["exact", "early"],
    "cafe noir": ["cafe"],
    "infections": ["event"],
    "hepatitis b": ["hb"],
    "789": [],
    "ABC-7": ["ABC-789"],
}


def code_system(url):
    return {
        "resourceType": "CodeSystem", "id": url.rsplit("/", 1)[-1], "url": url,
        "status": "active", "content": "complete", "caseSensitive": True, "language": "en",
        "concept": [{"code": code, "display": display} for code, display in DISPLAYS.items()],
    }


def value_set(system):
    return {"resourceType": "ValueSet", "status": "active", "compose": {"include": [{"system": system}]}}


def case(mode, term, codes):
    system = INLINE if mode == "inline-system-and-set" else INSTALLED
    vs = value_set(system)
    selector = (
        {"name": "url", "valueUri": VALUE_SET} if mode == "installed-system-and-set"
        else {"name": "valueSet", "resource": vs}
    )
    params = [selector, {"name": "filter", "valueString": term}, {"name": "count", "valueInteger": 12}]
    if mode == "inline-system-and-set":
        params.append({"name": "tx-resource", "resource": code_system(system)})
    expansion = {
        "identifier": "{uuid}", "timestamp": "{instant}", "total": len(codes),
        "parameter": [params[1], params[2], {"name": "used-codesystem", "valueUri": system}],
    }
    if codes:
        expansion["contains"] = [
            {"system": system, "code": code, "display": DISPLAYS[code]} for code in codes
        ]
    expected = {"resourceType": "ValueSet", "status": "active", "expansion": expansion}
    if mode == "installed-system-and-set":
        expected["url"] = VALUE_SET
    return {"resourceType": "Parameters", "parameter": params}, expected


def response_hash(body):
    return hashlib.sha256(
        json.dumps(body, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def normalize(body):
    """Preserve every ordered array and all fields except two valid per-response generated values."""
    ex = body.get("expansion")
    if not isinstance(ex, dict):
        return body
    try:
        urn = ex["identifier"]
        if isinstance(urn, str) and uuid.UUID(urn).urn == urn:
            ex["identifier"] = "{uuid}"
        if datetime.datetime.fromisoformat(ex["timestamp"].replace("Z", "+00:00")).tzinfo:
            ex["timestamp"] = "{instant}"
    except (AttributeError, KeyError, TypeError, ValueError):
        pass
    return body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--release", choices=["r4", "r5"], action="append")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    installed = [{"resource": code_system(INSTALLED)},
                 {"resource": {**value_set(INSTALLED), "id": "text-installed", "url": VALUE_SET}}]
    catalog = out / "catalog.json"
    catalog.write_text(json.dumps({"resourceType": "Bundle", "type": "collection", "entry": installed}))
    manifest = out / "input-manifest.json"
    manifest.write_text(json.dumps({"resources": [str(catalog)], "r5_resources": [str(catalog)]}))
    modes = ["installed-system-and-set", "installed-system-inline-set", "inline-system-and-set"]
    checks = []
    with server(args.binary.resolve(), manifest, out) as port, gzip.open(out / "wire.ndjson.gz", "wt") as log:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        try:
            for release in args.release or ["r4", "r5"]:
                for mode in modes:
                    for term, codes in QUERIES.items():
                        req, expect = case(mode, term, codes)
                        conn.request("POST", f"/{release}/ValueSet/$expand", json.dumps(req),
                                     {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"})
                        resp = conn.getresponse()
                        body = json.load(resp)
                        identity = {"release": release, "mode": mode, "filter": term}
                        log.write(json.dumps({**identity, "status": resp.status, "body": body}) + "\n")
                        actual = response_hash(normalize(body))
                        expected = response_hash(expect)
                        result = {**identity, "passed": resp.status == 200 and actual == expected,
                                  "status": resp.status, "sha256": actual, "expected_sha256": expected}
                        if not result["passed"]:
                            result.update(expected=expect, actual=body)
                        checks.append(result)
        finally:
            conn.close()
    (out / "checks.json").write_text(json.dumps(checks, ensure_ascii=False, indent=2) + "\n")
    print(f"{sum(r['passed'] for r in checks)}/{len(checks)} full ordered responses matched: {out}")
    return int(any(not r["passed"] for r in checks))


if __name__ == "__main__":
    raise SystemExit(main())
