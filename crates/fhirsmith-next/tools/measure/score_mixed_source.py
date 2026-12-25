"""Score replay_mixed.py captures against the frozen independent Round 0 source fixture.

The fixture directory contains requests.json, facts.json, check.py and derive.py, from
runs/independent-round0-76a2. Every original field check runs on the actual response.
For a positive-size page that omits total, also supply the candidate's fresh count-only
probe or its previously recorded results. All other expansion fields are still scored.
"""

import argparse
from collections import Counter
import gzip
import importlib.util
import json
from pathlib import Path
import sys
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit
from urllib.request import Request, urlopen

IPS = "http://hl7.org/fhir/uv/ips"
MAP = IPS + "/ConceptMap/absence-to-snomed-uv-ips"
SCOPE = IPS + "/CodeSystem/absent-unknown-uv-ips"
SCOPE_CASES = {
    "CM02-6c2a588fa920e0",
    "CM02-b8940c4c888519",
    "CM02-232eb8d7508171",
    "CM02-682a7a74a930b1",
    "CM02-d8dee761a568ac",
    "CM02-7f089cd332ba30",
}
SCOPE_MESSAGE = (
    f"The value set '{SCOPE}', which is the source scope of the ConceptMap '{MAP}', "
    "could not be found, so the scope of the translation cannot be determined"
)


def query_count(request):
    query = dict(parse_qsl(urlsplit(request["path"]).query))
    for p in request.get("body", {}).get("parameter", []):
        if p["name"] == "count":
            return p.get("valueInteger")
    if "count" in query and query["count"].isdigit():
        return int(query["count"])
    return None


def count_probe(base, request):
    parts = urlsplit(request["path"])
    query = [(k, v) for k, v in parse_qsl(parts.query) if k not in {"offset", "count"}]
    body = None
    if request["method"] == "POST":
        params = request["body"]
        parameters = [
            p for p in params["parameter"] if p["name"] not in {"offset", "count"}
        ]
        body = json.dumps(
            {**params, "parameter": parameters + [{"name": "count", "valueInteger": 0}]}
        ).encode()
    else:
        query.append(("count", "0"))
    path = urlunsplit(("", "", parts.path, urlencode(query), ""))
    headers = {
        "Content-Type": "application/fhir+json",
        "Accept": "application/fhir+json",
    }
    with urlopen(
        Request(base.rstrip("/") + path, data=body, headers=headers), timeout=60
    ) as reply:
        result = json.load(reply)
        expansion = result.get("expansion", {})
        return {
            "status": reply.status,
            "type": result.get("resourceType"),
            "total": expansion.get("total"),
            "rows": len(expansion.get("contains", [])),
        }


def check_scope_answer(request, actual):
    params = dict(parse_qsl(urlsplit(request["path"]).query))
    if not (params.get("url") == MAP and params.get("system") == SCOPE):
        raise ValueError("Corpus no longer matches the adjudicated IPS map wire")
    body = actual["body"]
    return (
        actual["status"] == 404
        and body.get("resourceType") == "OperationOutcome"
        and any(
            issue.get("severity") == "error"
            and issue.get("code") == "not-found"
            and issue.get("details", {}).get("text") == SCOPE_MESSAGE
            for issue in body.get("issue", [])
        )
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument(
        "capture",
        type=Path,
        help="directory containing run.json and responses.ndjson.gz",
    )
    parser.add_argument("--out", type=Path, required=True)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument(
        "--count-endpoint", help="the same candidate's benchmark endpoint"
    )
    source.add_argument(
        "--count-controls", type=Path, help="JSON keyed by case ID, then arm"
    )
    parser.add_argument(
        "--arm", required=True, help="which arm's count controls to use"
    )
    args = parser.parse_args()

    # Run the independent fixture's original source checks without duplicating their logic.
    sys.path.insert(0, str(args.fixture.resolve()))
    spec = importlib.util.spec_from_file_location(
        "round0_frozen_checker", args.fixture / "check.py"
    )
    checker = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(checker)
    requests = {
        r["id"]: r for r in json.loads((args.fixture / "requests.json").read_bytes())
    }
    facts = json.loads((args.fixture / "facts.json").read_bytes())
    run = json.loads((args.capture / "run.json").read_bytes())
    controls = (
        json.loads(args.count_controls.read_bytes()) if args.count_controls else {}
    )
    seen = Counter()
    decisions = {}
    failures = {}
    with gzip.open(args.capture / "responses.ndjson.gz", "rt") as responses:
        for line in responses:
            actual = json.loads(line)
            case = actual["id"]
            seen[case] += 1
            req, fact = requests[case], facts[case]
            actual["base"] = run["base"]
            if actual.get("error") or not isinstance(actual["body"], dict):
                failures[case] = {
                    "transport or response body": actual.get("error")
                    or "expected JSON object"
                }
                continue
            errors, _ = checker.check(req, fact, actual)
            if case in SCOPE_CASES:
                # IPS 1.1.0 names a CodeSystem as a ValueSet. Both FHIRsmith engines return 404.
                if check_scope_answer(req, actual):
                    errors = {}
                    decisions[case] = "unresolvable declared IPS source scope"
                else:
                    errors["declared source scope"] = (
                        "expected the missing-scope OperationOutcome"
                    )
            exp = actual["body"].get("expansion", {})
            if (
                "total" in errors
                and "total" not in exp
                and "page" in fact
                and (query_count(req) or 0) > 0
            ):
                bucket = controls.setdefault(case, {})
                if args.arm not in bucket and args.count_endpoint:
                    bucket[args.arm] = count_probe(args.count_endpoint, req)
                probe = bucket.get(args.arm)
                want = {
                    "status": 200,
                    "type": "ValueSet",
                    "total": fact["total"],
                    "rows": 0,
                }
                if probe == want and type(probe["total"]) is int:
                    del errors["total"]
                    decisions[case] = (
                        "optional positive-count page total, verified separately at count=0"
                    )
                else:
                    errors["count-only corroboration"] = {
                        "wanted": want,
                        "actual": probe,
                    }
            if errors:
                failures.setdefault(case, {}).update(errors)
    for case in requests:
        if seen[case] != run["copies"]:
            failures.setdefault(case, {})["copies"] = {
                "wanted": run["copies"],
                "actual": seen[case],
            }
    result = {
        "calls": sum(seen.values()),
        "distinct": len(seen),
        "passed": len(requests) - len(failures),
        "decisions": decisions,
        "failures": failures,
        "count_controls": controls,
    }
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print(
        f"{result['passed']}/{len(requests)} inputs passed across {result['calls']} calls"
    )
    return int(bool(failures))


if __name__ == "__main__":
    sys.exit(main())
