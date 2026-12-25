#!/usr/bin/env python3
"""Paired native point-operation keep-alive benchmark with typed admission checks."""

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
import time
from urllib.parse import urlencode

from benchmark_mixed import ranks
from benchmark_release import EDITION, LOINC, digest, snapshot
from benchmark_wire_releases import wait_ready

SCT = "http://snomed.info/sct"
NATIVE_SCT = EDITION.parent / "sct-intl-20250201-lo.db"
CALLS = {
    "lookup": "/r4/CodeSystem/$lookup?"
    + urlencode(dict(system=LOINC, version="2.83", code="8480-6", property="STATUS")),
    "subsumes": "/r4/CodeSystem/$subsumes?"
    + urlencode(
        dict(
            system=SCT,
            version=SCT + "/900000000000207008/version/20250201",
            codeA="404684003",
            codeB="22298006",
        )
    ),
    "deep": "/r4/ValueSet/$expand?"
    + urlencode(dict(url=LOINC + "/vs", offset=200000, count=50, excludeNested="true")),
}
DIGESTS = {}


def file_sha(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def stages(headers):
    raw = headers.getheader("Server-Timing") or ""
    return {
        name.strip(): float(value)
        for field in raw.split(",")
        if ";dur=" in field
        for name, value in [field.split(";dur=", 1)]
    }


def check(case, status, body):
    if status == 503:
        assert body["resourceType"] == "OperationOutcome"
        assert body["issue"][0]["code"] == "too-costly", body
        return None
    assert status == 200, (case, status, body)
    if case == "deep":
        expansion = body["expansion"]
        assert expansion.get("total") in (None, 257266) and len(expansion["contains"]) == 50
        return digest(expansion["contains"])
    params = body["parameter"]
    if case == "lookup":
        assert any(
            p.get("valueString") == "Systolic blood pressure" for p in params
        ), body
        assert any(
            p["name"] == "property"
            and any(x.get("valueString") == "ACTIVE" for x in p["part"])
            for p in params
        ), body
    else:
        assert any(
            p["name"] == "outcome" and p.get("valueCode") == "subsumes" for p in params
        ), body
    return digest(params)


def lane(port, names, duration, timed):
    gate = threading.Barrier(len(names) + 1)
    end = []

    def client(case):
        connection = HTTPConnection("127.0.0.1", port, timeout=15)
        connection.connect()
        rows = []
        gate.wait()
        try:
            while time.monotonic() < end[0]:
                started = time.perf_counter_ns()
                connection.request(
                    "GET",
                    CALLS[case],
                    headers={"X-FHIRsmith-Timing": "1"} if timed else {},
                )
                response = connection.getresponse()
                wire = response.read()
                ms = (time.perf_counter_ns() - started) / 1e6
                fields = stages(response)
                if timed and case != "deep" and response.status == 200:
                    assert {
                        "queue",
                        "body",
                        "dispatch",
                        "work",
                        "execute",
                        "edition",
                        "open",
                        "resolve",
                        "probe",
                        "serialize",
                    } <= fields.keys()
                rows.append(
                    {
                        "case": case,
                        "status": response.status,
                        "ms": ms,
                        "stages_ms": fields,
                        "sha256": check(case, response.status, json.loads(wire)),
                        "connection_close": response.will_close,
                    }
                )
                if response.status == 503:
                    time.sleep(0.01)
        finally:
            connection.close()
        return rows

    with ThreadPoolExecutor(max_workers=len(names)) as pool:
        jobs = [pool.submit(client, case) for case in names]
        started = time.monotonic()
        end.append(started + duration)
        gate.wait()
        rows = [row for job in jobs for row in job.result()]
    elapsed = time.monotonic() - started
    return rows, elapsed


def summarize(rows, elapsed):
    summary = {}
    by_case = defaultdict(list)
    for r in rows:
        by_case[r["case"]].append(r)
    for case, calls in by_case.items():
        successful = [x for x in calls if x["status"] == 200]
        hashes = {x["sha256"] for x in successful}
        assert len(hashes) == 1, (case, hashes)
        answer = hashes.pop()
        assert answer == DIGESTS.setdefault(case, answer), (case, answer)
        timing_keys = {k for x in successful for k in x["stages_ms"]}
        summary[case] = {
            "statuses": dict(Counter(x["status"] for x in calls)),
            "latency_ms": ranks([x["ms"] for x in successful]),
            "timing_ms": {
                k: ranks([x["stages_ms"][k] for x in successful if k in x["stages_ms"]])
                for k in sorted(timing_keys)
            },
            "success_per_s": round(len(successful) / elapsed, 2),
            "connection_closes": sum(x["connection_close"] for x in calls),
            "sha256": answer,
        }
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--head", type=Path, required=True)
    parser.add_argument("--seconds", type=float, default=4)
    parser.add_argument("--cpus", default="0-11")
    parser.add_argument("--port", type=int, default=19940)
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    arms = dict(baseline=out / "baseline", head=out / "head")
    for name, path in arms.items():
        path.mkdir()
        shutil.copy2(getattr(args, name), path / "server")
    report = {
        "binary": {name: file_sha(arm / "server") for name, arm in arms.items()},
        "editions": {p.name: file_sha(p) for p in [EDITION, NATIVE_SCT]},
        "affinity": args.cpus,
        "seconds": args.seconds,
        "lanes": [],
    }
    with (out / "samples.jsonl").open("w") as ledger:
        for workers in (2, 8):
            for arm in arms:
                for profile, queue in (("points", 64), ("mixed", 2)):
                    folder = arms[arm] / f"{workers}-{profile}"
                    folder.mkdir()
                    work_tmp = folder / "tmp"
                    work_tmp.mkdir()
                    cfg = folder / "manifest.json"
                    cfg.write_text(
                        json.dumps(
                            {
                                "listen": f"127.0.0.1:{args.port}",
                                "workers": workers,
                                "queue": queue,
                                "editions": [str(EDITION), str(NATIVE_SCT)],
                                "session_db": str(folder / "sessions.sqlite"),
                            }
                        )
                    )
                    with (folder / "server.log").open("w") as log:
                        process = subprocess.Popen(
                            [
                                "taskset",
                                "-c",
                                args.cpus,
                                str(arms[arm] / "server"),
                                "--manifest",
                                str(cfg),
                            ],
                            stdout=log,
                            stderr=subprocess.STDOUT,
                            env={**os.environ, "TMPDIR": str(work_tmp)},
                        )
                        try:
                            wait_ready(process, f"http://127.0.0.1:{args.port}/r4/")
                            for case in CALLS:
                                lane(args.port, [case], 0.1, arm == "head")
                            configurations = (
                                [
                                    (case, [case] * clients)
                                    for case in ("lookup", "subsumes")
                                    for clients in (1, 10, 50)
                                ]
                                if profile == "points"
                                else [
                                    (
                                        "mixed",
                                        ["lookup"] * 7
                                        + ["subsumes"] * 7
                                        + ["deep"] * 4,
                                    )
                                ]
                            )
                            for detail, names in configurations:
                                before = snapshot(process.pid)
                                rows, elapsed = lane(
                                    args.port, names, args.seconds, arm == "head"
                                )
                                after = snapshot(process.pid)
                                metrics = dict(
                                    arm=arm,
                                    workers=workers,
                                    queue=queue,
                                    profile=detail,
                                    clients=len(names),
                                )
                                for row in rows:
                                    ledger.write(json.dumps({**metrics, **row}) + "\n")
                                entry = {
                                    **metrics,
                                    "elapsed": elapsed,
                                    "before": before,
                                    "after": after,
                                    "workloads": summarize(rows, elapsed),
                                }
                                report["lanes"].append(entry)
                                print(metrics, entry["workloads"], flush=True)
                        finally:
                            process.terminate()
                            process.wait(timeout=10)
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
