"""Measure first and repeated inline requests against three real HTTP servers; independently check pages."""

import argparse
import fcntl
import hashlib
import http.client
import json
import os
import random
import socket
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = Path(os.environ["TX055_TEXT_OUT"]).resolve()
REPO = Path(os.environ["FHIRSMITH_REPO"]).resolve()
SCT = "http://snomed.info/sct"
LOINC = "http://loinc.org"
SDB = os.environ["SNOMED_EDITION"]
LDB = os.environ["LOINC_EDITION"]
BINS = {
    arm: Path(os.environ[f"{arm.upper()}_BINARY"]).resolve()
    for arm in ("baseline", "global", "prototype")
}
cases = json.loads((HERE / "cases.json").read_text())
oracle = json.loads((OUT / "oracle.json").read_text())
sys.path.insert(0, str(REPO / "tools"))
from replay_r4_report import canonical


def digest(x):
    return hashlib.sha256(
        json.dumps(
            x, sort_keys=True, separators=(",", ":"), ensure_ascii=False
        ).encode()
    ).hexdigest()


def query(case, conn, rel, window):
    label, term, lang, prop, op, value, *extra = case
    expect = oracle[label]
    expected = [(SCT, c) for c in expect["codes"]]
    inc = [{"system": SCT, "filter": [{"property": prop, "op": op, "value": value}]}]
    if extra:
        ls = {
            "system": LOINC,
            "filter": [{"property": "CLASS", "op": "=", "value": "CHEM"}],
        }
        extras = [(LOINC, c) for c in expect["loincCodes"]]
        if extra == ["first"]:
            inc.insert(0, ls)
            expected = extras + expected
        else:
            inc.append(ls)
            expected += extras
    windows = {
        "count": (0, 0),
        "first": (0, 10),
        "second": (10, 10),
        "deep": (max(0, len(expected) // 2), 10),
        "full": (0, len(expected) + 1),
    }
    offset, count = windows[window]
    compose = {
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {"include": inc},
    }
    body = {
        "resourceType": "Parameters",
        "parameter": [{"name": "valueSet", "resource": compose}]
        + [
            {"name": k, "value" + tp: v}
            for k, tp, v in [
                ("displayLanguage", "Code", lang),
                ("filter", "String", term),
                ("excludeNested", "Boolean", True),
                ("count", "Integer", count),
                ("offset", "Integer", offset),
            ]
        ],
    }
    start = time.perf_counter_ns()
    conn.request(
        "POST",
        f"/{rel}/ValueSet/$expand",
        json.dumps(body),
        {"Content-Type": "application/fhir+json"},
    )
    resp = conn.getresponse()
    raw = resp.read()
    ms = (time.perf_counter_ns() - start) / 1e6
    b = json.loads(raw)
    ex = b.get("expansion", {})
    actual = [(r.get("system"), r.get("code")) for r in ex.get("contains", [])]
    goal = expected[offset : offset + count]
    if actual != goal or ex.get("total") != len(expected) or resp.status != 200:
        n = next(
            (i for i, (l, r) in enumerate(zip(actual, goal)) if l != r),
            min(len(actual), len(goal)),
        )
        err = dict(
            label=label,
            window=window,
            rel=rel,
            goalTotal=len(expected),
            actualTotal=ex.get("total"),
            mismatch=n,
            actual=actual[n : n + 3],
            goal=goal[n : n + 3],
            status=resp.status,
        )
        if resp.status != 200:
            err["resource"] = b
        raise RuntimeError(err)
    return dict(
        ms=ms,
        http=resp.status,
        sha256=digest(canonical(b, "ValueSet/$expand")),
        rows=len(actual),
        offset=offset,
        count=count,
        total=ex["total"],
    )


def measure(arm, rep, verify):
    name = ("verify-" if verify else "run-") + str(rep) + "-" + arm
    out = OUT / name
    out.mkdir(exist_ok=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    manifest = {
        "listen": f"127.0.0.1:{port}",
        "editions": [SDB, LDB],
        "workers": 2,
        "session_db": str(out / "session.sqlite"),
    }
    (out / "manifest.json").write_text(json.dumps(manifest))
    log = (out / "server.log").open("w")
    proc = subprocess.Popen(
        [BINS[arm], "--manifest", out / "manifest.json"], stdout=log, stderr=log
    )
    try:
        for _ in range(400):
            if proc.poll() != None:
                raise RuntimeError(log.name)
            try:
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=90)
                conn.request("GET", "/r4/metadata")
                res = conn.getresponse()
                res.read()
                if res.status == 200:
                    break
            except OSError:
                time.sleep(0.02)
        else:
            raise TimeoutError("server failed readiness")
        rows = []
        pairs = list(enumerate(cases))
        random.Random(710 + rep).shuffle(pairs)
        for ci, case in pairs:
            label = case[0]
            rel = "r4" if (ci + rep) % 2 == 0 else "r5"
            if verify:
                seq = [
                    ("verify", w) for w in ("count", "first", "second", "deep", "full")
                ]
            else:
                first = ["count", "first", "deep"][(ci + rep) % 3]
                seq = [("unseen", first), ("after-first", "second")] + [
                    ("repeat", w) for w in ("count", "first", "second", "deep")
                ]
            for phase, window in seq:
                row = query(case, conn, rel, window)
                rows.append(
                    dict(
                        arm=arm,
                        rep=rep,
                        index=len(rows),
                        id=label,
                        release=rel,
                        phase=phase,
                        window=window,
                        **row,
                    )
                )
        (out / "rows.json").write_text(json.dumps(rows))
        with open(f"/proc/{proc.pid}/status") as f:
            peak = next(x.strip() for x in f if x.startswith("VmHWM:"))
        (out / "peak.txt").write_text(peak + "\n")
        print(name, "HTTP", len(rows), peak, flush=True)
    finally:
        proc.terminate()
        proc.wait()
        log.close()


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--verify", action="store_true")
    p.add_argument("--arms", nargs="*", default=list(BINS))
    p.add_argument("--reps", nargs="+", type=int, default=[0, 1, 2])
    args = p.parse_args()
    os.environ.setdefault("TMPDIR", str(OUT / "tmp"))
    affinity = sorted(os.sched_getaffinity(0))
    os.sched_setaffinity(0, affinity[:4])
    for rep in args.reps:
        arms = args.arms[rep % len(args.arms) :] + args.arms[: rep % len(args.arms)]
        for arm in arms:
            with Path(os.environ.get("MEASURE_LOCK", OUT / "measure.lock")).open(
                "a"
            ) as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                measure(arm, rep, args.verify)


if __name__ == "__main__":
    main()
