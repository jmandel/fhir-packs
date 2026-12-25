"""Replay Belgian Publisher #116 with the three recoverable upload dependencies."""

import argparse
import gzip
import hashlib
import json
import tarfile
from pathlib import Path
from urllib.request import Request, urlopen

PACKAGE_SHA256 = "fa57624529c0a4a188a2c4055f5cd3b079554ec3b7a3e7e9773e38b1aa7edd8e"
MEMBERS = (
    "ValueSet-be-vs-pss-qsi-indication",
    "CodeSystem-be-cs-pss-qsi-indications",
    "ValueSet-be-vs-diagnostic-imaging-condition",
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--base", default="http://127.0.0.1:19730/r4")
    parser.add_argument("--transcript", type=Path, default=Path(
        "../.agent-scratch/igcorpus/corpus/calls/"
        "inami.fhir.be.ereferral@release-3.0.0~hl7-be.ndjson.gz"
    ))
    args = parser.parse_args()
    if hashlib.sha256(args.package.read_bytes()).hexdigest() != PACKAGE_SHA256:
        parser.error("Package SHA-256 differs from the recorded Belgian release artifact")
    with tarfile.open(args.package, "r:gz") as archive:
        resources = [json.load(archive.extractfile(f"package/{name}.json")) for name in MEMBERS]
    with gzip.open(args.transcript, "rt") as stream:
        case = next(row for row in map(json.loads, stream) if row["seq"] == 116)
    expected = case["resp_body"]["expansion"]
    params = [p for p in case["req_body"]["parameter"] if p["name"] != "x-system-cache-id"]
    base = args.base.rstrip("/")
    with urlopen(base + "/$cache-control?mode=start", timeout=30) as response:
        session = json.load(response)["parameter"][0]["valueId"]
    headers = {"X-Cache-Id": session, "Content-Type": "application/fhir+json"}
    try:
        upload = [{"name": "tx-resource", "resource": r} for r in resources]
        for label, supplied in (("upload", upload), ("reuse", [])):
            body = {"resourceType": "Parameters", "parameter": params + supplied}
            request = Request(base + "/ValueSet/$expand", json.dumps(body).encode(), headers)
            with urlopen(request, timeout=60) as response:
                actual = json.load(response)["expansion"]
            if any(actual[key] != expected[key] for key in ("total", "contains")):
                raise ValueError(f"{label} differs from the recorded total or ordered rows")
            print(f"{label} matched total {actual['total']} and {len(actual['contains'])} ordered rows")
    finally:
        with urlopen(Request(base + "/$cache-control?mode=end", headers=headers), timeout=30):
            pass


if __name__ == "__main__":
    main()
