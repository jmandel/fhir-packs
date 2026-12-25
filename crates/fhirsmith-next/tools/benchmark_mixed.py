"""Bounded concurrent R4 answer, latency, admission, memory and recovery checks on Linux."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import gzip
import hashlib
import json
import math
from pathlib import Path
import platform
import shutil
import subprocess
import threading
import time
from urllib.error import URLError
from urllib.request import urlopen

from benchmark_release import ROOT, answer, call, configuration, digest, requests, snapshot


def ranks(samples):
    values = sorted(samples)
    return {f"p{p}": round(values[math.ceil(len(values) * p / 100) - 1], 2)
            for p in (50, 95, 99)} if values else {}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=ROOT.parents[1] / "target/release/fhirsmith-next")
    parser.add_argument("--seconds", type=float, default=60)
    parser.add_argument("--overload-seconds", type=float, default=10)
    parser.add_argument("--clients", type=int, default=3)
    parser.add_argument("--overload-clients", type=int, default=16)
    parser.add_argument("--port", type=int, default=19890)
    parser.add_argument("--cpus", default="6,7")
    args = parser.parse_args()
    if not (0 < args.seconds <= 3600 and 0 < args.overload_seconds <= 300
            and 1 <= args.clients <= 64 and 5 <= args.overload_clients <= 64):
        parser.error("Use 0–3600 seconds steady, 0–300 seconds overload, and at most 64 clients")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    folder = out / "run"
    folder.mkdir()
    shutil.copy2(args.binary, out / "fhirsmith-next")
    cmd, cwd, env = configuration("rust", folder, args.port)
    queries = requests()
    cases = list(queries)
    expected = {}
    # Retain independent ordered digests recorded before this load test.
    with gzip.open(ROOT / "benchmarks/lookup-overload.jsonl.gz", "rt") as f:
        for row in map(json.loads, f):
            if row.get("sha256") and row["case"] in cases:
                expected[row["case"]] = row["sha256"]
    # A pinned LookupWorker with the same global supplement reports its canonical.
    # The earlier lookup baseline was recorded before that provenance was projected.
    expected["probe"] = "59e8c1d58b8aeed1d20ad6e0f130858a4c3d3ac491d9266ea265f0b7ecf791e5"
    if len(expected) != len(cases):
        raise ValueError(f"Missing checked answer digest for {set(cases) - expected.keys()}")
    base = f"http://127.0.0.1:{args.port}/r4/"
    with (folder / "server.log").open("w") as log:
        process = subprocess.Popen(["taskset", "-c", args.cpus, *cmd], cwd=cwd, env=env,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 120
            while True:
                if process.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(f"Server startup failed, see {folder / 'server.log'}")
                try:
                    with urlopen(base + "metadata", timeout=2):
                        break
                except (URLError, TimeoutError):
                    time.sleep(.1)
            report = {"binary_sha256": hashlib.sha256((out / "fhirsmith-next").read_bytes()).hexdigest(),
                      "system": platform.uname()._asdict(), "affinity": args.cpus,
                      "digests": expected, "phases": {}}
            with (out / "requests.jsonl").open("w") as stream:
                lock = threading.Lock()

                def request(case, phase, origin):
                    status, ms, body = call(base, queries[case])
                    if status == 200:
                        actual = digest(answer(case, body))
                        if actual != expected[case]:
                            raise AssertionError((case, expected[case], actual))
                        if case in ("ordinal", "supplement"):
                            assert body["expansion"].get("total") in (None, {"ordinal": 257266, "supplement": 6852}[case])
                    elif phase in ("steady", "overload") and status == 503:
                        assert body["resourceType"] == "OperationOutcome" and body["issue"][0]["code"] == "too-costly", body
                    else:
                        raise AssertionError((phase, case, status, body))
                    row = dict(phase=phase, case=case, status=status, ms=ms,
                               completed_s=round(time.monotonic() - origin, 6))
                    with lock:
                        stream.write(json.dumps(row) + "\n")
                    return row

                for case in cases:
                    request(case, "warmup", time.monotonic())
                for phase, duration, clients in [("steady", args.seconds, args.clients),
                                                 ("overload", args.overload_seconds, args.overload_clients)]:
                    gate = threading.Event()
                    resource_samples = []

                    def client(slot):
                        gate.wait()
                        i = slot
                        rows = []
                        while time.monotonic() < end:
                            row = request(cases[i % len(cases)], phase, start)
                            rows.append(row)
                            i += 1
                            if row["status"] == 503:
                                time.sleep(.02)
                        return rows

                    with ThreadPoolExecutor(max_workers=clients) as pool:
                        work = [pool.submit(client, i) for i in range(clients)]
                        before = snapshot(process.pid)
                        start = time.monotonic()
                        end = start + duration
                        gate.set()
                        while True:
                            resource_samples.append(dict(t=time.monotonic()-start, **snapshot(process.pid)))
                            remaining = end-time.monotonic()
                            if remaining <= 0:
                                break
                            time.sleep(min(1., remaining))
                        rows = [row for item in work for row in item.result()]
                    wall = time.monotonic() - start
                    after = snapshot(process.pid)
                    last_completed = start + max(r["completed_s"] for r in rows)
                    ok = [r for r in rows if r["status"] == 200]
                    failures = [r for r in rows if r["status"] == 503]
                    assert {r["case"] for r in ok} == set(cases)
                    if phase == "overload":
                        assert failures
                    report["phases"][phase] = dict(
                        seconds=wall, clients=clients, status=dict(Counter(r["status"] for r in rows)),
                        successes_per_s=len(ok)/wall, rejected_ms=ranks([r["ms"] for r in failures]),
                        latency_ms={c: ranks([r["ms"] for r in ok if r["case"] == c]) for c in cases},
                        cpu_s=after["cpu_s"]-before["cpu_s"], before=before, after=after,
                        resource_samples=resource_samples)
                origin = last_completed
                report["recovery"] = [request(c, "recovery", origin) for c in ["probe", "batch", "ordinal", "supplement"]]
            (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    main()
