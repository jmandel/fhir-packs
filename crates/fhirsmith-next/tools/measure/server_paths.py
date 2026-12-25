"""Paired Linux HTTP measurements of server changes. Run under heavy.lock.

Pass a replay manifest (loopback, in-memory sessions), a new output directory,
and two or more release binaries, starting with the reference build.
"""

import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import time

from run_matrix import loadavg, proc_memory, sha256, wait_for
from table import span


def params(*items):
    return {"resourceType": "Parameters", "parameter": items}


def param(name, key, value):
    return {"name": name, key: value}


def cases():
    system = "http://example.org/bench"
    cs = {
        "resourceType": "CodeSystem",
        "url": system,
        "status": "active",
        "content": "complete",
        "concept": [{"code": str(i), "display": f"Item {i}"} for i in range(512)],
    }
    entries = [
        param("validation", "resource", params(param("code", "valueCode", str(i))))
        for i in range(100)
    ]
    yield "batch", "CodeSystem/$batch-validate-code", params(
        param("url", "valueUri", system), param("tx-resource", "resource", cs), *entries
    )
    loinc = "http://loinc.org"
    coding = [param("system", "valueUri", loinc), param("code", "valueCode", "718-7")]
    yield "lookup", "CodeSystem/$lookup", params(
        *coding, param("codeSystem", "resource", cs)
    )
    yield "validate", "CodeSystem/$validate-code", params(*coding)
    yield "diagnostics", "CodeSystem/$validate-code", params(
        param(
            "codeableConcept",
            "valueCodeableConcept",
            {
                "coding": [
                    {"system": loinc, "code": "718-7", "display": "incorrect"},
                    {"system": loinc, "code": "missing-1234"},
                    {"system": "http://example.org/unknown", "code": "unknown"},
                ]
            },
        )
    )
    for name, url, option in [
        (
            "properties",
            "http://id.who.int/icd/release/11/mms",
            param("property", "valueCode", "*"),
        ),
        ("designations", loinc, param("includeDesignations", "valueBoolean", True)),
    ]:
        vs = {
            "resourceType": "ValueSet",
            "status": "active",
            "compose": {"include": [{"system": url}]},
        }
        yield name, "ValueSet/$expand", params(
            param("valueSet", "resource", vs),
            param("count", "valueInteger", 256),
            param("excludeNested", "valueBoolean", True),
            option,
        )


def digest(name, status, body):
    data = json.loads(body)
    if status != 200:
        raise ValueError((name, status, body[:500]))
    if "expansion" in data:
        exp = data["expansion"]
        for key in ("timestamp", "identifier"):
            exp.pop(key, None)
        rows = exp["contains"]
        if name == "properties":
            present = any(
                ext["url"].endswith("ValueSet.expansion.contains.property")
                for row in rows
                for ext in row.get("extension", [])
            )
        else:
            present = any(row.get("designation") for row in rows)
        valid = len(rows) == 256 and present
    else:
        items = data["parameter"]
        if name == "batch":
            valid = len(items) == 100 and all(
                p["resource"]["parameter"][0].get("valueBoolean") is True for p in items
            )
        elif name == "diagnostics":
            valid = any(
                p["name"] == "result" and p.get("valueBoolean") is False for p in items
            ) and any(
                p["name"] == "issues" and len(p["resource"]["issue"]) >= 2
                for p in items
            )
        elif name == "lookup":
            valid = any(p["name"] == "display" and p.get("valueString") for p in items)
        else:
            valid = items[0].get("valueBoolean") is True
    if not valid:
        raise ValueError((name, body[:500]))
    return hashlib.sha256(json.dumps(data, separators=(",", ":")).encode()).hexdigest()


def settle(pid):
    """Keep package warming and asynchronous edition checks out of timed cells."""
    start = time.monotonic()
    clock = (~pid << 3) | 2
    quiet = 0
    while time.monotonic() - start < 90:
        cpu = time.clock_gettime(clock)
        time.sleep(0.25)
        quiet = quiet + 1 if time.clock_gettime(clock) - cpu < 0.025 else 0
        if quiet >= 3:
            return time.monotonic() - start
    raise TimeoutError("server still busy after startup")


def measure(conn, pid, request, reference, seconds):
    name, path, payload = request
    # Linux process CPU clock (CPUCLOCK_SCHED) includes all the server threads.
    clock = (~pid << 3) | 2
    samples = []
    start = time.monotonic()
    cpu = time.clock_gettime(clock)
    while True:
        t = time.monotonic()
        conn.request(
            "POST", "/r4/" + path, payload, {"Content-Type": "application/fhir+json"}
        )
        res = conn.getresponse()
        body = res.read()
        samples.append((time.monotonic() - t) * 1000)
        answer = digest(name, res.status, body)
        if reference.setdefault(name, answer) != answer:
            raise ValueError(f"{name} response differs from baseline")
        if time.monotonic() - start >= seconds:
            break
    return dict(
        case=name,
        category="negative" if name == "diagnostics" else "full",
        count=len(samples),
        digest=answer,
        elapsed=time.monotonic() - start,
        request=hashlib.sha256(path.encode() + payload).hexdigest(),
        cpu_ms=(time.clock_gettime(clock) - cpu) * 1000 / len(samples),
        wall_ms=sum(samples) / len(samples),
    )


def run(args, binary, repeat, reference, out):
    host, port = json.loads(args.manifest.read_text())["listen"].split(":")
    url = f"http://{host}:{port}"
    info = dict(
        binary=binary.name,
        sha256=sha256(binary),
        repeat=repeat,
        reuse=args.reuse,
        allocator="tikv-jemallocator",
        server_cpus=args.server_cpus,
        driver_cpu=args.driver_cpu,
        manifest=sha256(args.manifest),
        driver=sha256(__file__),
    )
    cmd = [
        "taskset",
        "-c",
        args.server_cpus,
        str(binary.resolve()),
        "--manifest",
        str(args.manifest),
        "--answer-reuse",
        args.reuse,
    ]
    with (args.out / f"{binary.name}-{repeat}.log").open("x") as log:
        proc = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT)
        try:
            info["start_s"] = wait_for(
                url + "/r4/metadata", 60, lambda: proc.poll() is None
            )
            if info["start_s"] is None:
                raise RuntimeError(f"Startup failed, see {log.name}")
            info["settle_s"] = settle(proc.pid)
            info["idle"] = proc_memory(proc.pid)
            conn = http.client.HTTPConnection(host, int(port), timeout=30)
            for name, path, data in cases():
                request = name, path, json.dumps(data).encode()
                measure(conn, proc.pid, request, reference, 0.1)
                info["load"] = loadavg()
                cell = measure(conn, proc.pid, request, reference, args.seconds)
                print(
                    json.dumps(info | cell | proc_memory(proc.pid)),
                    file=out,
                    flush=True,
                )
            conn.request("GET", "/metrics/answer-reuse")
            (args.out / f"{binary.name}-{repeat}.json").write_bytes(
                conn.getresponse().read()
            )
            conn.close()
        finally:
            proc.terminate()
            proc.wait(timeout=15)


def report(path, binaries):
    records = [json.loads(line) for line in path.read_text().splitlines()]
    print(
        f"| R4, reuse {records[0]['reuse']} | "
        + " | ".join(b.name for b in binaries)
        + " |"
    )
    print("|---" * (len(binaries) + 1) + "|")
    for name, _, _ in cases():
        for metric in ("cpu_ms", "wall_ms"):
            print(
                f"| {name} {metric} | "
                + " | ".join(
                    span(
                        [
                            r[metric]
                            for r in records
                            if r["case"] == name and r["binary"] == b.name
                        ],
                        lambda v: f"{v:.3f}",
                    )
                    for b in binaries
                )
                + " |"
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("binaries", type=Path, nargs="+")
    parser.add_argument("--reuse", choices=["on", "off"], default="off")
    parser.add_argument("--seconds", type=float, default=1)
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--server-cpus", default="0-2")
    parser.add_argument("--driver-cpu", type=int, default=4)
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.driver_cpu})
    args.out.mkdir()
    reference = {}
    path = args.out / "raw.jsonl"
    with path.open("x") as out:
        for i in range(args.repeats):
            for binary in (
                args.binaries[i % len(args.binaries) :]
                + args.binaries[: i % len(args.binaries)]
            ):
                run(args, binary, i, reference, out)
    report(path, args.binaries)


if __name__ == "__main__":
    main()
