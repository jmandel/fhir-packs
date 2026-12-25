#!/usr/bin/env python3
"""Capture raw responses with FHIRsmith's replay harness and compare recorded bodies."""

import argparse
import collections
from copy import deepcopy
from datetime import datetime
import gzip
import importlib
import json
from pathlib import Path
import re
import sys
from urllib.parse import parse_qsl, urljoin, urlsplit


def ndjson(path):
    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt", encoding="utf-8") as source:
        for line in source:
            yield json.loads(line)


def capture(harness, replay_args):
    sys.path.insert(0, str(harness.resolve()))
    replay = importlib.import_module("replay")
    # The shared harness opens synthetic sessions on R4. Route those opens
    # through the same endpoint as the captured chain on single-release runs.
    if "--fhir" in replay_args:
        release = replay_args[replay_args.index("--fhir") + 1]
        if release == "r5":
            class ReleaseClient(replay.Client):
                def request(self, method, path, body, headers):
                    if path == "/r4/$cache-control?mode=start" and "x-replay-id" not in headers:
                        path = "/r5/$cache-control?mode=start"
                    return super().request(method, path, body, headers)
            replay.Client = ReleaseClient
    replay.norm = lambda resource: resource
    sys.argv = ["replay.py", *replay_args]
    replay.main()


def is_timing_trace(value):
    return isinstance(value, str) and bool(
        re.fullmatch(r"\d+ms tx-op(?:\r?\n\d+ms [^\r\n]+)*(?:\r?\n)?", value)
        or re.fullmatch(r"Validated \d+ coding\(s\) in \d+ microseconds", value)
    )


def canonical(value, operation):
    if isinstance(value, list):
        return [canonical(item, operation) for item in value]
    if not isinstance(value, dict):
        return value
    kind = value.get("resourceType")
    result = {key: canonical(child, operation) for key, child in value.items()}
    if value.get("resourceType") == "ValueSet" and isinstance(
        result.get("expansion"), dict
    ):
        stamp = result["expansion"].get("timestamp")
        if isinstance(stamp, str) and "T" in stamp:
            try:
                if (
                    datetime.fromisoformat(stamp.replace("Z", "+00:00")).tzinfo
                    is not None
                ):
                    result["expansion"]["timestamp"] = "(generated timestamp)"
            except ValueError:
                pass
        identifier = result["expansion"].get("identifier")
        if isinstance(identifier, str) and re.fullmatch(
            r"urn:uuid:[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", identifier, re.I
        ):
            result["expansion"]["identifier"] = "(generated UUID)"
    if operation == "$cache-control" and value.get("name") == "cache-id":
        if isinstance(value.get("valueId"), str):
            result["valueId"] = "(issued-cache-id)"
    if is_timing_trace(result.get("diagnostics")):
        del result["diagnostics"]
    if kind == "Parameters" and isinstance(result.get("parameter"), list):
        result["parameter"] = [
            item
            for item in result["parameter"]
            if not (
                isinstance(item, dict)
                and set(item) == {"name", "valueString"}
                and item["name"] == "diagnostics"
                and is_timing_trace(item.get("valueString"))
            )
        ]
    return result


def navigation_target(href, request_url):
    """Recognize a dereferenceable HTTP reference; leave malformed links visible."""
    if not isinstance(href, str) or not href or href.startswith("#"):
        return None
    if any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in href):
        return None
    if "\\" in href or re.search(r"%(?![0-9A-Fa-f]{2})", href):
        return None
    try:
        ref = urlsplit(href)
        if ref.scheme and not ref.netloc:
            return None
        url = urlsplit(urljoin(request_url, href))
        if url.scheme not in ("http", "https") or not url.hostname:
            return None
        if url.username is not None or url.password is not None or url.fragment:
            return None
        _ = url.port  # Reject invalid or out-of-range ports.
        return url
    except ValueError:
        return None


def local_entry_urls(bundle, request_url):
    """Translate instance addresses issued by this endpoint. Keep external identities."""
    entries = bundle.get("entry")
    if not isinstance(entries, list):
        return bundle
    request = urlsplit(request_url)
    normalized = []
    for entry in entries:
        if not isinstance(entry, dict):
            return bundle
        href = entry.get("fullUrl")
        obj = entry.get("resource")
        if isinstance(href, str) and isinstance(obj, dict):
            target = navigation_target(href, request_url)
            kind, rid = obj.get("resourceType"), obj.get("id")
            if (
                target
                and isinstance(kind, str)
                and kind
                and isinstance(rid, str)
                and rid
                and request.path.endswith("/" + kind)
                and target.netloc.lower() == request.netloc.lower()
                and not target.query
                and target.path == request.path + "/" + rid
                and urlsplit(href).netloc
            ):
                normalized.append(["local-instance", {**entry, "fullUrl": [kind, rid]}])
                continue
        normalized.append(["original", entry])
    return {**bundle, "entry": normalized}


def search_navigation(resource, operation, request_url):
    """Project only navigation fields of a top-level FHIR search result Bundle."""
    if (
        not operation.endswith("?search")
        or resource.get("resourceType") != "Bundle"
        or resource.get("type") != "searchset"
        or not isinstance(resource.get("link"), list)
    ):
        return resource
    resource = local_entry_urls(resource, request_url)
    links = []
    for link in resource["link"]:
        if not isinstance(link, dict):
            return resource
        relation = link.get("relation")
        if relation in ("self", "first", "last", "next", "previous", "prev"):
            url = navigation_target(link.get("url"), request_url)
            if url is not None:
                # Keep the self search and its repeated values. A continuation
                # may use a server-issued token or a different path entirely.
                if relation == "self":
                    query = sorted(
                        parse_qsl(
                            url.query, keep_blank_values=True, errors="surrogateescape"
                        ),
                        key=lambda pair: pair[0],
                    )
                    path = (
                        ["requested-search"]
                        if url.path == urlsplit(request_url).path
                        else url.path
                    )
                    target = [path, query]
                else:
                    target = ["opaque page target"]
                links.append(["navigation", {**link, "url": target}])
                continue
        links.append(["original", link])
    return {**resource, "link": sorted(links, key=json_key)}


def json_key(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


def named_parameters(body, operation):
    if (
        not operation.endswith(("/$lookup", "/$validate-code", "/$batch-validate-code"))
        or body.get("resourceType") != "Parameters"
    ):
        return body
    params = body.get("parameter")
    if not isinstance(params, list) or not all(
        isinstance(p, dict) and isinstance(p.get("name"), str) for p in params
    ):
        return body
    # Stable sort retains every repeated name in order, including validation results.
    ordered = []
    for p in sorted(params, key=lambda item: item["name"]):
        if p["name"] == "validation" and isinstance(p.get("resource"), dict):
            p = {**p, "resource": named_parameters(p["resource"], operation)}
        ordered.append(p)
    return {**body, "parameter": ordered}


def diagnostic_locations(resource):
    """Discard redundant R4 issue paths only when expression retains every path."""
    if not isinstance(resource, dict):
        return resource
    result = dict(resource)
    if resource.get("resourceType") == "OperationOutcome" and isinstance(resource.get("issue"), list):
        issues = []
        for issue in resource["issue"]:
            if isinstance(issue, dict):
                paths = issue.get("location")
                if (isinstance(paths, list) and paths and paths == issue.get("expression")
                        and all(isinstance(path, str) and path for path in paths)
                        and "_location" not in issue):
                    issue = {k: v for k, v in issue.items() if k != "location"}
            issues.append(issue)
        result["issue"] = issues
    if isinstance(resource.get("contained"), list):
        result["contained"] = [diagnostic_locations(r) for r in resource["contained"]]
    key = {"Parameters": "parameter", "Bundle": "entry"}.get(resource.get("resourceType"))
    if key and isinstance(resource.get(key), list):
        result[key] = [
            {**p, "resource": diagnostic_locations(p["resource"])}
            if isinstance(p, dict) and "resource" in p else p for p in resource[key]
        ]
    return result


def empty_search_entries(resource, operation):
    if (operation.endswith("?search") and resource.get("resourceType") == "Bundle"
            and resource.get("type") == "searchset" and resource.get("total") == 0
            and resource.get("entry") == []):
        return {k: v for k, v in resource.items() if k != "entry"}
    return resource


def strict_body(body, operation, request_url):
    return diagnostic_locations(named_parameters(empty_search_entries(search_navigation(body, operation, request_url), operation), operation))


def unordered_contains(node):
    rows = node.get("contains")
    if not isinstance(rows, list) or not all(isinstance(r, dict) for r in rows):
        return node
    rows = sorted((unordered_contains(row) for row in rows), key=json_key)
    return {**node, "contains": rows}


def without_validation_trace(body):
    if body.get("resourceType") != "Parameters" or not isinstance(body.get("parameter"), list):
        return body
    params = []
    for p in body["parameter"]:
        if isinstance(p, dict):
            if set(p) == {"name", "valueString"} and p["name"] == "diagnostics" and isinstance(p["valueString"], str):
                lines = p["valueString"].splitlines()
                if (len(lines) >= 3 and re.fullmatch(r"0 0 *: start", lines[0])
                        and re.fullmatch(r"\d+ \d+ *: tx-op", lines[1])
                        and all(re.fullmatch(r"\d+ \d+ *: .+", line) for line in lines[2:])):
                    continue
            if p.get("name") == "validation" and isinstance(p.get("resource"), dict):
                p = {**p, "resource": without_validation_trace(p["resource"])}
        params.append(p)
    return {**body, "parameter": params}


def relax(body, operation, rule):
    if rule == "validation-execution-trace" and operation.endswith(("/$validate-code", "/$batch-validate-code")):
        return without_validation_trace(body)
    if rule == "expansion-sibling-order" and operation == "ValueSet/$expand":
        if body.get("resourceType") == "ValueSet" and isinstance(
            body.get("expansion"), dict
        ):
            return {**body, "expansion": unordered_contains(body["expansion"])}
    if rule == "optional-boundary-links" and operation.endswith("?search"):
        if body.get("type") == "searchset" and isinstance(body.get("link"), list):

            def optional(link):
                return (
                    isinstance(link, list)
                    and len(link) == 2
                    and link[0] == "navigation"
                    and set(link[1]) == {"relation", "url"}
                    and link[1]["relation"] in ("first", "last")
                )

            return {
                **body,
                "link": [link for link in body["link"] if not optional(link)],
            }
    return body


TOLERANCES = (
    "optional-boundary-links",
    "expansion-sibling-order",
    "validation-execution-trace",
    "resolved-coding-version-echo",
)


def add_tolerances(parser):
    parser.add_argument(
        "--tolerate",
        action="append",
        choices=TOLERANCES,
        default=[],
        help="Enable a named relaxation. Repeat for additional rules.",
    )


def param(resource, name, field):
    matches = [
        p[field]
        for p in resource.get("parameter", [])
        if p.get("name") == name and field in p
    ]
    return matches[0] if len(matches) == 1 else None


def echo_gap(original, left, right):
    request = param(
        original.get("req_body") or {}, "codeableConcept", "valueCodeableConcept"
    )
    reference = param(left, "codeableConcept", "valueCodeableConcept")
    version = param(left, "version", "valueString")
    system = param(left, "system", "valueUri")
    code = param(left, "code", "valueCode")
    if (
        json_key(request) != json_key(reference)
        or not isinstance(reference, dict)
        or not all(isinstance(v, str) and v for v in (system, code, version))
    ):
        return False
    if result_flag(left) is not True:
        return False

    def insert_resolved_version(body):
        for p in body.get("parameter", []):
            if p.get("name") == "codeableConcept":
                for c in p.get("valueCodeableConcept", {}).get("coding", []):
                    if c.get("system") == system and c.get("code") == code:
                        c.setdefault("version", version)

    # The capture preserves the request echo exactly. This rule admits only an
    # additional copy of the separately reported resolved version.
    projected = deepcopy(left)
    insert_resolved_version(projected)
    return json_key(projected) == json_key(right) and json_key(left) != json_key(right)


def comparison_verdict(
    left,
    right,
    operation,
    request_url,
    same_status,
    tolerances=(),
    candidate_url=None,
    original=None,
):
    """Return strict match, tagged tolerance or mismatch for original wire bodies."""
    if not same_status:
        return "mismatch", []
    a, b = canonical(left, operation), canonical(right, operation)
    if json_key(a) == json_key(b):
        return "match", []
    a, b = search_navigation(a, operation, request_url), search_navigation(
        b, operation, candidate_url or request_url
    )
    if json_key(a) == json_key(b):
        return "match", ["search-navigation"]
    a, b = empty_search_entries(a, operation), empty_search_entries(b, operation)
    if json_key(a) == json_key(b):
        return "match", ["empty-search-entries"]
    a, b = named_parameters(a, operation), named_parameters(b, operation)
    if json_key(a) == json_key(b):
        return "match", ["parameter-name-order"]
    a, b = diagnostic_locations(a), diagnostic_locations(b)
    if json_key(a) == json_key(b):
        return "match", ["redundant-issue-location"]
    applied = []
    for rule in TOLERANCES:
        if rule not in tolerances:
            continue
        if rule == "resolved-coding-version-echo":
            if operation.endswith("/$validate-code") and original and echo_gap(original, a, b):
                return "tolerated", [*applied, rule]
            continue
        new_a, new_b = relax(a, operation, rule), relax(b, operation, rule)
        if new_a != a or new_b != b:
            applied.append(rule)
            a, b = new_a, new_b
            if json_key(a) == json_key(b):
                return "tolerated", applied
    return "mismatch", []


def result_flag(resource):
    if not isinstance(resource, dict):
        return None
    return next(
        (
            parameter.get("valueBoolean")
            for parameter in resource.get("parameter", [])
            if parameter.get("name") == "result"
        ),
        None,
    )


def batch_entries(resource):
    if not isinstance(resource, dict):
        return []
    return [
        parameter.get("resource")
        for parameter in resource.get("parameter", [])
        if parameter.get("name") == "validation"
    ]


def comparison(run, transcripts, build_list, tolerances=()):
    originals = {}
    for build in build_list.read_text(encoding="utf-8").splitlines():
        if not build.strip():
            continue
        file = transcripts / f"{build.strip().replace('/', '_')}.ndjson.gz"
        for record in ndjson(file):
            originals[f"{record['bid']}#{record['seq']}"] = record

    replay_target = json.loads((run / "meta.json").read_text())["target"]
    bodies = {row["n"]: row["body"] for row in ndjson(run / "responses.ndjson.gz")}
    rows = collections.defaultdict(collections.Counter)
    latencies = collections.defaultdict(list)
    skips = collections.Counter()
    rules = collections.Counter()
    for call in ndjson(run / "results.ndjson"):
        if "skip" in call:
            skips[call["skip"]] += 1
            continue
        operation = call["op"]
        result = rows[operation]
        result["calls"] += 1
        result[f"http_{call['status']}"] += 1
        original = originals[call["src"]]
        same_status = call["status"] == original["status"]
        result["match_status"] += same_status
        left = original.get("resp_body")
        right = bodies.get(call["n"])
        if (
            isinstance(left, dict)
            and isinstance(right, dict)
            and not original.get("resp_truncated")
        ):
            result["comparable_body"] += 1
            verdict, tags = comparison_verdict(
                left,
                right,
                operation,
                original["url"],
                same_status,
                tolerances,
                candidate_url=urljoin(replay_target, call["path"]),
                original=original,
            )
            result["match_status_and_body"] += verdict == "match"
            result["tolerated"] += verdict == "tolerated"
            result["mismatch"] += verdict == "mismatch"
            rules.update(tags)
            if operation.endswith("/$validate-code") and isinstance(
                (expected := result_flag(left)), bool
            ):
                result["recorded_result_flags"] += 1
                result["match_result_flags"] += expected == result_flag(right)
            if operation.endswith("/$batch-validate-code"):
                candidate_entries = batch_entries(right)
                expected_entries = batch_entries(left)
                result["recorded_batch_entries"] += len(expected_entries)
                for expected, candidate in zip(expected_entries, candidate_entries):
                    if isinstance((flag := result_flag(expected)), bool):
                        result["recorded_result_flags"] += 1
                        result["match_result_flags"] += flag == result_flag(candidate)
        if (ms := call["wall_ms"]) is not None:
            latencies[operation].append(ms)

    def quantile(samples, proportion):
        if samples:
            return sorted(samples)[int((len(samples) - 1) * proportion)]
        return None

    results = {
        operation: {
            **counter,
            **{
                f"p{p}_ms": quantile(latencies[operation], p / 100)
                for p in (50, 95, 99)
            },
        }
        for operation, counter in sorted(rows.items())
    }
    print(
        json.dumps(
            {
                "skips": skips,
                "operations": results,
                "tolerances": sorted(set(tolerances)),
                "rule_counts": rules,
            },
            indent=2,
            sort_keys=True,
        )
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    send = commands.add_parser("capture")
    send.add_argument("harness", type=Path)
    send.add_argument("replay_args", nargs=argparse.REMAINDER)
    compare = commands.add_parser("compare")
    compare.add_argument("run", type=Path)
    compare.add_argument("transcripts", type=Path)
    compare.add_argument("build_list", type=Path)
    add_tolerances(compare)
    args = parser.parse_args()
    if args.command == "capture":
        capture(args.harness, args.replay_args)
    else:
        comparison(args.run, args.transcripts, args.build_list, args.tolerate)


if __name__ == "__main__":
    main()
