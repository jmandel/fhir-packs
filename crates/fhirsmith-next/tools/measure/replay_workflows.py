"""Exercise stateful terminology workflows over a FHIR HTTP endpoint."""

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import gzip
import hashlib
import http.client
import json
import math
from pathlib import Path
import random
import sqlite3
from functools import lru_cache
import threading
import time
from urllib.parse import urlencode, urlsplit


def now_ms():
    return time.monotonic_ns() / 1_000_000


def field(name, key, value):
    return {"name": name, key: value}


def value_set(scenario, step):
    for obj in (step, scenario):
        if "scope" in obj:
            return field("valueSet", "resource", obj["scope"])
        if "scope_url" in obj:
            return field("url", "valueUri", obj["scope_url"])
    raise ValueError(f"Missing ValueSet in {scenario['id']}")


def wire_request(op, scenario, step, coding):
    if op == "lookup":
        query = {"system": coding[0], "code": coding[1]}
        if step.get("language"):
            query["displayLanguage"] = step["language"]
        return "GET", "/CodeSystem/$lookup?" + urlencode(query), None
    scope = value_set(scenario, step)
    params = [scope]
    if "valueUri" in scope and "|" in scope["valueUri"]:
        url, version = scope["valueUri"].rsplit("|", 1)
        params = [field("url", "valueUri", url), field("valueSetVersion", "valueString", version)]
    if op == "validate":
        path = "/ValueSet/$validate-code"
        params.extend([field("system", "valueUri", coding[0]), field("code", "valueCode", coding[1])])
    elif op == "expand":
        path = "/ValueSet/$expand"
        if "filter" in step:
            params.append(field("filter", "valueString", step["filter"]))
        params.append(field("count", "valueInteger", step.get("count", 10)))
        params.append(field("excludeNested", "valueBoolean", True))
        if "offset" in step:
            params.append(field("offset", "valueInteger", step["offset"]))
    else:
        raise ValueError(op)
    if step.get("language"):
        params.append(field("displayLanguage", "valueCode", step["language"]))
    return (
        "POST",
        path,
        json.dumps({"resourceType": "Parameters", "parameter": params}, separators=(",", ":")).encode(),
    )


class Client:
    def __init__(self, base, timeout):
        self.url = urlsplit(base.rstrip("/"))
        if self.url.scheme not in ("http", "https") or not self.url.hostname:
            raise ValueError("Expected an HTTP or HTTPS base URL")
        self.timeout = timeout
        self.local = threading.local()

    def send(self, wire):
        method, path, data = wire
        conn = getattr(self.local, "conn", None)
        if conn is None:
            factory = (
                http.client.HTTPSConnection if self.url.scheme == "https" else http.client.HTTPConnection
            )
            conn = self.local.conn = factory(self.url.hostname, self.url.port, timeout=self.timeout)
        start = now_ms()
        raw, status, error = b"", None, None
        try:
            conn.request(
                method,
                self.url.path + path,
                body=data,
                headers={"Accept": "application/fhir+json", "Content-Type": "application/fhir+json"},
            )
            res = conn.getresponse()
            status, raw = res.status, res.read()
        except (OSError, http.client.HTTPException) as exc:
            self.local.conn = None
            conn.close()
            error = str(exc)
        end = now_ms()
        try:
            body = json.loads(raw)
        except (ValueError, UnicodeError):
            body = None
        return {
            "start": start,
            "end": end,
            "http_ms": end - start,
            "status": status,
            "bytes": len(raw),
            "sha256": hashlib.sha256(raw).hexdigest(),
            "error": error,
            "body": body,
        }


def flatten(rows):
    for row in rows:
        yield row
        yield from flatten(row.get("contains", []))


def explicit_members(clauses):
    if any("concept" not in c or "system" not in c or "filter" in c or "valueSet" in c for c in clauses):
        return None
    return {(c["system"], item["code"]) for c in clauses for item in c["concept"]}


class EditionIdentities:
    """Verify positive, single-code answers using active primary IDs in pinned source editions."""

    def __init__(self):
        self.databases = {}
        self.sources = {}
        self.lock = threading.Lock()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        for db in self.databases.values():
            db.close()
        self.labels.cache_clear()

    def load(self, manifest, cases):
        from generate_workflow_cases import EDITIONS

        paths = {
            row.get("sha256"): (manifest.parent / row["path"]).resolve()
            for row in json.loads(manifest.read_bytes())["editions"]
            if "path" in row
        }
        for system, version, pin in EDITIONS.values():
            path = paths.get(pin)
            if path is None:
                raise ValueError(f"Missing pinned edition for {system}|{version}")
            with path.open("rb") as file:
                if hashlib.file_digest(file, "sha256").hexdigest() != pin:
                    raise ValueError(f"Edition digest differs from fixture source: {path}")
            db = sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True, check_same_thread=False)
            self.databases[system] = db
            if db.execute("SELECT uri,version FROM code_system WHERE served=1").fetchone() != (system, version):
                raise ValueError(f"Edition URI/version mismatch: {path}")
            self.sources[system] = {"version": version, "sha256": pin}

        # Make queries for inputs and listed neighbors before starting the HTTP clock.
        for case in cases:
            for obj in [case, *case["steps"]]:
                for key in ("target", "coding"):
                    if key in obj:
                        self.labels(*obj[key])
                compose = obj.get("scope", {}).get("compose", {})
                for clause in compose.get("include", []) + compose.get("exclude", []):
                    for concept in clause.get("concept", []):
                        self.labels(clause.get("system"), concept.get("code"))

    @lru_cache(maxsize=8192)
    def labels(self, system, code):
        db = self.databases.get(system)
        if not db:
            return None
        with self.lock:
            row = db.execute(
                "SELECT id,display FROM concept WHERE code=? AND active=1", (code,)
            ).fetchone()
            if row is None:
                return None
            names = {
                v
                for (v,) in db.execute(
                    # designations: terms, and definitions with a use (tx-terminology/1 items)
                    "SELECT text FROM item WHERE concept_id=? AND active=1 AND (kind=0 OR use_id IS NOT NULL)",
                    (row[0],),
                )
            }
        return names | {row[1]}

    def check(self, coding, params):
        # Alternate input identifiers, other releases and nested equivalent/translated
        # codings are outside this same-edition primary-identity check.
        if not coding:
            return []
        system, code = coding
        labels = self.labels(system, code)
        if not labels:
            return []

        def values(name, key):
            return [p[key] for p in params if p.get("name") == name and isinstance(p.get(key), str)]

        if any(v != self.sources[system]["version"] for v in values("version", "valueString")):
            return []
        systems = values("system", "valueUri")
        if any(s in self.databases and s != system for s in systems):
            return ["different known coding system"]
        if any(s != system for s in systems):
            return []  # No source proof for this URI alias.
        problems = []
        for name in ("code", "normalized-code"):
            for c in values(name, "valueCode"):
                other = self.labels(system, c) if c != code else None
                if other:
                    problems.append(f"{name} identifies another active primary concept")
                    if any(d not in labels and d in other for d in values("display", "valueString")):
                        problems.append("display belongs to the substituted concept")
        return list(dict.fromkeys(problems))


def check_response(op, scenario, step, response, expected, coding=None, identities=None):
    """Return separately named semantic and task-quality checks, plus the actual page for the click."""
    body = response["body"]
    checks = []
    page = None
    if response["error"] or response["status"] != 200 or not isinstance(body, dict):
        return ["HTTP or non-FHIR response"], page
    if op == "expand":
        exp = body.get("expansion")
        if body.get("resourceType") != "ValueSet" or not isinstance(exp, dict):
            return ["missing ValueSet.expansion"], page
        try:
            items = list(flatten(exp.get("contains", [])))
        except (AttributeError, TypeError):
            return ["malformed expansion rows"], None
        page = [(r.get("system"), r.get("code")) for r in items]
        if any(not isinstance(s, str) or not isinstance(c, str) or not s or not c for s, c in page):
            return ["missing coding identity"], None
        if len(set(page)) != len(page):
            checks.append("duplicate coding")
        if len(page) > step.get("count", 10):
            checks.append("page exceeds requested count")
        if exp.get("offset", 0) != step.get("offset", 0):
            checks.append("page offset")
        if "total" in exp and (
            not isinstance(exp["total"], int) or (page and exp["total"] < step.get("offset", 0) + len(page))
        ):
            checks.append("inconsistent total")
        compose = value_set(scenario, step).get("resource", {}).get("compose", {})
        if "include" in compose:
            allowed = explicit_members(compose["include"])
            denied = explicit_members(compose.get("exclude", []))
            if allowed is not None and set(page) - allowed:
                checks.append("out-of-binding coding")
            if denied and denied.intersection(page):
                checks.append("excluded coding")
        target = tuple(scenario.get("target", ()))
        if "target" in expected and (target in page) != expected["target"]:
            checks.append("target on requested page")
        if "rows" in expected and sorted(page, key=str) != sorted(map(tuple, expected["rows"]), key=str):
            checks.append("expected candidate set")
        if "empty" in expected and (not page) != expected["empty"]:
            checks.append("expected empty/nonempty page")
    else:
        if body.get("resourceType") != "Parameters":
            return ["missing Parameters"], page
        ps = body.get("parameter", [])
        if not isinstance(ps, list) or any(not isinstance(p, dict) for p in ps):
            return ["malformed Parameters"], None
        if op == "validate":
            result = [p.get("valueBoolean") for p in ps if p.get("name") == "result"]
            if result != [expected["result"]] or type(result[0]) is not bool:
                checks.append("membership decision")
        else:
            displays = [p.get("valueString") for p in ps if p.get("name") == "display"]
            if len(displays) != 1 or not displays[0]:
                checks.append("missing lookup display")
            elif "displays" in expected and displays[0] not in expected["displays"]:
                checks.append("lookup display differs from source")
        if identities and (op == "lookup" or result == [True]):
            checks.extend(identities.check(coding, ps))
    return checks, page


def dispatch_schedule(step):
    """Return (edit index, dispatch offset in ms, edit offset in ms); a new edit restarts the debounce timer."""
    filters = step["filters"]
    intervals = step.get("intervals_ms", [step.get("interval_ms", 90)] * (len(filters) - 1))
    debounce = step.get("debounce_ms", 0)
    if not filters or len(intervals) != len(filters) - 1 or min([debounce, *intervals]) < 0:
        raise ValueError(f"Invalid inputs or timing for typeahead: {filters}")
    edits = [0]
    for pause in intervals:
        edits.append(edits[-1] + pause)
    return edits, [
        (i, t + debounce) for i, t in enumerate(edits) if i + 1 == len(edits) or t + debounce < edits[i + 1]
    ]


def run_session(scenario, copy, send, network, keep_bodies, identities=None):
    started = now_ms()
    events, actions, outstanding = [], [], []
    selected, last_page = None, None
    target = tuple(scenario.get("target", ()))

    def collect(future, op, step, expected, metadata):
        result = future.result()
        problems, page = check_response(
            op, scenario, step, result, expected, metadata.get("coding"), identities
        )
        body = result.pop("body")
        if keep_bodies:
            result["body"] = body
        end = result.pop("end")
        start = result.pop("start")
        meta = dict(metadata)
        issued = meta.pop("issued")
        next_edit = meta.pop("next_edit", None)
        edit = meta.pop("edit", None)
        events.append(
            dict(
                result,
                **meta,
                op=op,
                start_ms=start - started,
                finish_ms=end - started,
                queue_ms=start - issued,
                edit_to_answer_ms=None if edit is None else end - edit,
                stale=next_edit is not None and end >= next_edit,
                problems=problems,
                rank=page.index(target) + 1 if page is not None and target in page else None,
                target_requested=expected.get("target") is True,
                rows=len(page) if page is not None else None,
            )
        )
        # A rejected or out-of-binding page must never lead to a click or abstention.
        return None if problems else page

    for n, step in enumerate(scenario["steps"]):
        op, expect = step["op"], step.get("expect", {})
        if op == "select":
            selected = target if target and last_page is not None and target in last_page else None
            actions.append({"step": n, "op": op, "ok": selected is not None})
            continue
        if op == "abstain":
            actions.append({"step": n, "op": op, "ok": last_page == []})
            continue
        coding = step.get("coding", selected)
        if op in ("lookup", "validate") and not coding:
            actions.append({"step": n, "op": op, "ok": False, "blocked": "no selected coding"})
            continue
        if op == "typeahead":
            t0 = now_ms()
            edits, dispatches = dispatch_schedule(step)
            for i, due in dispatches:
                is_final = i + 1 == len(edits)
                query = dict(step, filter=step["filters"][i])
                wire = wire_request("expand", scenario, query, None)
                time.sleep(max(0, (t0 + due - now_ms()) / 1000))
                issued = now_ms()
                future = network.submit(send, wire)
                item = (
                    future,
                    "expand",
                    query,
                    expect if is_final else {},
                    {
                        "step": n,
                        "edit_index": i,
                        "edit_count": len(edits),
                        "filter": query["filter"],
                        "final_edit": is_final,
                        "issued": issued,
                        "edit": t0 + edits[i],
                        "next_edit": None if is_final else t0 + edits[i + 1],
                    },
                )
                if is_final:
                    last_page = collect(*item)
                else:
                    outstanding.append(item)
        else:
            wire = wire_request(op, scenario, step, coding)
            issued = now_ms()
            page = collect(
                network.submit(send, wire),
                op,
                step,
                expect,
                {"step": n, "issued": issued, "coding": coding, "filter": step.get("filter")},
            )
            if op == "expand":
                last_page = page
    duration = now_ms() - started
    for item in outstanding:
        collect(*item)
    events.sort(key=lambda e: (e["step"], e.get("edit_index", 0)))
    return {
        "id": scenario["id"],
        "cohort": scenario["cohort"],
        "suite": scenario["suite"],
        "kind": scenario["kind"],
        "copy": copy,
        "ok": all(a["ok"] for a in actions) and all(not e["problems"] for e in events),
        "ms": duration,
        "actions": actions,
        "events": events,
    }


def distribution(values):
    values = sorted(values)
    return {
        k: round(values[math.ceil(len(values) * q) - 1], 2) if values else None
        for k, q in (("p50", 0.5), ("p95", 0.95))
    } | {"n": len(values)}


def summary(rows):
    events = [e for s in rows for e in s["events"]]
    edits = [e for e in events if "edit_index" in e]
    targets = [e for e in events if e["target_requested"]]
    ranks = [e["rank"] for e in targets if e["rank"] is not None]
    return {
        "distinct": len({s["id"] for s in rows}),
        "completed": sum(s["ok"] for s in rows),
        "sessions": len(rows),
        "flow_ms": distribution(s["ms"] for s in rows),
        "completed_flow_ms": distribution(s["ms"] for s in rows if s["ok"]),
        "http_ms": distribution(e["http_ms"] for e in events),
        "http_status": dict(Counter(str(e["status"]) for e in events)),
        "by_operation_ms": {
            op: distribution(e["http_ms"] for e in events if e["op"] == op)
            for op in sorted({e["op"] for e in events})
        },
        "requested_target_pages": len(targets),
        "target_on_page": len(ranks),
        "target_at_rank_1": ranks.count(1),
        "mean_reciprocal_rank": round(sum(1 / r for r in ranks) / len(targets), 4) if targets else None,
        "stale_suggestions": sum(e["stale"] for e in edits),
        "edits": sum(e["edit_count"] for e in edits if e["final_edit"]),
        "suggestion_requests": len(edits),
        "final_edit_to_page_ms": distribution(e["edit_to_answer_ms"] for e in edits if e["final_edit"]),
        "completed_final_edit_to_page_ms": distribution(
            e["edit_to_answer_ms"] for s in rows if s["ok"] for e in s["events"] if e.get("final_edit")
        ),
        "issues": dict(Counter(p for e in events for p in e["problems"])),
        "failed_actions": dict(Counter(a["op"] for s in rows for a in s["actions"] if not a["ok"])),
    }


def validate_cases(cases):
    if not cases or len({c["id"] for c in cases}) != len(cases):
        raise ValueError("Expected nonempty cases with unique IDs")
    for c in cases:
        if (
            not c["steps"]
            or not c["source"]
            or not c["intent"]
            or c["kind"] not in {"workflow", "exploratory"}
            or c["suite"] not in {"ehr", "agent", "backend"}
        ):
            raise ValueError(f"Invalid scenario {c['id']}")
        for step in c["steps"]:
            op = step["op"]
            expect = step.get("expect", {})
            keys = {
                "expand": {"target", "rows", "empty"},
                "typeahead": {"target", "rows", "empty"},
                "select": set(),
                "validate": {"result"},
                "lookup": {"displays"},
                "abstain": {"empty"},
            }
            if op not in keys or expect.keys() - keys[op]:
                raise ValueError(f"Unsupported step/assertion in {c['id']}: {step}")
            if op in ("expand", "validate", "typeahead"):
                value_set(c, step)
            if op == "typeahead":
                dispatch_schedule(step)
            if op == "validate" and type(expect.get("result")) is not bool:
                raise ValueError(f"Expected a boolean membership assertion in {c['id']}")
            if op == "abstain" and expect != {"empty": True}:
                raise ValueError(f"Abstention requires an empty page in {c['id']}")
            if (op == "select" or "target" in expect) and len(c.get("target", [])) != 2:
                raise ValueError(f"Missing target coding in {c['id']}")


def rescore_session(row, case, identities):
    # Only response assertions are reapplied. Keep the actual click history and all
    # clock readings, including steps blocked during the original replay.
    for event in row["events"]:
        if "body" not in event:
            raise ValueError("Offline scoring requires a capture made with --save-bodies")
        step = case["steps"][event["step"]]
        expected = step.get("expect", {}) if event.get("final_edit", True) else {}
        event["problems"], _ = check_response(
            event["op"], case, step, event, expected, event.get("coding"), identities
        )
    row["ok"] = all(a["ok"] for a in row["actions"]) and all(not e["problems"] for e in row["events"])
    return row


def write_results(out, rows, cases, metadata):
    groups = defaultdict(list)
    with gzip.open(out / "sessions.ndjson.gz", "wt", compresslevel=2) as archive:
        for row in rows:
            archive.write(json.dumps(row, separators=(",", ":"), ensure_ascii=False) + "\n")
            for event in row["events"]:
                event.pop("body", None)
            groups[row["suite"] + "/" + row["kind"]].append(row)
    metadata["profiles"] = {k: summary(v) for k, v in sorted(groups.items())}
    metadata["cases"] = {
        c["id"]: summary([r for r in groups[c["suite"] + "/" + c["kind"]] if r["id"] == c["id"]])
        for c in cases
    }
    metadata["by_cohort"] = {
        f"{cohort}/{k}": summary([r for r in rows if r["cohort"] == cohort])
        for k, rows in groups.items()
        for cohort in sorted({r["cohort"] for r in rows})
    }
    (out / "report.json").write_text(json.dumps(metadata, indent=2) + "\n")


def rescore_archive(src, out, cases, inputs, identities):
    if out.exists():
        raise ValueError(f"Output already exists: {out}")
    if src.resolve() == out.resolve() or src.resolve() in out.resolve().parents:
        raise ValueError("Use an output directory outside the input archive")
    by_id = {c["id"]: c for c in cases}
    captures = sorted(src.rglob("sessions.ndjson.gz"))
    if not captures:
        raise ValueError(f"Missing HTTP capture in {src}")
    for capture in captures:
        old = json.loads((capture.parent / "report.json").read_bytes())
        if {(Path(p).stem, h) for p, h in old["inputs"].items()} != {
            (Path(p).stem, h) for p, h in inputs.items()
        }:
            raise ValueError(f"Fixture content differs from original run: {capture.parent}")
        metadata = {k: old[k] for k in ("base", "clients", "copies", "seed", "inputs")}
        metadata.update(identity_sources=identities.sources, rescored_from=str(capture.parent))
        with gzip.open(capture, "rt") as stream:
            rows = (rescore_session(r, by_id[r["id"]], identities) for r in map(json.loads, stream))
            destination = out / capture.parent.relative_to(src)
            destination.mkdir(parents=True, exist_ok=False)
            write_results(destination, rows, cases, metadata)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cases", nargs="+", type=Path, required=True)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--base", help="Live HTTP endpoint")
    mode.add_argument("--rescore", type=Path, help="Existing capture or matrix containing saved bodies")
    p.add_argument(
        "--identity-manifest",
        type=Path,
        help="Manifest locating the source-pinned SNOMED, LOINC and RxNorm editions for identity checks",
    )
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--clients", type=int, default=1, help="Concurrent sessions")
    p.add_argument("--copies", type=int, default=1)
    p.add_argument("--seed", type=int, default=42)
    p.add_argument("--timeout", type=float, default=15)
    p.add_argument("--save-bodies", action="store_true")
    args = p.parse_args()
    if min(args.clients, args.copies, args.timeout) <= 0:
        p.error("clients, copies and timeout must be positive")
    cases = [dict(c, cohort=f.stem) for f in args.cases for c in json.loads(f.read_bytes())]
    validate_cases(cases)
    inputs = {str(f): hashlib.sha256(f.read_bytes()).hexdigest() for f in args.cases}
    with EditionIdentities() as identities:
        if args.identity_manifest:
            identities.load(args.identity_manifest, cases)
        if args.rescore:
            if not args.identity_manifest:
                p.error("--rescore requires --identity-manifest to verify coding identities")
            rescore_archive(args.rescore, args.out, cases, inputs, identities)
            return
        jobs = [(c, i) for i in range(args.copies) for c in cases]
        random.Random(args.seed).shuffle(jobs)
        client = Client(args.base, args.timeout)
        args.out.mkdir(parents=True, exist_ok=False)
        metadata = {
            "base": args.base,
            "clients": args.clients,
            "copies": args.copies,
            "seed": args.seed,
            "inputs": inputs,
            "identity_sources": identities.sources,
        }
        with ThreadPoolExecutor(max_workers=args.clients * 4) as net, ThreadPoolExecutor(
            max_workers=args.clients
        ) as actors:
            futures = [
                actors.submit(run_session, c, i, client.send, net, args.save_bodies, identities)
                for c, i in jobs
            ]
            write_results(args.out, (f.result() for f in futures), cases, metadata)


if __name__ == "__main__":
    main()
