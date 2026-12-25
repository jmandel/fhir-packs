#!/usr/bin/env python3
"""A loopback stand-in for the NLM VSAC FHIR API, for tests and side-by-side runs.

It answers the requests FHIRsmith's VSAC sync (tx/vs/vs-vsac.js) and
tools/vsac_snapshot.py make, the way https://cts.nlm.nih.gov/fhir does:

- ``ValueSet?_offset=&_count=&_elements=``: the current version of each URL, paged,
  with ``next`` links spelled ``http://<host>/fhir/res/ValueSet?...`` as VSAC spells them;
- ``ValueSet?url=``: every version of one URL, newest first, 100 to a page;
- ``res/ValueSet/?_lastUpdated=ge<instant>``: the versions changed since then;
- ``ValueSet/<id>``: one version by its id (``<oid>-<version>``), or the current one by OID.

Each Bundle carries ``meta.lastUpdated`` (the server's clock). Requests without the
configured Basic credential get 401. ``python3 tools/vsac_mock.py DIR --port N`` serves
the ValueSet files of DIR (a snapshot's ``package/`` works) until stopped.
"""

import argparse
import base64
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading
from urllib.parse import parse_qsl, urlencode, urlsplit


class MockVSAC:
    def __init__(self, valuesets=(), api_key="test-key", now=None):
        self.versions = {}  # url -> {version: resource}
        self.api_key = api_key
        self.now = now or "2026-11-25T12:00:00.000-05:00"
        self.requests = []
        self.failures = {}  # path+query prefix -> [status, remaining]
        self.lock = threading.Lock()
        for vs in valuesets:
            self.put(vs)

    def put(self, vs):
        self.versions.setdefault(vs["url"], {})[vs["version"]] = vs

    def fail(self, prefix, status=500, times=1):
        self.failures[prefix] = [status, times]

    def current(self):
        return [max(v.items())[1] for _, v in sorted(self.versions.items())]

    def bundle(self, host, path, query, resources, offset, count):
        page = resources[offset : offset + count]
        links = [{"relation": "self", "url": f"http://{host}/fhir/res/{path}?{urlencode(query)}"}]
        if offset + count < len(resources):
            following = [(k, v) for k, v in query if k not in ("_offset", "_count")]
            following += [("_offset", offset + count), ("_count", count)]
            links.append(
                {"relation": "next", "url": f"http://{host}/fhir/res/{path}?{urlencode(following)}"}
            )
        return {
            "resourceType": "Bundle",
            "meta": {"lastUpdated": self.now},
            "type": "searchset",
            "total": len(resources),
            "link": links,
            "entry": [{"fullUrl": f"http://{host}/fhir/ValueSet/{r['id']}", "resource": r} for r in page],
        }

    def answer(self, host, target, authorization):
        with self.lock:
            self.requests.append(target)
            for prefix, failure in self.failures.items():
                if target.startswith(prefix) and failure[1] > 0:
                    failure[1] -= 1
                    return failure[0], {"resourceType": "OperationOutcome"}
        expected = "Basic " + base64.b64encode(f"apikey:{self.api_key}".encode()).decode()
        if authorization != expected:
            return 401, {"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "login"}]}
        parts = urlsplit(target)
        path = parts.path
        for prefix in ("/fhir/res/", "/fhir/"):
            if path.startswith(prefix):
                path = path[len(prefix) :].rstrip("/")
                break
        query = parse_qsl(parts.query)
        params = dict(query)
        offset, count = int(params.get("_offset", 0)), int(params.get("_count", 100))
        if path == "ValueSet":
            if "url" in params:
                found = sorted(self.versions.get(params["url"], {}).values(), key=lambda r: r["version"], reverse=True)
                return 200, self.bundle(host, path, query, found, offset, count)
            resources = self.current()
            if "_lastUpdated" in params:
                since = params["_lastUpdated"].removeprefix("ge")
                resources = [
                    r
                    for v in self.versions.values()
                    for r in v.values()
                    if instant(r.get("meta", {}).get("lastUpdated", "1970-01-01T00:00:00Z")) >= instant(since)
                ]
            if "_elements" in params:
                keep = {"resourceType", "meta", *params["_elements"].split(",")}
                resources = [{k: v for k, v in r.items() if k in keep} for r in resources]
            return 200, self.bundle(host, path, query, resources, offset, count)
        if path.startswith("ValueSet/"):
            wanted = path.split("/", 1)[1]
            for url, versions in self.versions.items():
                for version, r in versions.items():
                    if r["id"] == wanted:
                        return 200, r
                if url.rsplit("/", 1)[-1] == wanted:
                    return 200, {**max(versions.items())[1], "id": wanted}
        return 404, {"resourceType": "OperationOutcome"}

    def serve(self, port=0):
        mock = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                status, body = mock.answer(self.headers.get("Host"), self.path, self.headers.get("Authorization"))
                data = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/fhir+json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        return server, f"http://127.0.0.1:{server.server_address[1]}/fhir"


def instant(text):
    return datetime.fromisoformat(text.replace("Z", "+00:00")).astimezone(timezone.utc)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("directory", type=Path, help="a directory of ValueSet JSON files")
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--api-key", default="test-key", help="the credential the mock accepts (not a real key)")
    args = parser.parse_args()
    resources = [json.loads(p.read_text()) for p in sorted(args.directory.glob("ValueSet-*.json"))]
    server, base = MockVSAC(resources, args.api_key).serve(args.port)
    print(f"mock VSAC with {len(resources)} value set versions at {base}", flush=True)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        server.shutdown()


if __name__ == "__main__":
    main()
