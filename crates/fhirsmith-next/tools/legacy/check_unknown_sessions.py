"""Replay the original failed-cache Publisher calls against unknown and issued sessions."""

import argparse
import gzip
import json
from collections import Counter
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen


def request(base, path, session=None, body=None):
    headers = {"Content-Type": "application/fhir+json"}
    if session:
        headers["X-Cache-Id"] = session
    payload = json.dumps(body).encode() if body is not None else None
    try:
        response = urlopen(Request(base + path, payload, headers), timeout=60)
    except HTTPError as error:
        response = error
    with response:
        return response.status, json.load(response)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ledger", type=Path)
    parser.add_argument("--base", default="http://127.0.0.1:19730/r4")
    parser.add_argument("--transcripts", type=Path, default=Path("../.agent-scratch/igcorpus/corpus/calls"))
    args = parser.parse_args()
    base = args.base.rstrip("/")
    with args.ledger.open() as source:
        cases = {r["id"]: r for r in map(json.loads, source)
                 if r.get("reason") == "Historical cache rejection versus a replay-issued session"}
    if len(cases) != 21:
        raise ValueError(f"Expected 21 historical unknown-ID pairs, found {len(cases)}")
    issued = {}
    results = Counter()
    try:
        for chain in sorted({key.rsplit("#", 1)[0] for key in cases}):
            with gzip.open(args.transcripts / f"{chain}.ndjson.gz", "rt") as data:
                for call in map(json.loads, data):
                    key = f"{chain}#{call['seq']}"
                    if key not in cases:
                        continue
                    endpoint = urlsplit(call["url"])
                    path = endpoint.path.split("/r4/", 1)[1]
                    path = "/" + path + ("?" + endpoint.query if endpoint.query else "")
                    old_id = call["req_headers"]["x-cache-id"]
                    body = call["req_body"]
                    status, rejected = request(base, path, old_id, body)
                    issue = rejected["issue"][0]
                    original = call["resp_body"]["issue"][0]
                    if (status != call["status"] or issue["severity"] != original["severity"]
                            or issue["code"] != original["code"] or issue["details"]["coding"] != original["details"]["coding"]
                            or issue["extension"] != original["extension"]):
                        raise ValueError(f"{key}: wrong rejection for the original unknown ID")
                    if (chain, old_id) not in issued:
                        start, opened = request(base, "/$cache-control?mode=start")
                        if start != 200:
                            raise ValueError(f"{key}: could not open session")
                        issued[chain, old_id] = opened["parameter"][0]["valueId"]
                    status, response = request(base, path, issued[chain, old_id], body)
                    if (status != cases[key]["status"][1]
                            or any(c["code"] == "cache-id-unknown" for issue in response.get("issue", [])
                                   for c in issue.get("details", {}).get("coding", []))):
                        raise ValueError(f"{key}: issued session did not reproduce replay status ({status})")
                    results[status] += 1
    finally:
        for session in issued.values():
            request(base, "/$cache-control?mode=end", session)
    if sum(results.values()) != len(cases):
        raise ValueError("Missing original requests")
    print(f"All {len(cases)} unknown IDs returned historical typed rejections. Issued-session HTTP statuses: {dict(results)}")


if __name__ == "__main__":
    main()
