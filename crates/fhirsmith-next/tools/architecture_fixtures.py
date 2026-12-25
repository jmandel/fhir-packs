#!/usr/bin/env python3
"""Freeze architecture experiments and replay a fixed HTTP stream against a fresh server."""

import argparse
import collections
import concurrent.futures
import contextlib
import fcntl
import gzip
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import random
import socket
import sqlite3
import subprocess
import sys
import threading
import time
from urllib.parse import urlencode, urlparse

from replay_r4_report import canonical, strict_body, comparison_verdict, ndjson

REPO = Path(__file__).resolve().parents[1]
SCRATCH = REPO.parent / ".agent-scratch"
RUNS = SCRATCH / "fhirsmith-next/runs"
ARCHIVE = RUNS / "p95-workloads-0LxU21"
PUBLISHER = SCRATCH / "igcorpus"
CORPUS = PUBLISHER / "corpus/calls"
DEV_BUILDS = {
    "r4": SCRATCH / "engine-pr-draft/replay/builds.txt",
    "r5": RUNS / "correctness-handoff-release/builds-r5.txt",
}
SCT = "http://snomed.info/sct"
LN = "http://loinc.org"
RX = "http://www.nlm.nih.gov/research/umls/rxnorm"
UCUM = "http://unitsofmeasure.org"
EXP = "/ValueSet/$expand"
SEED = "architecture-w1-split-2026-11"


def encoded(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def params(*items):
    return {
        "resourceType": "Parameters",
        "parameter": [{"name": name, kind: value} for name, kind, value in items],
    }


def expand(include, *args, exclude=None):
    compose = {"include": include}
    if exclude is not None:
        compose["exclude"] = exclude
    return params(("valueSet", "resource", {"resourceType": "ValueSet", "compose": compose}), *args)


def request(case, path, body=None, **extra):
    row = dict(case=case, path=path, method="POST" if body is not None else "GET", **extra)
    if body is not None:
        row["body"] = body
    row["id"] = case + "-" + sha(encoded([path, body]))[:14]
    return row


def upstream_request(case, data):
    entry, path = data["entry"], data["path"]
    body = None
    if path == EXP:
        inc = (
            [{"system": system} for system in entry["systems"]]
            if "systems" in entry
            else [
                {"system": RX if case == "EX06" else SCT, "filter": filters} for filters in entry["include"]
            ]
        )
        opt = []
        term = entry.get("filter", entry.get("textFilter"))
        if term is not None:
            opt.append(("filter", "valueString", term))
        body = expand(inc, *opt, ("count", "valueInteger", entry["count"]))
    return request(case, path, body, captured_status=data["status"])


def development():
    """Take a stable sample within each published family, independent of observed latency."""
    rows = []
    for trace in sorted((ARCHIVE / "logs").glob("[A-Z][A-Z][0-9][0-9]")):
        case = trace.name
        pool = {}
        with trace.open(errors="replace") as lines:
            for line in lines:
                if "TRACE {" not in line:
                    continue
                data = json.JSONDecoder().raw_decode(line.split("TRACE ", 1)[1])[0]
                row = upstream_request(case, data)
                pool[row["id"]] = row
        chosen = sorted(pool, key=lambda key: sha((SEED + key).encode()))[:6]
        rows.extend(pool[key] for key in chosen)
    for name, op in [("mixed-expand", EXP), ("translate", "/ConceptMap/$translate")]:
        rows.append(request(name, op, json.loads((REPO / "examples" / (name + ".json")).read_text())))
    for n in (1, 8, 32):
        codes = ["8480-6", "8462-4", "718-7", "4548-4", "2093-3", "2085-9", "2089-1", "absent-code"] * 4
        batch = params(
            ("url", "valueUri", LN),
            *(("validation", "resource", params(("code", "valueCode", code))) for code in codes[:n]),
        )
        rows.append(request(f"batch-{n}", "/CodeSystem/$batch-validate-code", batch))
    random.Random(SEED).shuffle(rows)
    return rows


def graph_cases(db):
    """Derive exact answers from active relational edges without invoking the FHIR engine."""

    def targets(seeds, props):
        current = set(seeds)
        for prop in props:
            marks = ",".join("?" * len(current))
            sql = f"""SELECT DISTINCT t.code FROM concept s JOIN link e ON e.subject_id=s.id
                JOIN property p ON p.id=e.property_id JOIN concept t ON t.id=e.target_id
                WHERE s.code IN ({marks}) AND p.code=? AND e.active AND t.active"""
            current = {r[0] for r in db.execute(sql, [*sorted(current), prop])}
        return sorted(current)

    expressions = []
    for label, seeds, props in [
        ("sparse", ["58491000087106"], ["363702006", "363714003"]),
        ("three", ["58491000087106"], ["363702006", "363714003", "370132008"]),
        (
            "broader",
            [r[0] for r in db.execute("""SELECT c.code FROM concept c WHERE c.active AND
            EXISTS(SELECT 1 FROM link e JOIN property p ON p.id=e.property_id
                WHERE e.subject_id=c.id AND p.code='363702006' AND e.active)
            ORDER BY c.id LIMIT 48""")],
            ["363702006", "363714003"],
        ),
    ]:
        focus = "(" + " OR ".join(seeds) + ")"
        expressions.append((label, " . ".join([focus, *props]), targets(seeds, props)))
    source = "10075000"
    target = "56242006"
    # Reverse attribute restriction on a single focus. Return the focus only for a matching inbound link.
    expressions.append(
        (
            "reverse",
            target + " : R 424244007 = " + source,
            [target] if target in targets([source], ["424244007"]) else [],
        )
    )
    for device in ("56242006", "41355003"):
        equal_group = db.execute(
            """SELECT EXISTS(SELECT 1 FROM concept c JOIN link x ON x.subject_id=c.id
            JOIN link y ON y.subject_id=x.subject_id AND y.group_id=x.group_id
            JOIN property a ON a.id=x.property_id JOIN property b ON b.id=y.property_id
            JOIN concept t ON t.id=x.target_id JOIN concept u ON u.id=y.target_id
            WHERE c.code=? AND x.group_id>0 AND x.active AND y.active AND a.code='260686004'
            AND b.code='424244007' AND t.code='360270004' AND u.code=?)""",
            [source, device],
        ).fetchone()[0]
        expressions.append(
            (
                "group-" + device,
                f"{source} : {{260686004=360270004,424244007={device}}}",
                [source] if equal_group else [],
            )
        )
    rows = []
    for name, expression, codes in expressions:
        filt = [{"property": "constraint", "op": "=", "value": expression}]
        rows.append(
            request(
                "graph-" + name,
                EXP,
                expand([{"system": SCT, "filter": filt}], ("count", "valueInteger", 1000)),
                relational_codes=codes,
            )
        )
    return rows


def evaluation(manifest):
    def get(case, path, opts):
        return request(case, path + "?" + urlencode(opts))

    def declares(system, *items):
        return {"system": system, "concept": [dict(code=c, display=d) for c, d in items]}

    inc = declares(UCUM, ("mg", "private first"), ("kg", "private second"), ("g", "grams"))
    imported = {
        "resourceType": "ValueSet",
        "url": "urn:fixture:units",
        "status": "active",
        "compose": {"include": [inc]},
    }
    supplement = {
        "resourceType": "CodeSystem",
        "url": "urn:fixture:supplement",
        "status": "active",
        "supplements": LN,
        "content": "supplement",
        "concept": [{"code": "8480-6", "designation": [{"language": "fr", "value": "pression privée"}]}],
    }
    rows = [
        request("duplicates", EXP, expand([inc, declares(UCUM, ("mg", "second display"))])),
        request(
            "import-exclude",
            EXP,
            expand(
                [{"valueSet": [imported["url"]]}],
                ("tx-resource", "resource", imported),
                exclude=[declares(UCUM, ("g", "grams"))],
            ),
        ),
        request(
            "private-supplement",
            "/CodeSystem/$lookup",
            params(
                ("system", "valueUri", LN),
                ("code", "valueCode", "8480-6"),
                ("displayLanguage", "valueCode", "fr"),
                ("tx-resource", "resource", supplement),
                ("useSupplement", "valueCanonical", supplement["url"]),
            ),
        ),
        get("deep-page", EXP, dict(url=LN + "/vs", count=19, offset=93211)),
        get("count-only", EXP, dict(url=SCT + "?fhir_vs=isa/404684003", count=0)),
        get("open-computable", "/CodeSystem/$validate-code", dict(url=UCUM, code="mg/(kg.d)")),
    ]
    for suffix in ("900000000000207008/version/20260701", "731000124108/version/20250901"):
        rows.append(
            get(
                "edition-switch",
                "/CodeSystem/$lookup",
                dict(system=SCT, code="10075000", version=SCT + "/" + suffix),
            )
        )
    for term in ("nephrostomy", "ventriculoperitoneal", "subtalar"):
        rows.append(get("unseen-text", EXP, dict(url=SCT + "?fhir_vs", filter=term, count=13)))
    db_path = json.loads(manifest.read_text())["editions"][0]["path"]
    with sqlite3.connect("file:" + db_path + "?mode=ro&immutable=1", uri=True) as db:
        rows.extend(graph_cases(db))
    return rows


def publisher_split(out):
    dev = {rel: f.read_text().split() for rel, f in DEV_BUILDS.items()}
    excluded = {b.split("@")[0] for ls in dev.values() for b in ls}
    meta = sorted(
        json.loads((PUBLISHER / "data/builds_all.json").read_text()),
        key=lambda item: sha((SEED + item["bid"]).encode()),
    )
    hold = {"r4": [], "r5": []}
    provenance = []
    missing = []
    for item in meta:
        rel = {"4.0.1": "r4", "5.0.0": "r5"}.get(item.get("version"))
        if rel is None or len(hold[rel]) >= 2 or item["package-id"] in excluded:
            continue
        bid = item["bid"]
        path = CORPUS / (bid.replace("/", "_") + ".ndjson.gz")
        if not path.exists() or path.stat().st_size > 1_500_000:
            continue
        with gzip.open(path, "rt") as stream:
            calls = [json.loads(line) for line in stream]
        ops = {urlparse(r["url"]).path.rsplit("/", 1)[-1] for r in calls}
        if (
            not 35 <= len(calls) <= 190
            or len(ops) < 3
            or not any(r.get("resp_body") and not r.get("resp_truncated") for r in calls)
        ):
            continue
        hold[rel].append(bid)
        excluded.add(item["package-id"])
    if not all(len(hold[rel]) == 2 for rel in hold):
        raise ValueError("incomplete Publisher evaluation split")
    for split, group in [("development", dev), ("evaluation", hold)]:
        for rel, builds in group.items():
            (out / f"{split}-{rel}.txt").write_text("\n".join(builds) + "\n")
            for bid in builds:
                path = CORPUS / (bid.replace("/", "_") + ".ndjson.gz")
                with gzip.open(path, "rt") as stream:
                    calls = [json.loads(line) for line in stream]
                for r in calls:
                    gaps = [
                        k
                        for k, pred in [
                            ("response-missing", r.get("resp_body") is None),
                            ("response-truncated", r.get("resp_truncated")),
                            ("request-missing", r.get("req_len", 0) and r.get("req_body") is None),
                            ("request-truncated", r.get("req_truncated")),
                        ]
                        if pred
                    ]
                    if gaps:
                        missing.append({"split": split, "build": bid, "seq": r["seq"], "gaps": gaps})
                provenance.append(
                    dict(split=split, release=rel, build=bid, sha256=sha(path.read_bytes()), calls=len(calls))
                )
    write(out / "publisher-provenance.json", provenance)
    with (out / "historical-body-gaps.ndjson.gz").open("wb") as raw, gzip.GzipFile(
        fileobj=raw, mode="wb", mtime=0
    ) as f:
        for row in missing:
            f.write(encoded(row) + b"\n")


def freeze(args):
    out = args.out
    out.mkdir(parents=True, exist_ok=False)
    for name, rows in [("development", development()), ("evaluation", evaluation(args.manifest))]:
        write(out / (name + ".json"), rows)
    publisher_split(out)
    write(
        out / "freeze.json",
        {
            "seed": SEED,
            "edition_manifest_sha256": sha(args.manifest.read_bytes()),
            "sha256": {p.name: sha(p.read_bytes()) for p in sorted(out.iterdir())},
        },
    )
    print(out / "freeze.json")


@contextlib.contextmanager
def server(binary, manifest, out):
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    config = json.loads(manifest.read_text())
    config.update(listen=f"127.0.0.1:{port}", session_db=str(out / "sessions.sqlite"))
    write(out / "manifest.json", config)
    with (out / "server.log").open("w") as log:
        proc = subprocess.Popen([binary, "--manifest", out / "manifest.json"], stdout=log, stderr=log)
        try:
            for _ in range(1200):
                if proc.poll() is not None:
                    raise RuntimeError(f"server exited, see {log.name}")
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
                try:
                    conn.request("GET", "/r4/metadata")
                    resp = conn.getresponse()
                    resp.read()
                    if resp.status == 200:
                        break
                except OSError:
                    time.sleep(0.1)
                finally:
                    conn.close()
            else:
                raise RuntimeError("server readiness timed out")
            yield port
        finally:
            proc.terminate()
            proc.wait(timeout=30)


def measure(args):
    if min(args.repetitions, args.workers, args.cycles) < 1:
        raise ValueError("repetitions, workers and cycles must be positive")
    cases = json.loads(args.fixtures.read_text())
    if args.case:
        cases = [r for r in cases if r["case"] in args.case]
    if not cases:
        raise ValueError("no cases")
    oracle = json.loads(args.oracle.read_text()) if args.oracle else None
    args.out.mkdir(parents=True, exist_ok=False)
    os.environ.setdefault("TMPDIR", str(RUNS / "tmp"))
    all_summary = []
    with (SCRATCH / "MEASURE.lock").open("a") as lock:
        for rep in range(args.repetitions):
            out = args.out / f"rep-{rep}"
            out.mkdir()
            fcntl.flock(lock, fcntl.LOCK_EX)
            try:
                with server(args.binary, args.manifest, out) as port:
                    local = threading.local()

                    def call(pair):
                        position, row = pair
                        if not hasattr(local, "conn"):
                            local.conn = http.client.HTTPConnection("127.0.0.1", port, timeout=45)
                        conn = local.conn
                        payload = encoded(row["body"]) if "body" in row else None
                        path = "/r4" + row["path"]
                        start = time.perf_counter_ns()
                        try:
                            headers = {"Content-Type": "application/fhir+json"}
                            if args.timing:
                                headers["x-fhirsmith-timing"] = "1"
                            conn.request(row["method"], path, body=payload, headers=headers)
                            resp = conn.getresponse()
                            raw = resp.read()
                            elapsed = (time.perf_counter_ns() - start) / 1e6
                            status = resp.status
                            stage = resp.getheader("Server-Timing")
                            result = dict(
                                n=position,
                                id=row["id"],
                                case=row["case"],
                                status=status,
                                ms=elapsed,
                                bytes=len(raw),
                            )
                            if stage:
                                result["stage"] = stage
                            counters = resp.getheader("x-arch-counts")
                            if counters:
                                result["counts"] = list(map(int, counters.split(",")))
                            return result, raw
                        except Exception as e:
                            elapsed = (time.perf_counter_ns() - start) / 1e6
                            conn.close()
                            return (
                                dict(n=position, id=row["id"], case=row["case"], error=str(e), ms=elapsed),
                                None,
                            )

                    stream = cases * args.cycles
                    start = time.monotonic()
                    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
                        responses = list(pool.map(call, enumerate(stream)))
                    duration = time.monotonic() - start
            finally:
                fcntl.flock(lock, fcntl.LOCK_UN)
            seen, hashes = set(), {}
            with gzip.open(out / "answers.ndjson.gz", "wt") as bodies, (out / "timings.ndjson").open(
                "w"
            ) as timings:
                for row, raw in responses:
                    body = None
                    if raw is not None:
                        fixture = cases[row["n"] % len(cases)]
                        op = fixture["path"].split("?")[0].lstrip("/")
                        if "/" not in op:
                            op += "?search"
                        try:
                            body = strict_body(
                                canonical(json.loads(raw), op),
                                op,
                                f"http://127.0.0.1:{port}/r4" + fixture["path"],
                            )
                            digest = sha(encoded([row["status"], body]))
                            row["sha256"] = digest
                            if "captured_status" in fixture and row["status"] != fixture["captured_status"]:
                                row["status_mismatch"] = True
                            if oracle is not None and oracle.get(row["id"]) != digest:
                                row["oracle_mismatch"] = True
                            if "relational_codes" in fixture:
                                exp = body.get("expansion", {})
                                codes = sorted(r["code"] for r in exp.get("contains", []))
                                row["relational_match"] = (
                                    row["status"] == 200
                                    and exp.get("total") == len(fixture["relational_codes"])
                                    and codes == fixture["relational_codes"]
                                )
                        except (AttributeError, TypeError, KeyError, ValueError) as e:
                            body = None
                            row["error"] = str(e)
                    timings.write(json.dumps(row) + "\n")
                    if body is not None and (row["id"], row["sha256"]) not in seen:
                        seen.add((row["id"], row["sha256"]))
                        hashes.setdefault(row["id"], []).append(row["sha256"])
                        bodies.write(json.dumps(dict(id=row["id"], sha256=row["sha256"], body=body)) + "\n")
            if all(len(h) == 1 for h in hashes.values()) and len(hashes) == len(cases):
                write(out / "oracle.json", {k: v[0] for k, v in hashes.items()})
            by_case = collections.defaultdict(list)
            for row, _ in responses:
                by_case[row["case"]].append(row)
                by_case["all"].append(row)
            summaries = []
            for case, rows in sorted(by_case.items()):
                times = sorted(r["ms"] for r in rows)
                summaries.append(
                    dict(
                        case=case,
                        requests=len(rows),
                        completed=sum("status" in r for r in rows),
                        **{
                            f"p{p}_ms": round(times[math.ceil(len(times) * p / 100) - 1], 3)
                            for p in (50, 95, 99)
                        },
                        errors=sum("error" in r for r in rows),
                        status_mismatch=sum(r.get("status_mismatch", False) for r in rows),
                        oracle_mismatch=sum(r.get("oracle_mismatch", False) for r in rows),
                        relational_mismatch=sum(r.get("relational_match") is False for r in rows),
                    )
                )
            result = dict(
                rep=rep,
                workers=args.workers,
                cycles=args.cycles,
                fixture_sha256=sha(args.fixtures.read_bytes()),
                binary_sha256=sha(args.binary.read_bytes()),
                seconds=duration,
                requests_per_s=len(stream) / duration,
                cache_state="fresh process, shared host page cache; first cycle included",
                unstable_ids=[k for k, v in hashes.items() if len(v) > 1],
                rows=summaries,
            )
            write(out / "summary.json", result)
            all_summary.append(result)
            print(json.dumps(next(r for r in summaries if r["case"] == "all")), flush=True)
    write(args.out / "summary.json", all_summary)
    if args.require_match and any(
        row[key]
        for r in all_summary
        for row in r["rows"]
        for key in ("errors", "oracle_mismatch", "relational_mismatch", "status_mismatch")
    ):
        raise SystemExit("response comparison failed; see summary.json")


def publisher(args):
    args.out.mkdir(parents=True, exist_ok=False)
    os.environ.setdefault("TMPDIR", str(RUNS / "tmp"))
    with (SCRATCH / "MEASURE.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with server(args.binary, args.manifest, args.out) as port:
            for rel in ("r4", "r5"):
                out = args.out / rel
                out.mkdir()
                builds = args.fixtures / f"{args.split}-{rel}.txt"
                tool = [sys.executable, str(REPO / "tools/replay_r4_report.py")]
                with (out / "capture.log").open("w") as log:
                    subprocess.run(
                        tool
                        + [
                            "capture",
                            str(args.harness),
                            "candidate",
                            "--format",
                            "transcript",
                            "--log",
                            str(CORPUS) + ":" + str(builds),
                            "--target",
                            f"http://127.0.0.1:{port}",
                            "--fhir",
                            rel,
                            "--session",
                            "client",
                            "--pace",
                            "serial",
                            "--timeout",
                            "35",
                            "--out",
                            str(out),
                        ],
                        stdout=log,
                        check=True,
                    )
                with (out / "historical.json").open("w") as log:
                    subprocess.run(
                        tool + ["compare", str(out / "candidate"), str(CORPUS), str(builds)],
                        stdout=log,
                        check=True,
                    )

    historical_ledger(args.out, args.fixtures, args.split)


def historical_ledger(folder, fixtures, split):
    """Keep historical discrepancies, unavailable bodies, and unrouted third-party traffic tied to request IDs."""
    out = []
    for rel in ("r4", "r5"):
        run = folder / rel / "candidate"
        base = json.loads((run / "meta.json").read_text())["target"]
        responses = {r["n"]: r["body"] for r in ndjson(run / "responses.ndjson.gz")}
        calls = {r["src"]: r for r in ndjson(run / "results.ndjson")}
        for bid in (fixtures / f"{split}-{rel}.txt").read_text().split():
            for original in ndjson(CORPUS / (bid.replace("/", "_") + ".ndjson.gz")):
                key = f"{bid}#{original['seq']}"
                call = calls.get(key)
                if call is None:
                    verdict = "outside-replay-routing"
                elif "skip" in call:
                    verdict = call["skip"]
                elif not isinstance(original.get("resp_body"), dict) or original.get("resp_truncated"):
                    verdict = "historical-body-unavailable"
                elif not isinstance(responses.get(call["n"]), dict):
                    verdict = "candidate-body-unavailable"
                else:
                    verdict, _ = comparison_verdict(
                        original["resp_body"],
                        responses[call["n"]],
                        call["op"],
                        original["url"],
                        call["status"] == original["status"],
                        candidate_url=base + call["path"],
                    )
                out.append(
                    dict(
                        src=key,
                        release=rel,
                        host=original["host"],
                        verdict=verdict,
                        historical_status=original.get("status"),
                        status=call.get("status") if call else None,
                    )
                )
    with gzip.open(folder / "historical-ledger.ndjson.gz", "wt") as f:
        for row in out:
            f.write(json.dumps(row) + "\n")


def check_upstream(args):
    observed = {r["id"]: r for r in ndjson(args.reference / "timings.ndjson")}
    bodies = {r["id"]: r["body"] for r in ndjson(args.reference / "answers.ndjson.gz")}
    rows = {}
    for trace in sorted((ARCHIVE / "logs").glob("[A-Z][A-Z][0-9][0-9]")):
        for line in trace.open(errors="replace"):
            if "TRACE {" not in line:
                continue
            d = json.JSONDecoder().raw_decode(line.split("TRACE ", 1)[1])[0]
            key = upstream_request(trace.name, d)["id"]
            if key not in observed or key in rows:
                continue
            body = bodies[key]
            exp = body.get("expansion", {})
            actual = {
                "status": observed[key]["status"],
                "total": exp.get("total"),
                "n": len(exp.get("contains", [])),
                "result": next(
                    (p.get("valueBoolean") for p in body.get("parameter", []) if p.get("name") == "result"),
                    None,
                ),
            }
            expected = {k: d[k] for k in ("status", "total", "n", "result") if k in d}
            rows[key] = dict(expected=expected, match=all(actual[k] == v for k, v in expected.items()))
    write(args.out, rows)
    if len(rows) != 120 or not all(r["match"] for r in rows.values()):
        raise SystemExit(f"upstream projection mismatches: {[k for k,v in rows.items() if not v['match']]}")
    print(f"{len(rows)} upstream request projections matched")


def local_metadata(resource, base, call):
    """Equivalent loopback deployments advertise the release endpoint on their own port."""
    if call["op"] != "metadata" or resource.get("resourceType") != "CapabilityStatement":
        return resource
    path = call["path"].split("?", 1)[0]
    if path not in ("/r4/metadata", "/r5/metadata"):
        return resource
    out = resource.copy()
    if out.get("url") == base + path:
        out["url"] = "(this server)" + path
    endpoint = path.removesuffix("/metadata")
    if out.get("implementation", {}).get("url") == base + endpoint:
        out["implementation"] = {**out["implementation"], "url": "(this server)" + endpoint}
    return out


def publisher_answer_digest(base, call, body):
    normalized = canonical(local_metadata(body, base, call), call["op"])
    checked = strict_body(normalized, call["op"], base + call["path"])
    return sha(encoded([call["method"], call["path"], call["status"], checked]))


def publisher_review(record, source_digest, left, right):
    # "Unchanged since labelled": the transcript and both answers hash the same as when the record
    # was written, so the stored label is echoed. This is a regression check on the bytes. It does
    # not show that the label is right and is not an agreement count.
    if not record:
        return "needs-review"
    if source_digest != record["source_sha256"]:
        return "unverified-input"
    if [left, right] != record["answer_sha256"]:
        return "needs-review"
    return record["judgment"]


def compare_publishers(args):
    def load(folder, release):
        run = folder / release / "candidate"
        base = json.loads((run / "meta.json").read_text())["target"]
        bodies = {r["n"]: r["body"] for r in ndjson(run / "responses.ndjson.gz")}
        calls = {r["src"]: (r, bodies.get(r.get("n"))) for r in ndjson(run / "results.ndjson")}
        return base, calls

    reviews = None
    source_digests = {}
    if args.reviewed_differences:
        with gzip.open(args.reviewed_differences, "rt") as f:
            evidence = json.load(f)
        reviews = {(r["release"], r["src"]): r for r in evidence["differences"]}
        if len(reviews) != len(evidence["differences"]):
            raise ValueError("Duplicate Publisher review key")

    reports = {}
    for release in ("r4", "r5"):
        base_a, a = load(args.expected, release)
        base_b, b = load(args.actual, release)
        rows = []
        for key in sorted(a.keys() | b.keys()):
            if key not in a or key not in b:
                rows.append({"src": key, "verdict": "missing-call"})
                continue
            x, left = a[key]
            y, right = b[key]
            if "skip" in x or "skip" in y:
                verdict = "same-skip" if x.get("skip") == y.get("skip") else "skip-changed"
            elif not isinstance(left, dict) or not isinstance(right, dict):
                verdict = "body-unavailable"
            else:
                verdict, _ = comparison_verdict(
                    local_metadata(left, base_a, x),
                    local_metadata(right, base_b, y),
                    x["op"],
                    base_a + x["path"],
                    x["status"] == y["status"],
                    candidate_url=base_b + y["path"],
                )
            row = {"src": key, "op": x.get("op"), "verdict": verdict}
            if reviews is not None and verdict == "mismatch":
                build = key.rsplit("#", 1)[0]
                if build not in source_digests:
                    path = args.corpus / (build.replace("/", "_") + ".ndjson.gz")
                    source_digests[build] = sha(path.read_bytes()) if path.is_file() else None
                record = reviews.get((release, key))
                row["review"] = publisher_review(record, source_digests[build],
                    publisher_answer_digest(base_a, x, left), publisher_answer_digest(base_b, y, right))
                if record and row["review"] == record["judgment"]:
                    row["reason"] = record["reason"]
            rows.append(row)
        reports[release] = {"counts": dict(collections.Counter(r["verdict"] for r in rows)), "rows": rows}
        if reviews is not None:
            reports[release]["review_counts"] = dict(collections.Counter(r["review"] for r in rows if "review" in r))
            labelled = sum(r.get("review") not in (None, "needs-review", "unverified-input") for r in rows)
            reports[release]["unchanged_since_labelled"] = labelled
    write(args.out, reports)
    print({k: v["counts"] for k, v in reports.items()})
    if reviews is not None:
        print("differences unchanged since labelled (hash check, not agreement):",
              {k: v["unchanged_since_labelled"] for k, v in reports.items()})


def main():
    p = argparse.ArgumentParser(description=__doc__)
    subs = p.add_subparsers(dest="command", required=True)
    a = subs.add_parser("freeze")
    a.add_argument("--manifest", type=Path, default=ARCHIVE / "manifest.json")
    a.add_argument("--out", type=Path, required=True)
    for name in ("measure", "publisher"):
        a = subs.add_parser(name)
        a.add_argument(
            "--manifest",
            type=Path,
            default=ARCHIVE / ("manifest.json" if name == "measure" else "ig-0/manifest.json"),
        )
        a.add_argument("--binary", type=Path, default=ARCHIVE / "server")
        a.add_argument("--fixtures", type=Path, required=True)
        a.add_argument("--out", type=Path, required=True)
        if name == "measure":
            a.add_argument("--oracle", type=Path)
            a.add_argument("--repetitions", type=int, default=1)
            a.add_argument("--cycles", type=int, default=3)
            a.add_argument("--workers", type=int, default=1)
            a.add_argument("--case", action="append")
            a.add_argument("--require-match", action="store_true")
            a.add_argument("--timing", action="store_true", help="request diagnostic Server-Timing headers")
        else:
            a.add_argument("--split", choices=["development", "evaluation"], required=True)
            a.add_argument("--harness", type=Path, default=REPO.parent / "fhirsmith-harness/replay")
    a = subs.add_parser("compare-publisher", help="compare two complete captures by original request ID")
    a.add_argument("--expected", type=Path, required=True)
    a.add_argument("--actual", type=Path, required=True)
    a.add_argument("--out", type=Path, required=True)
    a.add_argument("--reviewed-differences", type=Path,
                   help="echo the stored label for each difference whose transcript and both answers are "
                        "unchanged since it was labelled (hash check only; not an agreement count)")
    a.add_argument("--corpus", type=Path, default=CORPUS, help="original transcript directory for review binding")
    a = subs.add_parser(
        "check-upstream", help="verify selected upstream trace statuses, result flags, totals and page sizes"
    )
    a.add_argument("--reference", type=Path, required=True)
    a.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    args.out = args.out.resolve()
    {
        "freeze": freeze,
        "measure": measure,
        "publisher": publisher,
        "compare-publisher": compare_publishers,
        "check-upstream": check_upstream,
    }[args.command](args)


if __name__ == "__main__":
    main()
