"""Probe semantic projections of published tx-ecosystem fixtures against a running server.

Reports per-case outcomes. This intentionally does not replace the official full-wire comparator.
"""
import argparse
import collections
import json
from pathlib import Path
import urllib.error
import urllib.request


ROUTES = {
    "expand": "ValueSet/$expand", "validate-code": "ValueSet/$validate-code",
    "cs-validate-code": "CodeSystem/$validate-code", "batch-validate": "ValueSet/$batch-validate-code",
    "cs-batch-validate": "CodeSystem/$batch-validate-code", "lookup": "CodeSystem/$lookup",
}


def send(url, body, cache=None):
    headers = {"Content-Type": "application/fhir+json"}
    if cache:
        headers["X-Cache-Id"] = cache
    req = urllib.request.Request(url, json.dumps(body).encode(), headers)
    try:
        response = urllib.request.urlopen(req, timeout=65)
    except urllib.error.HTTPError as exc:
        response = exc
    with response:
        return response.status, json.load(response)


def project(body, operation):
    kind = body.get("resourceType")
    if kind == "OperationOutcome":
        return [kind, [(issue.get("severity"), issue.get("code")) for issue in body.get("issue", [])]]
    if kind == "ValueSet":
        def sequence(rows):
            return sorted([(row.get("system"), row.get("code"), row.get("display"), sequence(row.get("contains", [])))
                           for row in rows], key=lambda r: str(r[1]))
        exp = body.get("expansion", {})
        return [kind, sequence(exp.get("contains", []))]
    if kind == "Parameters":
        params = body.get("parameter", [])
        if operation.endswith("batch-validate"):
            return [kind, [project(p["resource"], "validate-code") for p in params if p["name"] == "validation"]]
        if operation == "lookup":
            return [kind, [p.get("valueString") for p in params if p["name"] == "display"]]
        return [kind, [p.get("valueBoolean") for p in params if p["name"] == "result"]]
    return [kind]


def agrees(expected, actual):
    if expected == "$$":
        return isinstance(actual, str) and bool(actual)
    if isinstance(expected, str) and expected.startswith("$choice:") and expected.endswith("$"):
        return actual in expected[8:-1].split("|")
    if isinstance(expected, (tuple, list)):
        return isinstance(actual, (tuple, list)) and len(expected) == len(actual) and all(
            agrees(e, a) for e, a in zip(expected, actual))
    return expected == actual


def run(args):
    read = lambda name: json.loads((args.tests / name).read_text())
    counts = collections.Counter()
    mismatches = []
    for suite in read("test-cases.json")["suites"]:
        if suite["name"] not in args.suites:
            continue
        resources = [{"name": "tx-resource", "resource": read(name)} for name in suite.get("setup", [])]
        status, session = send(args.url + "/$cache-control?mode=start",
                               {"resourceType": "Parameters", "parameter": resources})
        if status != 200:
            raise RuntimeError(session)
        cache = next(p.get("valueId") or p.get("valueString") for p in session["parameter"] if p["name"] == "cache-id")
        try:
            for case in suite["tests"]:
                op = case["operation"]
                if op not in ROUTES or not isinstance(case.get("response"), str):
                    continue
                body = read(case["request"])
                expected = read(case["response"])
                status, got = send(args.url + "/" + ROUTES[op], body, cache)
                actual = project(got, op)
                expected_projection = project(expected, op)
                ok = agrees(expected_projection, actual)
                counts[suite["name"], ok] += 1
                if not ok:
                    mismatches.append({"suite": suite["name"], "case": case["name"], "status": status,
                                       "expected": expected_projection, "actual": actual})
        finally:
            send(args.url + "/$cache-control?mode=end", {"resourceType": "Parameters"}, cache)
    for s in args.suites:
        n = counts[s, True] + counts[s, False]
        print(f"{s}: {counts[s, True]}/{n}")
    if args.output:
        args.output.write_text(json.dumps(mismatches, ensure_ascii=False))
    return bool(mismatches)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default="http://127.0.0.1:19730/r4")
    parser.add_argument("--tests", type=Path,
                        default=Path.home()/".fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package/tests")
    parser.add_argument("--suites", nargs="+",
                        default=["simple-cases", "properties", "langcodes", "mimetypes", "icf", "batch", "global-lang-pack"])
    parser.add_argument("--output", type=Path, help="Write mismatches for inspection")
    raise SystemExit(run(parser.parse_args()))
