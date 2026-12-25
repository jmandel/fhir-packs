"""Alternate the two Rust builds in both order modes on identical 30,000-code inputs."""
import argparse
import http.client
import json
import time
from pathlib import Path
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--control-off", required=True)
    parser.add_argument("--candidate-off", required=True)
    parser.add_argument("--control-on", required=True)
    parser.add_argument("--candidate-on", required=True)
    args = parser.parse_args()
    endpoints = {
        name: urlsplit(getattr(args, name))
        for name in ("control_off", "candidate_off", "control_on", "candidate_on")
    }
    conns = {name: http.client.HTTPConnection(url.netloc, timeout=120) for name, url in endpoints.items()}
    files = sorted(args.fixtures.glob("list-30000-nonempty--*.json"))
    assert len(files) == 20
    with args.out.open("w") as log:
        for trial in range(2):
            for i, path in enumerate(files if trial == 0 else reversed(files)):
                params = json.loads(path.read_bytes())
                params["parameter"].extend([
                    {"name": "offset", "valueInteger": 0}, {"name": "count", "valueInteger": 5},
                ])
                wire = json.dumps(params, separators=(",", ":")).encode()
                arms = list(conns)
                if i % 2:
                    arms = arms[2:] + arms[:2]
                if (i + trial) % 2:
                    arms.reverse()
                expected = {}
                for arm in arms:
                    connection = conns[arm]
                    start = time.perf_counter_ns()
                    connection.request("POST", endpoints[arm].path + "/ValueSet/$expand", wire, {
                        "Content-Type": "application/fhir+json", "Accept": "application/fhir+json",
                    })
                    resp = connection.getresponse()
                    raw = resp.read()
                    ms = (time.perf_counter_ns() - start) / 1e6
                    result = json.loads(raw)
                    ex = result["expansion"]
                    mode = arm.rsplit("_", 1)[1]
                    observed = (resp.status, ex.get("total"), ex.get("offset"), ex.get("contains", []))
                    assert resp.status == 200 and observed == expected.setdefault(mode, observed), (path.stem, arm)
                    print(json.dumps(dict(trial=trial, fixture=path.stem, arm=arm, ms=ms)), file=log, flush=True)
    for connection in conns.values():
        connection.close()


if __name__ == "__main__":
    main()
