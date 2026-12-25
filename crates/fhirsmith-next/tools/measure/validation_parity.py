"""Compare local JS and Rust validation responses, including versionless providers.

Pass the two ports and the FHIR release served by both. The batch cases require
sct-test-20250909. All version cases use supplied resources.
"""
import argparse
import json
from contextlib import closing
from http.client import HTTPConnection
from pathlib import Path

from validation_probes import (
    batch_cases, resolution_cases, unique_upload, upload_cases, upload_shape_cases,
    upload_text_cases,
)


def version_cases():
    fixture = Path(__file__).resolve().parents[2] / "docs/review/versionless-coding-517.json"
    raw = fixture.read_text()
    for version, pin in [(None, None), ("1", None), ("1", "1")]:
        request = json.loads(raw)
        vs, cs, cc = request["parameter"]
        if version:
            cs["resource"]["version"] = version
        if pin:
            vs["resource"]["compose"]["include"][0]["version"] = pin
        other, bad = cc["valueCodeableConcept"]["coding"]
        good = dict(system=bad["system"], code=bad["code"])
        for name, codings in [
            ("one", [bad]), ("pair", [good, bad]), ("first", [bad, other]),
            ("distinct", [other, bad]),
        ]:
            cc["valueCodeableConcept"]["coding"] = codings
            yield f"v-{version}-{pin}-{name}", json.dumps(request)

    for name in ("coding", "scalar", "systemVersion", "absent", "unknownCode",
                 "literal-null", "missing-system", "no-version", "bad-twice", "outside"):
        request = json.loads(raw)
        params = request["parameter"]
        vs, cs, cc = params
        _, bad = cc["valueCodeableConcept"]["coding"]
        if name == "coding":
            params[-1] = dict(name="coding", valueCoding=bad)
        elif name == "scalar":
            params[2:] = [dict(name="code", valueCode=bad["code"]),
                          dict(name="system", valueUri=bad["system"]),
                          dict(name="systemVersion", valueString=bad["version"])]
        elif name == "systemVersion":
            params.append(dict(name="systemVersion", valueString=bad.pop("version")))
        elif name == "absent":
            params.remove(cs)
        elif name == "unknownCode":
            bad["code"] = "bad"
        elif name == "literal-null":
            cs["resource"]["version"] = "null"
        elif name == "missing-system":
            bad["system"] = "urn:absent"
        elif name == "no-version":
            del bad["version"]
        elif name == "bad-twice":
            cc["valueCodeableConcept"]["coding"].append(bad)
        elif name == "outside":
            vs["resource"]["compose"]["include"][0]["concept"] = [dict(code="1")]
        yield "check-" + name, json.dumps(request)


def success_cases():
    for name, body, expected in batch_cases():
        yield name, body, isinstance(expected, list)
    for name, body, _ in resolution_cases():
        yield name, body, False
    for name, body, _ in upload_cases():
        if name != "upload-32":  # same body as flat-one
            yield name, body, False
    for name, body in version_cases():
        yield name, body, False
    _, body, _ = next(case for case in batch_cases() if case[0] == "concept-2-2-unique")
    request = json.loads(body)
    concept = request["parameter"][-1]["valueCodeableConcept"]
    a, b = concept["coding"]
    wrong = dict(a, display="wrong")
    for name, codings in [
        ("pair", [a, a]), ("diagnostic", [a, a, wrong, b, a, wrong]),
        ("different-version", [a, dict(a, version="unknown"), a]),
        ("different-system", [a, dict(a, system="urn:other"), a]),
        ("late-repeat", [a, b] * 130), ("missing-code", [b, b, dict(system=a["system"]), a]),
    ]:
        concept["coding"] = codings
        yield name, json.dumps(request), False


def cases():
    for name, body, batch in success_cases():
        yield name, body, batch, 200
    for i, (name, body, _) in enumerate(upload_cases()):
        yield "unique-" + name, unique_upload(body, i), False, 200

    for name, body, _ in upload_text_cases():
        if name.endswith(("-utf8", "-escaped")):
            yield name, body.encode("utf-8"), False, 200

    for name, body, _ in upload_shape_cases():
        yield name, body, False, 200

    # Exercise non-ASCII codes, escapes, and a non-final concept array.
    _, body, _ = next(upload_cases())
    request = json.loads(body)
    cs = next(p["resource"] for p in request["parameter"] if p["name"] == "tx-resource")
    cs["concept"] = [dict(definition='Quoted "text"', display="Café", code="étude")]
    cs["language"] = "fr-CA"
    request["parameter"][-1]["valueCodeableConcept"]["coding"][0]["code"] = "étude"
    for escaped in (True, False):
        yield f"unicode-code-{escaped}", json.dumps(request, ensure_ascii=escaped).encode(), False, 200

    # Check both refusal paths and resources that must leave the answer alone.
    _, body, _ = next(upload_cases())
    modifier = [dict(url="urn:test:modifier", valueBoolean=True)]
    for name, status in [("root", 422), ("nested", 422), ("extension", 200), ("unused", 200)]:
        request = json.loads(body)
        cs = next(p["resource"] for p in request["parameter"] if p["name"] == "tx-resource")
        if name == "root":
            cs["modifierExtension"] = modifier
        elif name == "nested":
            cs["concept"][0]["concept"] = [dict(code="b", modifierExtension=modifier)]
        elif name == "extension":
            cs["concept"][0]["extension"] = [dict(url="urn:ignored", modifierExtension=modifier)]
        else:
            other = dict(cs, url="urn:unused", modifierExtension=modifier)
            request["parameter"].append(dict(name="tx-resource", resource=other))
        yield "modifier-" + name, json.dumps(request), False, status


def post(client, release, batch, body):
    operation = "batch-validate-code" if batch else "validate-code"
    client.request("POST", f"/{release}/ValueSet/${operation}", body,
                   {"Content-Type": "application/fhir+json"})
    response = client.getresponse()
    return response.status, json.loads(response.read())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("js", type=int)
    parser.add_argument("rust", type=int)
    parser.add_argument("--release", choices=["r4", "r5"], default="r5")
    args = parser.parse_args()
    failures = 0
    with closing(HTTPConnection("127.0.0.1", args.js, timeout=45)) as js, \
            closing(HTTPConnection("127.0.0.1", args.rust, timeout=45)) as rust:
        for count, (name, body, batch, expected_status) in enumerate(cases(), 1):
            reference = post(js, args.release, batch, body)
            actual = post(rust, args.release, batch, body)
            if reference != actual or reference[0] != expected_status:
                failures += 1
                print(name, "JS", reference, "Rust", actual)
    print(f"{count - failures}/{count} matched")
    raise SystemExit(bool(failures))
