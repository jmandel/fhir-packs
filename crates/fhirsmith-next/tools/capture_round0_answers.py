"""Capture complete ordered-answer digests from the enumerated Round 0 request pool."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
from itertools import groupby
import re
import threading
from urllib.parse import urlsplit

import orjson


UUID = re.compile(r"urn:uuid:[\da-fA-F]{8}(?:-[\da-fA-F]{4}){3}-[\da-fA-F]{12}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("requests", type=argparse.FileType("rb"))
    parser.add_argument("base", help="FHIR root on a running benchmark server, e.g. http://127.0.0.1:8080/r4")
    parser.add_argument("out", type=argparse.FileType("xb"))
    parser.add_argument("--workers", type=int, default=12)
    args = parser.parse_args()
    base = urlsplit(args.base)
    if base.scheme != "http" or not base.hostname or base.query or base.fragment:
        parser.error("Expected an HTTP benchmark root with an optional path")
    origin = f"{base.scheme}://{base.netloc}".encode()
    local = threading.local()

    def capture(row):
        if not hasattr(local, "connection"):
            local.connection = http.client.HTTPConnection(base.hostname, base.port, timeout=100)
        wire = row["wire"]
        headers = {"accept": "application/fhir+json", **wire.get("headers", {}), "x-replay-id": row["src"]}
        local.connection.request(wire.get("method", "GET"), base.path.rstrip("/") + wire["path"], wire.get("body"), headers)
        reply = local.connection.getresponse()
        body = orjson.loads(reply.read().replace(origin, b"http://LOCAL"))
        if body.get("resourceType") == "ValueSet" and "expansion" in body:
            expansion = body["expansion"]
            if UUID.fullmatch(expansion.get("identifier", "")):
                expansion["identifier"] = "(generated UUID)"
            if "T" in expansion.get("timestamp", ""):
                expansion["timestamp"] = "(generated timestamp)"
        digest = hashlib.sha256(orjson.dumps(body, option=orjson.OPT_SORT_KEYS)).hexdigest()
        return {"src": row["src"], "case": row["case"], "status": reply.status, "digest": digest}

    with args.requests, args.out:
        for _, rows in groupby(map(orjson.loads, args.requests), key=lambda r: r["case"]):
            with ThreadPoolExecutor(args.workers) as pool:
                for row in pool.map(capture, rows):
                    args.out.write(orjson.dumps(row) + b"\n")


if __name__ == "__main__":
    main()
