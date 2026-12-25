"""Measure a reconstructed Publisher upload against a local Linux R4 server.

Use a fresh process per run and disable answer reuse. Sample current RSS since
startup's high water mark can dwarf the transient cost of the request.
"""

import argparse
import hashlib
from http.client import HTTPConnection
import json
from pathlib import Path
import threading
import time

from traffic_paths import describe, medication_upload, request, session, target


def memory(pid):
    fields = {}
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        name, _, rest = line.partition(":")
        if name in ("VmRSS", "RssAnon"):
            fields[name] = int(rest.split()[0]) / 1024
    return fields


def measure(pid, conn, cid, name, url, payload):
    # Linux process CPU clock, across all server threads.
    clock = (~pid << 3) | 2
    samples = [memory(pid)]
    done = threading.Event()

    def sample():
        while not done.wait(0.005):
            samples.append(memory(pid))

    sampler = threading.Thread(target=sample)
    sampler.start()
    try:
        start = time.clock_gettime_ns(clock)
        status, data, wall = request(conn, url, payload, cid)
        cpu = (time.clock_gettime_ns(clock) - start) / 1e6
    finally:
        done.set()
        sampler.join()
    samples.append(memory(pid))
    result = describe(status, data)
    result.update(
        case=name,
        ms=wall,
        cpu_ms=cpu,
        samples=len(samples),
        request=hashlib.sha256(url.encode() + (payload or b"")).hexdigest(),
        bytes_sent=len(payload or b""),
    )
    for field, key in (("VmRSS", "rss"), ("RssAnon", "anon")):
        values = [s[field] for s in samples]
        result[key + "_mib"] = dict(
            before=values[0],
            peak=max(values),
            delta=max(values) - values[0],
            after=values[-1],
        )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--port", type=int, default=19783)
    parser.add_argument("--reference", type=Path)
    parser.add_argument(
        "--package",
        type=Path,
        default=Path.home() / ".fhir/packages/us.nlm.vsac#0.19.0/package",
    )
    args = parser.parse_args()
    body = medication_upload(args.package)
    url = target("ValueSet/$expand", {})
    child = target(
        "ValueSet/$expand",
        dict(
            url="http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.5",
            valueSetVersion="20240606",
            count=10,
        ),
    )
    cases = [
        ("first", url, body, 1000),
        ("repeat", url, body, 1000),
        ("child", child, None, 10),
    ]
    reference = {}
    if args.reference:
        reference = {
            r["case"]: r
            for r in map(json.loads, args.reference.read_text().splitlines())
        }
    conn = HTTPConnection("127.0.0.1", args.port, timeout=120)
    cid = session(conn)

    def control(mode):
        status, data, _ = request(
            conn,
            "/r4/$cache-control?mode=" + mode,
            b'{"resourceType":"Parameters","parameter":[]}',
            cid,
        )
        if status != 200:
            raise RuntimeError(f"cache {mode} failed ({status})")
        return data

    try:
        first = None
        for name, path, payload, expected in cases:
            result = measure(args.pid, conn, cid, name, path, payload)
            params = json.loads(control("check"))["parameter"]
            result["cached"] = next(
                p["valueUnsignedInt"] for p in params if p["name"] == "resource-count"
            )
            print(json.dumps(result), flush=True)
            if result.get("rows") != expected or result["cached"] != 3:
                raise RuntimeError(f"{name} unexpected expansion or session count")
            if name == "first":
                first = result["digest"]
            if name == "repeat" and first != result["digest"]:
                raise RuntimeError("repeat response changed")
            if args.reference and any(
                reference[name][k] != result[k]
                for k in ("request", "status", "digest", "cached")
            ):
                raise RuntimeError(f"{name} differs from reference")
    finally:
        control("end")
        conn.close()


if __name__ == "__main__":
    main()
