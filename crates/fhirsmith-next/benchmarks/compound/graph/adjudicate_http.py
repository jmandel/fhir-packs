#!/usr/bin/env python3
"""Replay the concrete/type controls against any supplied R4 endpoint or a local Rust executable."""

import argparse, contextlib, json, sys
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--requests", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--endpoint")
    parser.add_argument("--repo", type=Path)
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--binary", type=Path)
    a = parser.parse_args()
    a.out.parent.mkdir(exist_ok=True, parents=True)
    with contextlib.ExitStack() as stack:
        if a.endpoint:
            root = a.endpoint.rstrip("/")
        else:
            sys.path.insert(0, str(a.repo / "tools"))
            import architecture_fixtures as af

            dest = a.out.parent / (a.out.stem + "-server")
            dest.mkdir(exist_ok=True)
            port = stack.enter_context(af.server(a.binary.absolute(), a.manifest, dest))
            root = f"http://127.0.0.1:{port}/r4"
        results = {}
        for case in json.loads(a.requests.read_text()):
            req = Request(
                root + "/ValueSet/$expand",
                data=json.dumps(case["body"]).encode(),
                headers={
                    "Content-Type": "application/fhir+json",
                    "Accept": "application/fhir+json",
                    "User-Agent": "FHIRsmith graph type differential",
                },
            )
            try:
                try:
                    r = urlopen(req, timeout=12)
                except HTTPError as e:
                    r = e
                with r:
                    status = r.status
                    raw = r.read()
                    try:
                        body = json.loads(raw)
                    except ValueError:
                        body = raw.decode(errors="replace")[:2048]
                    results[case["id"]] = dict(status=status, body=body)
            except OSError as e:
                results[case["id"]] = dict(transport_error=str(e))
            a.out.write_text(json.dumps(results, indent=1))
            if "transport_error" in results[case["id"]]:
                break


if __name__ == "__main__":
    main()
