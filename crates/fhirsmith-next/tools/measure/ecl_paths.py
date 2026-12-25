"""Measure one fresh local server's ECL requests in order, including first use.

Run the same sequence against a baseline first, then pass its JSONL as --reference.
Only the implicit ValueSet's generated date and expansion identifier/time vary.
"""

import argparse
import json
import time
from http.client import HTTPConnection
from pathlib import Path

from run_matrix import loadavg, proc_memory
from traffic_paths import describe, digest, paths, request, target


def probes():
    traffic = {k: (p, q) for k, p, q in paths() if "fhir_vs=ecl/" in q.get("url", "")}
    for name, (path, params) in traffic.items():
        yield name, target(path, params), 1
    for name in ("minus", "us-minus"):
        yield name + "-repeat", target(*traffic[name]), 100
    # Exercise cardinality and groups, which still need the general evaluator.
    for name, expr in [
        ("group", "<404684003:{363698007=*,116676008=*}"),
        ("group-repeat", "<404684003:{363698007=*,116676008=*}"),
        ("multiple", "<404684003:[2..*]363698007!=<<39057004"),
        ("many-values", "<404684003:363698007!=<<39057004"),
    ]:
        url = "http://snomed.info/sct?fhir_vs=ecl/" + expr
        yield name, target("ValueSet/$expand", dict(url=url, count=40)), 1
    yield "minus-after-group", target(*traffic["minus"]), 100


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=19783)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--reference", type=Path)
    args = parser.parse_args()
    expected = {}
    if args.reference:
        for line in args.reference.read_text().splitlines():
            row = json.loads(line)
            expected[row["case"]] = row["digest"]
    conn = HTTPConnection("127.0.0.1", args.port, timeout=60)
    clock = (~args.pid << 3) | 2
    for name, url, count in probes():
        samples = []
        load = loadavg()
        before = proc_memory(args.pid)
        cpu = time.clock_gettime(clock)
        for _ in range(count):
            status, body, ms = request(conn, url)
            result = describe(status, body)
            if status != 200 or "fields" not in result:
                raise ValueError((name, status, body[:300]))
            fields = result["fields"]
            fields.pop("date", None)
            answer = digest([url, fields, result["row_digest"]])
            if args.reference and name not in expected:
                raise ValueError(f"Missing baseline for {name}")
            if expected.setdefault(name, answer) != answer:
                raise ValueError(f"Response mismatch for {name}")
            samples.append(ms)
        cpu_ms = (time.clock_gettime(clock) - cpu) * 1000 / count
        after = proc_memory(args.pid)
        print(
            json.dumps(
                dict(
                    case=name,
                    digest=answer,
                    count=count,
                    category=result["category"],
                    total=result["total"],
                    rows=result["rows"],
                    load=load,
                    wall_ms=sum(samples) / count,
                    samples=samples,
                    cpu_ms=cpu_ms,
                    rss_delta=after["resident_mib"] - before["resident_mib"],
                    **after,
                )
            ),
            flush=True,
        )
    conn.close()


if __name__ == "__main__":
    main()
