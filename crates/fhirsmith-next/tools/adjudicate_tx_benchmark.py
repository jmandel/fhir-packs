"""Score exact pinned Round 0 pool inputs independently of their original k6 assertions."""

import argparse
from collections import Counter
from contextlib import contextmanager
import gzip
import http.client
import json
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
from urllib.parse import urlencode, urlsplit

from tx_benchmark_sources import (
    FILES,
    INTERNATIONAL,
    SCT,
    SnomedMembership,
    digest,
    file_hash,
    read,
    source_inventory,
)

FIXTURE = Path(__file__).resolve().parents[1] / "benchmarks/tx-expectations.json.gz"


def wire_request(case, entry):
    if case in ("EX02", "EX05"):
        includes = [{"system": SCT, "filter": f} for f in entry["include"]]
        params = [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "compose": {"include": includes},
                },
            },
            {"name": "count", "valueInteger": entry["count"]},
        ]
        return (
            "POST",
            "/ValueSet/$expand",
            {"resourceType": "Parameters", "parameter": params},
        )
    if case == "EX04":
        return "GET", "/ValueSet/$expand?" + urlencode(entry), None
    query = (
        {"url": entry["url"], "system": SCT, "code": entry["code"], "target": SCT}
        if case == "CM01"
        else entry
    )
    return "GET", "/ConceptMap/$translate?" + urlencode(query), None


def raw_failures(case, status, body):
    """The published assertions, for this independently replayed individual request."""
    failures = [] if status == 200 else ["status 200"]
    if case.startswith("EX"):
        exp = body.get("expansion")
        if body.get("resourceType") != "ValueSet" or "expansion" not in body:
            failures.append("has expansion")
        if not isinstance(exp, dict) or not exp.get("contains"):
            failures.append("has results")
    elif (
        not isinstance(body.get("parameter"), list)
        or next(
            (
                p.get("valueBoolean")
                for p in body["parameter"]
                if isinstance(p, dict) and p.get("name") == "result"
            ),
            None,
        )
        is not True
    ):
        failures.append("result true")
    return failures


def translate_issues(case, body, fact):
    if body.get("resourceType") != "Parameters" or not isinstance(
        body.get("parameter"), list
    ):
        return ["translation is not Parameters"]
    params = body["parameter"]
    if not all(isinstance(p, dict) for p in params):
        return ["malformed parameter"]
    decisions = [p.get("valueBoolean") for p in params if p.get("name") == "result"]
    issues = (
        [] if len(decisions) == 1 and decisions[0] is fact["result"] else ["result"]
    )
    targets = []
    for match in (p for p in params if p.get("name") == "match"):
        parts = match.get("part")
        if not isinstance(parts, list) or not all(isinstance(p, dict) for p in parts):
            return issues + ["malformed match"]
        eq = [p.get("valueCode") for p in parts if p.get("name") == "equivalence"]
        codings = [p.get("valueCoding") for p in parts if p.get("name") == "concept"]
        if len(eq) != 1 or not isinstance(eq[0], str) or len(codings) > 1:
            return issues + ["malformed match"]
        if not codings and eq == ["unmatched"]:
            targets.append([None, None, "unmatched"])
        elif (
            len(codings) == 1
            and isinstance(codings[0], dict)
            and all(
                isinstance(codings[0].get(k), str) and codings[0][k]
                for k in ("system", "code")
            )
        ):
            if case == "CM01" and codings[0].get("version") != INTERNATIONAL:
                issues.append("replacement target edition")
            targets.append([codings[0]["system"], codings[0]["code"], eq[0]])
        else:
            return issues + ["malformed match concept"]
    if sorted(targets, key=digest) != sorted(fact["targets"], key=digest):
        issues.append("coded targets or equivalences")
    return issues


def expansion_issues(case, entry, body, fact, sct):
    exp = body.get("expansion")
    if body.get("resourceType") != "ValueSet" or not isinstance(exp, dict):
        return ["expected ValueSet expansion"], []
    rows = exp.get("contains", [])
    if not isinstance(rows, list) or not all(
        isinstance(c, dict)
        and isinstance(c.get("code"), str)
        and c["code"]
        and c.get("system") == fact["system"]
        and not c.get("contains")
        for c in rows
    ):
        return ["invalid member identity, system or nesting"], []
    issues, reference = [], []
    pairs = [[c["system"], c["code"]] for c in rows]
    ids = {c["code"] for c in rows}
    if len(ids) != len(rows):
        issues.append("duplicate member")
    if bool(rows) != (fact["total"] > 0):
        issues.append("unexpected empty or nonempty decision")
    params = exp.get("parameter", [])
    if not isinstance(params, list) or not all(isinstance(p, dict) for p in params):
        issues.append("malformed expansion parameters")
    else:
        used = [p.get("valueUri") for p in params if p.get("name") == "used-codesystem"]
        if used != [fact["system"] + "|" + fact["version"]]:
            issues.append("served edition")
    if type(exp.get("offset", 0)) is not int or exp.get("offset", 0) != 0:
        issues.append("unexpected offset")
    # FHIR permits different textual match policies. Cross-worker page/total parity
    # for a positive EX04 search is a separate claim from its audited decision.
    output = (
        reference
        if case == "EX04" and entry.get("filter") and fact["total"] > 0
        else issues
    )
    if type(exp.get("total")) is not int or exp["total"] != fact["total"]:
        output.append("total")
    if len(rows) != min(entry["count"], fact["total"]):
        output.append("page size")
    if case == "EX04":
        if digest(pairs) != fact["ordered_codes_sha256"]:
            output.append("ordered member identities")
    else:
        eligible = sct.members(entry)
        if any(sct.codes.get(code) not in eligible for code in ids):
            issues.append("nonmember of source predicate")
    return issues, reference


def judge(case, entry, status, body, fact, sct=None, bound=True):
    if not isinstance(body, dict):
        body = {}
    raw = raw_failures(case, status, body)
    if not fact or not bound:
        return {
            "verdict": "unverified",
            "raw_failed": raw,
            "reasons": ["missing exact input or source binding"],
        }
    errors = [] if status == 200 else [f"HTTP {status}"]
    if case.startswith("EX"):
        field_errors, reference = expansion_issues(case, entry, body, fact, sct)
    else:
        field_errors, reference = translate_issues(case, body, fact), []
    errors.extend(field_errors)
    verdict = "fail" if errors else "unverified" if reference else "pass"
    expected_negative = (
        fact.get("result") is False if case.startswith("CM") else fact["total"] == 0
    )
    return {
        "verdict": verdict,
        "raw_failed": raw,
        "reasons": errors,
        "reference_differences": reference,
        "source_supported_raw_negative": verdict == "pass"
        and expected_negative
        and raw == (["has results"] if case.startswith("EX") else ["result true"]),
    }


@contextmanager
def service(args, binding_error=None):
    if binding_error and args.binary:
        # No local evidence can be certified against this source profile.
        yield None, file_hash(args.binary)
        return
    if not args.binary:
        yield args.base, None
        return
    with tempfile.TemporaryDirectory(prefix="tx-audit-") as tmp:
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        cfg = read(args.manifest)
        # Resolve relative input paths against the user's manifest before moving it.
        for field in ("editions", "resources", "r5_resources"):
            for i, source in enumerate(cfg.get(field, [])):
                if isinstance(source, str):
                    cfg[field][i] = str((args.manifest.parent / source).absolute())
                else:
                    source["path"] = str(
                        (args.manifest.parent / source["path"]).absolute()
                    )
        cfg.update(
            listen=f"127.0.0.1:{port}", session_db=str(Path(tmp) / "sessions.sqlite")
        )
        path = Path(tmp) / "manifest.json"
        path.write_text(json.dumps(cfg))
        with (Path(tmp) / "server.log").open("w+") as log:
            proc = subprocess.Popen(
                [args.binary.resolve(), "--manifest", path], stdout=log, stderr=log
            )
            try:
                for _ in range(1200):
                    if proc.poll() is not None:
                        log.seek(0)
                        raise RuntimeError(
                            "Server startup failed: " + log.read()[-1000:]
                        )
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                            break
                    except OSError:
                        time.sleep(0.1)
                else:
                    raise RuntimeError("Server did not become ready")
                running_exe = Path(f"/proc/{proc.pid}/exe")
                yield f"http://127.0.0.1:{port}/r4", file_hash(
                    running_exe if running_exe.exists() else args.binary
                )
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=30)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for arg in ("manifest", "pools", "output"):
        ap.add_argument("--" + arg, type=Path, required=True)
    peer = ap.add_mutually_exclusive_group(required=True)
    peer.add_argument(
        "--binary",
        type=Path,
        help="Launch this binary with the verified source manifest",
    )
    peer.add_argument(
        "--base", help="Observe an existing endpoint; its source binding is unverified"
    )
    a = ap.parse_args()
    with gzip.open(FIXTURE, "rt") as f:
        fixture = json.load(f)
    pools = {case: read(a.pools / name) for case, name in FILES.items()}
    binding_error = None
    sct = None
    try:
        inventory, located, _ = source_inventory(a.manifest, pools)
        if inventory != fixture["sources"]:
            raise ValueError(
                "Edition hashes, package resources or terminology options differ"
            )
        sct = SnomedMembership(located[SCT, INTERNATIONAL])
    except (OSError, ValueError, KeyError, TypeError, sqlite3.Error) as exc:
        binding_error = str(exc)
    summary = {}
    records = []
    with service(a, binding_error) as (base, binary_hash):
        peer = urlsplit(base or "http://localhost")
        cls = (
            http.client.HTTPSConnection
            if peer.scheme == "https"
            else http.client.HTTPConnection
        )
        con = cls(peer.hostname, peer.port, timeout=90)
        try:
            for case, pool in pools.items():
                profile = fixture["families"][case]
                bound = (
                    not binding_error
                    and bool(binary_hash)
                    and digest(pool) == profile["pool_sha256"]
                )
                counts = Counter()
                for idx, entry in enumerate(pool):
                    key = digest(entry)
                    fact = profile["inputs"].get(key)
                    if base is None or not isinstance(entry, dict) or not fact:
                        result = {
                            "verdict": "unverified",
                            "raw_failed": [],
                            "reasons": [binding_error or "unknown pool input"],
                        }
                        records.append(
                            {
                                "case": case,
                                "index": idx,
                                "entry_sha256": key,
                                "status": None,
                                **result,
                            }
                        )
                        counts["unverified"] += 1
                        continue
                    method, route, req = wire_request(case, entry)
                    try:
                        con.request(
                            method,
                            peer.path.rstrip("/") + route,
                            json.dumps(req).encode() if req is not None else None,
                            {
                                "Accept": "application/fhir+json",
                                "Content-Type": "application/fhir+json",
                            },
                        )
                        response = con.getresponse()
                        status = response.status
                        raw = response.read()
                        try:
                            body = json.loads(raw)
                        except (UnicodeError, ValueError):
                            body = {}
                        result = judge(case, entry, status, body, fact, sct, bound)
                    except (OSError, http.client.HTTPException) as exc:
                        con.close()
                        status = None
                        result = {
                            "verdict": "unverified",
                            "reasons": [f"no complete HTTP exchange: {exc}"],
                            "raw_failed": [],
                        }
                    counts[result["verdict"]] += 1
                    counts["raw_inputs_failing"] += bool(result["raw_failed"])
                    counts["source_supported_raw_negatives"] += bool(
                        result.get("source_supported_raw_negative")
                    )
                    counts["reference_disagreements"] += bool(
                        result.get("reference_differences")
                    )
                    records.append(
                        {
                            "case": case,
                            "index": idx,
                            "entry_sha256": key,
                            "status": status,
                            **result,
                        }
                    )
                summary[case] = {"inputs": len(pool), **counts}
        finally:
            con.close()
            if sct is not None:
                sct.db.close()
    out = {
        "format": 1,
        "fixture_sha256": file_hash(FIXTURE),
        "upstream": fixture["upstream"],
        "source_binding": (
            "verified local launch"
            if binary_hash and not binding_error
            else "unverified"
        ),
        "source_error": binding_error,
        "candidate_sha256": binary_hash,
        "families": summary,
        "records": records,
    }
    a.output.parent.mkdir(parents=True, exist_ok=True)
    a.output.write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    return (
        1
        if any(x.get("fail") for x in summary.values())
        else (
            2
            if any(
                x.get("unverified") or x.get("reference_disagreements")
                for x in summary.values()
            )
            else 0
        )
    )


if __name__ == "__main__":
    raise SystemExit(main())
