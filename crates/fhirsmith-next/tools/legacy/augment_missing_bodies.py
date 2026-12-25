"""Compare missing German medication IG responses against the live R4 development server."""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from replay_r4_report import canonical, comparison_verdict, ndjson

BASE = "https://tx-dev.fhir.org/r4"
BUILD = "de.fhir.medication@beispiel-dezimalgenauigkeit~hl7germany"


def request(path, body=None, session=None):
    headers = {"Accept": "application/fhir+json"}
    if session:
        headers["X-Cache-Id"] = session
    data = None
    if body is not None:
        headers["Content-Type"] = "application/fhir+json"
        data = json.dumps(body, ensure_ascii=False).encode()
    try:
        response = urlopen(Request(BASE + "/" + path, data, headers), timeout=45)
    except HTTPError as error:
        response = error
    with response:
        result = json.load(response)
        if not isinstance(result, dict) or not result.get("resourceType"):
            raise ValueError(f"{path} returned a non-FHIR response")
        return response.status, result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    targets = {r["id"]: r for r in ndjson(args.run / "ledger.jsonl")
               if r["outcome"] == "body unavailable"}
    records = list(ndjson(args.run / "reference" / (BUILD + ".ndjson.gz")))
    by_seq = {r["seq"]: r for r in records}
    seqs = {int(key.split("#")[-1]) for key in targets}
    if not targets or set(targets) != {f"{BUILD}#{s}" for s in seqs}:
        raise ValueError("Expected missing calls only in the published German medication fixture")
    sessions = {by_seq[s]["req_headers"]["x-cache-id"] for s in seqs}
    if len(sessions) != 1:
        raise ValueError("Expected one source session")
    original_session = sessions.pop()
    start = next(r for r in records if "$cache-control?mode=start" in r["url"]
                 and any(p.get("valueId") == original_session
                         for p in (r.get("resp_body") or {}).get("parameter", [])))
    args.out.mkdir(parents=True, exist_ok=False)
    bodies = {r["n"]: r["body"] for r in ndjson(args.run / "candidate/responses.ndjson.gz")}
    status, meta = request("metadata")
    assert status == 200 and meta["fhirVersion"] == "4.0.1"
    report = {"at": datetime.now(timezone.utc).isoformat(), "endpoint": BASE,
              "software": meta.get("software"), "capability_version": meta.get("version"),
              "binary_sha256": (args.run / "binary.sha256").read_text().split()[0],
              "build": BUILD, "session_start_seq": start["seq"], "setups": [], "cases": []}
    status, opened = request("$cache-control?mode=start", start["req_body"])
    assert status == 200
    session = next(p["valueId"] for p in opened["parameter"] if p["name"] == "cache-id")
    advisory = {}
    try:
        for r in records:
            seq = r["seq"]
            if seq > max(seqs) or r["req_headers"].get("x-cache-id") != original_session:
                continue
            body = r.get("req_body") or {}
            setup = any(p.get("name") == "tx-resource" for p in body.get("parameter", []))
            if seq not in seqs and not setup:
                continue
            assert not r["req_truncated"] and r["method"] == "POST"
            url = r["url"].removeprefix("https://tx.fhir.org/r4/").rstrip("?")
            assert url in ("ValueSet/$validate-code", "CodeSystem/$validate-code")
            wire = json.loads(json.dumps(body))
            for part in wire["parameter"]:
                if part["name"] == "x-system-cache-id":
                    part["valueString"] = advisory.setdefault(part["valueString"], str(uuid4()))
            status, live = request(url, wire, session)
            (args.out / f"{seq}.json").write_text(json.dumps(live, ensure_ascii=False, indent=2))
            if setup:
                assert status == 200, (seq, status)
                report["setups"].append({"seq": seq, "status": status})
            if seq not in seqs:
                continue
            key = f"{BUILD}#{seq}"
            row = targets[key]
            candidate = bodies[row["n"]]
            verdict, tags = comparison_verdict(live, candidate, url, BASE + "/" + url,
                                                status == row["status"][1], original=r)
            def outcome(resource):
                return next((p.get("valueBoolean") for p in resource.get("parameter", [])
                             if p.get("name") == "result"), None)
            def fields(resource):
                d = {}
                for p in canonical(resource, url).get("parameter", []):
                    d.setdefault(p["name"], []).append(p)
                return d
            a, b = fields(live), fields(candidate)
            report["cases"].append({"seq": seq, "historical_status": row["status"][0],
                                    "live_status": status, "candidate_status": row["status"][1],
                                    "live_result": outcome(live), "candidate_result": outcome(candidate),
                                    "strict": verdict, "tags": tags,
                                    "different_parameters": sorted(k for k in a.keys() | b.keys() if a.get(k) != b.get(k)),
                                    "live_body_sha256": hashlib.sha256((args.out / f"{seq}.json").read_bytes()).hexdigest()})
    finally:
        status, _ = request("$cache-control?mode=end", {"resourceType":"Parameters"}, session)
        if status != 200:
            raise ValueError(f"Cache end returned {status}")
    assert len(report["cases"]) == len(targets)
    report["strict_counts"] = dict(Counter(c["strict"] for c in report["cases"]))
    (args.out / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2)+"\n")
    print(report["strict_counts"])


if __name__ == "__main__":
    main()
