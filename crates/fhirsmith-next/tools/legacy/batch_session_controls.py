"""Compare six captured single and batch calls in their original Publisher sessions."""
import argparse
import gzip
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

CASES = {
    "inami.fhir.be.ereferral@release-3.0.0~hl7-be": {44},
    "dk.ehealth.sundhed.fhir.ig.core@11.0.2~fut-infrastructure": {89, 91, 93},
    "iknl.fhir.r4.pzp@questionnaire-update~IKNL": {31, 116},
}


def send(base, path, method, headers, body):
    req = Request(base + path, headers=headers, method=method,
                  data=None if body is None else json.dumps(body).encode())
    try:
        response = urlopen(req, timeout=60)
    except HTTPError as exc:
        response = exc
    with response:
        return response.status, dict(response.headers), json.load(response)


def replay(base, archives, out):
    for build, targets in CASES.items():
        sessions = {}
        with gzip.open(archives / (build + ".ndjson.gz"), "rt") as source:
            for row in map(json.loads, source):
                seq = row["seq"]
                if seq > max(targets):
                    break
                url = urlsplit(row["url"])
                if not url.path.startswith("/r4/"):
                    continue
                path = url.path + ("?" + url.query if url.query else "")
                headers = {k: v for k, v in row["req_headers"].items()
                           if k.lower() in {"accept", "content-type", "accept-language", "content-language"}}
                old_id = row["req_headers"].get("x-cache-id")
                if old_id:
                    headers["x-cache-id"] = sessions[old_id]
                status, returned_headers, body = send(base, path, row["method"], headers, row["req_body"])
                if "mode=start" in path and status == 200:
                    old = next(p["valueId"] for p in row["resp_body"]["parameter"] if p["name"] == "cache-id")
                    sessions[old] = returned_headers["x-cache-id"]
                if seq not in targets:
                    continue
                assert old_id and status == 200 and not row["req_truncated"] and not row["resp_truncated"]
                if "$batch-validate-code" not in path:
                    nested = row["req_body"]
                    wrapper = {"resourceType": "Parameters", "parameter": [{"name": "validation", "resource": nested}]}
                    code, _, wrapped = send(base, path.replace("$validate-code", "$batch-validate-code"),
                                            "POST", headers, wrapper)
                    assert code == 200
                    body = wrapped
                    row = dict(row, req_body=wrapper, resp_body={"parameter": [{"resource": row["resp_body"]}]})
                params = row["req_body"]["parameter"]
                assert all(p["name"] == "validation" for p in params)
                checks = []
                for i, (p, actual, reference) in enumerate(zip(params, body["parameter"], row["resp_body"]["parameter"], strict=True)):
                    nested = p["resource"]
                    kind = "ValueSet" if any(x["name"] in {"url", "valueSet"} for x in nested["parameter"]) else "CodeSystem"
                    code, _, single = send(base, "/r4/" + kind + "/$validate-code", "POST", headers, nested)
                    assert code == 200
                    checks.append(dict(index=i, input=nested, single=single, batch=actual["resource"], history=reference["resource"]))
                report = {"build": build, "seq": seq, "prefixCalls": seq - 1, "entries": checks}
                name = build.split("@")[0] + "-" + str(seq)
                (out / (name + ".json")).write_text(json.dumps(report, ensure_ascii=False))
                print(name, len(checks), "identical standalone bodies", sum(c["single"] == c["batch"] for c in checks), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("archives", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    replay(args.base.rstrip("/"), args.archives, args.out)
