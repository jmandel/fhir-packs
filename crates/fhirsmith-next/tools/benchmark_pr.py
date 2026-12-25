"""Paired base/head HTTP benchmarks using a generated, licence-free edition."""

import argparse
import contextlib
import hashlib
import http.client
import json
from pathlib import Path
import re
import sqlite3
from statistics import median
import subprocess
import time
from urllib.parse import urlencode

SYSTEM = "http://www.ama-assn.org/go/cpt"
CODES = [f"synthetic-{i:03d}" for i in range(301)]


def create_edition(path, tx_import):
    # Written in FHIRsmith's CPT database schema, then converted to tx-terminology/1 with
    # `tx-import convert cpt` (the server reads only that format). All codes and descriptions
    # are synthetic.
    source = path.with_name("synthetic-source.db")
    with sqlite3.connect(source) as db:
        db.executescript("""
            CREATE TABLE Information(name TEXT PRIMARY KEY, value TEXT);
            INSERT INTO Information VALUES ('version','synthetic');
            CREATE TABLE Concepts(code TEXT UNIQUE, modifier INTEGER);
            CREATE TABLE Designations(code TEXT, type TEXT, value TEXT);
            CREATE INDEX designation_code ON Designations(code);
            CREATE TABLE Properties(code TEXT, name TEXT, value TEXT);
            CREATE INDEX property_code ON Properties(code);
        """)
        db.executemany("INSERT INTO Concepts VALUES (?,0)", ((c,) for c in CODES))
        db.executemany(
            "INSERT INTO Designations VALUES (?,'display',?)",
            ((c, f"Display for {c}") for c in CODES),
        )
    subprocess.run(
        [tx_import.resolve(), "convert", "cpt", source, path],
        check=True,
        stdout=subprocess.DEVNULL,
    )


@contextlib.contextmanager
def server(binary, manifest, log):
    with log.open("w") as output, subprocess.Popen(
        [binary.resolve(), "--manifest", manifest.resolve()],
        stderr=subprocess.PIPE,
        stdout=output,
        text=True,
    ) as proc:
        try:
            line = proc.stderr.readline()
            output.write(line)
            port = re.search(r"http://127\.0\.0\.1:(\d+)", line)
            if not port:
                raise RuntimeError(f"Service failed to start: {line}")
            with contextlib.closing(
                http.client.HTTPConnection("127.0.0.1", int(port[1]), timeout=15)
            ) as connection:
                yield connection
        finally:
            proc.terminate()
            proc.wait(timeout=10)
            proc.stderr.close()


def batch_input():
    return json.dumps(
        {
            "resourceType": "Parameters",
            "parameter": [
                {
                    "name": "validation",
                    "resource": {
                        "resourceType": "Parameters",
                        "parameter": [
                            {"name": "system", "valueUri": SYSTEM},
                            {"name": "code", "valueCode": c},
                            {"name": "display", "valueString": "Display for " + c},
                        ],
                    },
                }
                for c in CODES
            ],
        }
    ).encode()


def measure(http, name, payload):
    if name == "batch":
        method, path, body = "POST", "/r4/ValueSet/$batch-validate-code", payload
    else:
        query = urlencode({"system": SYSTEM, "code": CODES[0]})
        method, path, body = "GET", "/r4/CodeSystem/$lookup?" + query, None
    start = time.perf_counter_ns()
    http.request(
        method, path, body=body, headers={"Content-Type": "application/fhir+json"}
    )
    response = http.getresponse()
    raw = response.read()
    latency = (time.perf_counter_ns() - start) / 1e6
    if response.status != 200 or response.will_close:
        raise RuntimeError(
            f"{method} {path}: HTTP {response.status}, close={response.will_close}"
        )
    resource = json.loads(raw)
    parts = resource["parameter"]
    if name == "batch":
        if len(parts) != len(CODES):
            raise ValueError("Wrong number of batch results")
        for code, item in zip(CODES, parts):
            values = {p["name"]: p for p in item["resource"]["parameter"]}
            if (
                values["result"].get("valueBoolean") is not True
                or values["code"].get("valueCode") != code
            ):
                raise ValueError(f"Unexpected validation for {code}")
    elif not any(
        p.get("name") == "display" and p.get("valueString") == "Display for " + CODES[0]
        for p in parts
    ):
        raise ValueError("Unexpected lookup display")
    digest = hashlib.sha256(json.dumps(resource, sort_keys=True).encode()).hexdigest()
    return latency, digest


def markdown(report):
    lines = [
        "| Case | Base median, ms | Head median, ms | Median paired change | Gate |",
        "| --- | ---: | ---: | ---: | --- |",
    ]
    for name, result in report["cases"].items():
        lines.append(
            f"| {name} | {result['base_ms']:.3f} | {result['head_ms']:.3f} | "
            f"{result['paired_change']:+.1%} | {'pass' if result['passed'] else 'regression'} |"
        )
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--base", type=Path)
    ap.add_argument("--head", type=Path)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--render", type=Path, help="render an existing report and exit")
    ap.add_argument(
        "--tx-import",
        type=Path,
        help="the tx-import binary that converts the generated edition (default: beside --head)",
    )
    args = ap.parse_args()
    if args.render:
        print(markdown(json.loads(args.render.read_text())))
        return
    if not (args.base and args.head and args.out):
        ap.error("--base, --head and --out are required for measurement")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    create_edition(out / "synthetic.db", args.tx_import or args.head.parent / "tx-import")
    manifest = out / "manifest.json"
    manifest.write_text(
        json.dumps(
            {
                "listen": "127.0.0.1:0",
                "session_db": ":memory:",
                "workers": 2,
                "queue": 2,
                "editions": ["synthetic.db"],
            }
        )
    )
    binaries = {"base": args.base, "head": args.head}
    report = {
        "binary_sha256": {
            k: hashlib.sha256(v.read_bytes()).hexdigest() for k, v in binaries.items()
        },
        "pairs": [],
        "cases": {},
    }
    payload = batch_input()
    answers = {}
    for i in range(4):
        pair = {}
        for arm in (("base", "head") if i % 2 == 0 else ("head", "base")):
            with server(binaries[arm], manifest, out / f"{i}-{arm}.log") as http:
                pair[arm] = {}
                for name, count in (("lookup", 80), ("batch", 12)):
                    samples = []
                    for j in range(count + 2):
                        ms, digest = measure(http, name, payload)
                        if answers.setdefault(name, digest) != digest:
                            raise ValueError(f"{arm} {name}: complete response changed")
                        if j >= 2:
                            samples.append(ms)
                    pair[arm][name] = median(samples)
        report["pairs"].append(pair)
    for name, digest in answers.items():
        baseline, head = (
            [p[arm][name] for p in report["pairs"]] for arm in ("base", "head")
        )
        delta = median([h / b - 1 for h, b in zip(head, baseline)])
        ms = median([h - b for h, b in zip(head, baseline)])
        # Require both a relative and an absolute regression to absorb runner noise.
        report["cases"][name] = dict(
            base_ms=median(baseline),
            head_ms=median(head),
            paired_change=delta,
            passed=delta <= 0.25 or ms <= 0.15,
            response_sha256=digest,
        )
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(markdown(report))
    if not all(c["passed"] for c in report["cases"].values()):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
