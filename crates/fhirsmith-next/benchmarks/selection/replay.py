"""Replay selection fixtures serially, retaining the exact request hash, response body and HTTP latency."""
import argparse
import hashlib
import http.client
import json
import time
from pathlib import Path
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("endpoint", help="FHIR base URL, e.g. http://localhost:3000/r4")
    parser.add_argument("out", type=Path)
    parser.add_argument("--timing", action="store_true", help="one unseen request per term at offset=0,count=5")
    args = parser.parse_args()
    endpoint = urlsplit(args.endpoint)
    connection = (http.client.HTTPSConnection if endpoint.scheme == "https" else http.client.HTTPConnection)(
        endpoint.netloc, timeout=120)
    out = args.out / "answers"
    out.mkdir(parents=True, exist_ok=True)
    with (args.out / "capture.jsonl").open("w") as ledger:
        for fixture in sorted(args.fixtures.glob("*.json")):
            windows = [(0, 5)] if args.timing else [(0, 1000), (0, 5), (5, 5), (0, 0)]
            for offset, count in windows:
                params = json.loads(fixture.read_bytes())
                params["parameter"].extend({"name": k, "valueInteger": v} for k, v in (("offset", offset), ("count", count)))
                body = json.dumps(params, separators=(",", ":")).encode()
                start = time.perf_counter_ns()
                connection.request("POST", endpoint.path + "/ValueSet/$expand", body,
                                   {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"})
                response = connection.getresponse()
                raw = response.read()
                ms = (time.perf_counter_ns() - start) / 1e6
                resource = json.loads(raw)
                expansion = resource.get("expansion", {})
                rows = expansion.get("contains", [])
                (out / f"{fixture.stem}-o{offset}-c{count}.json").write_bytes(raw)
                print(json.dumps(dict(fixture=fixture.stem, offset=offset, count=count, http=response.status,
                    rows=len(rows), total=expansion.get("total"), ms=ms, request_sha256=hashlib.sha256(body).hexdigest())),
                    file=ledger, flush=True)
                if count == 1000 and len(rows) == count and expansion.get("total", offset + count + 1) > offset + count:
                    windows.append((offset + count, count))
    connection.close()


if __name__ == "__main__":
    main()
