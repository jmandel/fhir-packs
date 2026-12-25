"""Exercise release binding, navigation and durable cache isolation against both real core packages."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

SYSTEM = "http://hl7.org/fhir/action-participant-type"
LOGICAL_ID = "action-participant-type"
PUBLIC = "https://proxy.example/terminology"
VERSIONS = {"r4": "4.0.1", "r5": "5.0.0"}
EXCLUSIVE = {"r4": "related-person", "r5": "relatedperson"}


def parameters(*entries):
    return {"resourceType": "Parameters", "parameter": list(entries)}


def param(response, key):
    return next(v for p in response["parameter"] if p["name"] == key
                for k, v in p.items() if k.startswith("value"))


@contextmanager
def server(binary, manifest):
    process = subprocess.Popen([str(binary), "--manifest", str(manifest)],
                               stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    try:
        line = process.stderr.readline()
        match = re.search(r"http://127\.0\.0\.1:(\d+)/", line)
        assert match, line
        yield f"http://127.0.0.1:{match[1]}"
    finally:
        process.terminate()
        process.wait(timeout=15)


def request(base, path, session=None, payload=None, headers=None, expected=200):
    headers = {"Content-Type": "application/fhir+json", **(headers or {})}
    if session:
        headers["X-Cache-Id"] = session
    req = Request(base + path, json.dumps(payload).encode() if payload is not None else None, headers)
    try:
        response = urlopen(req, timeout=20)
    except HTTPError as error:
        response = error
    with response:
        body = json.load(response)
        assert response.status == expected, (path, response.status, body)
        return body, response.headers


def local_url(url, endpoint):
    assert url.startswith(f"{PUBLIC}{endpoint}/"), (url, endpoint)
    return url.removeprefix(PUBLIC)


def core_checks(base, endpoint, release, packages):
    version = VERSIONS[release]
    meta, headers = request(base, endpoint + "/metadata")
    assert meta["implementation"]["url"] == PUBLIC + endpoint and meta["fhirVersion"] == version
    assert headers.get_content_type() == "application/fhir+json"
    assert ("batch-validate-code" in {o["name"] for r in meta["rest"][0]["resource"] for o in r["operation"]})
    versions, _ = request(base, endpoint + "/$versions")
    assert param(versions, "default") == version[:3] == param(versions, "version")
    caps, _ = request(base, endpoint + "/metadata?mode=terminology")
    assert caps == request(base, endpoint + "/TerminologyCapabilities/tx")[0]
    supported = next(row for row in caps["codeSystem"] if row["uri"] == SYSTEM)
    assert (supported.get("content") == "complete" if release == "r5" else "content" not in supported)
    for kind in ("CodeSystem", "ValueSet"):
        path = f"/{kind}/{LOGICAL_ID}"
        reference = json.loads((packages / f"hl7.fhir.{release}.core#{version}" /
                                f"package/{kind}-{LOGICAL_ID}.json").read_text())
        resource, _ = request(base, endpoint + path)
        assert resource == reference
        bundle, _ = request(base, endpoint + "/" + kind + "?" + urlencode({"url": reference["url"], "_count": 1}))
        entry, = bundle["entry"]
        assert request(base, local_url(entry["fullUrl"], endpoint))[0] == entry["resource"] == reference
        for link in bundle["link"]:
            assert request(base, local_url(link["url"], endpoint))[0]["entry"] == bundle["entry"]
    for rel, code in EXCLUSIVE.items():
        q = urlencode({"url": SYSTEM, "code": code})
        result, _ = request(base, endpoint + "/CodeSystem/$validate-code?" + q)
        assert param(result, "result") == (rel == release)
        instance, _ = request(base, endpoint + f"/CodeSystem/{LOGICAL_ID}/$validate-code?code={code}")
        assert param(instance, "result") == (rel == release)
    body = parameters({"name": "url", "valueUri": SYSTEM}, *[
        {"name": "validation", "resource": parameters({"name": "code", "valueCode": code})}
        for code in EXCLUSIVE.values()])
    batch, _ = request(base, endpoint + "/CodeSystem/$batch-validate-code", payload=body)
    assert [param(e["resource"], "result") for e in batch["parameter"] if "resource" in e] == [
        release == rel for rel in EXCLUSIVE]
    for rel, ver in VERSIONS.items():
        media = f'application/fhir+json; fhirVersion="{ver[:3]}"'
        request(base, endpoint + "/metadata", headers={"Accept": media}, expected=200 if rel == release else 406)
        request(base, endpoint + "/metadata?" + urlencode({"_format": media}), expected=200 if rel == release else 406)
        request(base, endpoint + "/CodeSystem/$validate-code", payload=parameters(
            {"name":"url","valueUri": SYSTEM}, {"name":"code","valueCode": EXCLUSIVE[release]}),
            headers={"Content-Type": media}, expected=200 if rel == release else 415)


def fixture(label):
    return {"resourceType": "CodeSystem", "id": "private-system", "url": "urn:private:release",
            "content": "complete", "status": "active", "version": "1",
            "concept": [{"code": "private", "display": label, "_display": {
                "extension": [{"url": "urn:example:original", "valueString": label}]}}]}


def concept_map(release, label):
    relation="equivalence" if release=="r4" else "relationship"
    return {"resourceType":"ConceptMap","id":"shared-map","url":"urn:example:map","version":"1","status":"active",
            "group":[{"source":"urn:source","target":"urn:target","element":[{"code":"a","target":[
                {"code":label,relation:"equivalent"}]}]}]}


def mapped(base,release,session=None):
    selector="code" if release=="r4" else "sourceCode"
    response,_=request(base,f"/tx/{release}/ConceptMap/shared-map/$translate?"
                       +urlencode({"system":"urn:source",selector:"a"}),session)
    assert param(response,"result") is True
    return next(t["valueCoding"]["code"] for e in response["parameter"] if e["name"]=="match"
                for t in e["part"] if t["name"]=="concept")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/fhirsmith-next"))
    parser.add_argument("--packages", type=Path, default=Path.home() / ".fhir/packages")
    args = parser.parse_args()
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    (work / "tmp").mkdir(exist_ok=True)
    os.environ["TMPDIR"] = str(work / "tmp")
    manifest = work / "manifest.json"
    manifest.write_text(json.dumps({"listen": "127.0.0.1:0", "public_base_url": PUBLIC+"/r4",
        "session_db": "sessions.sqlite", **{key: [str(args.packages / f"hl7.fhir.{rel}.core#{VERSIONS[rel]}" /
            f"package/{kind}-{LOGICAL_ID}.json") for kind in ("ValueSet", "CodeSystem")]
            for key, rel in [("resources", "r4"), ("r5_resources","r5")]}}))
    config=json.loads(manifest.read_text())
    for rel,key in [("r4","resources"),("r5","r5_resources")]:
        path=work/f"ConceptMap-{rel}.json"
        path.write_text(json.dumps(concept_map(rel,rel)))
        config[key].append(str(path))
    manifest.write_text(json.dumps(config))
    binary = args.binary.resolve()
    sessions = {}
    with server(binary, manifest) as base:
        for release in VERSIONS:
            for endpoint in (f"/{release}", f"/tx/{release}"):
                core_checks(base, endpoint, release, args.packages)
            for sealed in (False, True):
                start, _ = request(base, f"/{release}/$cache-control?mode=start", payload=parameters(
                    {"name":"sealed","valueBoolean":sealed},
                    {"name":"tx-resource","resource":fixture(release)},
                    {"name":"tx-resource","resource":concept_map(release,release+"-private")}))
                sessions[release,sealed]=param(start,"cache-id")
                assert mapped(base,release,sessions[release,sealed])==release+"-private"
                assert mapped(base,release)==release
                updated = fixture(release + "-changed")
                call = parameters({"name":"codeSystem","resource":updated},{"name":"code","valueCode":"private"})
                response, _ = request(base, f"/tx/{release}/CodeSystem/$validate-code", sessions[release,sealed], call)
                assert param(response,"display") == release + "-changed"
    def check(base, release, sealed):
        other = "r4" if release == "r5" else "r5"
        for prefix in ("", "/tx"):
            cache = sessions[release,sealed]
            assert mapped(base,release,cache)==release+"-private"
            assert mapped(base,release)==release
            request(base,f"{prefix}/{other}/ConceptMap/shared-map",cache,expected=404)
            path = f"{prefix}/{release}/CodeSystem/private-system"
            assert request(base, path, cache)[0] == fixture(release if sealed else release + "-changed")
            request(base, path, expected=404)
            rejected, _ = request(base, f"{prefix}/{other}/CodeSystem/private-system", cache, expected=404)
            assert rejected["issue"][0]["details"]["coding"][0]["code"] == "cache-id-unknown"
    with server(binary, manifest) as base, ThreadPoolExecutor(max_workers=4) as clients:
        for future in [clients.submit(check, base, *key) for key in sessions]:
            future.result()
    print("Real core resources, discovery, media and navigation passed across all four endpoints. "
          "Four mutable/sealed caches persisted through restart and remained isolated during concurrent alias reads.")


if __name__ == "__main__":
    main()
