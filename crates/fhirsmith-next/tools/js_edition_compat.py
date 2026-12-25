#!/usr/bin/env python3
"""Check that every edition file in a manifest works with the JS engine of FHIRsmith.

The rule (FORMAT-COMPAT.md): every tx-terminology/1 file this repository builds or installs must
open in the JS reader of FHIRsmith `redesign/405`, and for the code systems that reader serves
(SNOMED CT, LOINC, RxNorm) answer as this server does.

    tools/js_edition_compat.py --manifest config/replay.t1.local.json --out RUN_DIR \
        [--js JS_CHECKOUT] [--server target/release/fhirsmith-next] [--only SUBSTRING]

One edition at a time, under the heavy-run lock: start this server and a JS FHIRsmith, each
with only that edition, ask both the same fixed battery, compare, stop both. The tool takes the
lock itself for each edition; under a caller that already holds it (tools/run_status.sh) pass
--lock '' instead of wrapping the tool in flock, which would wait on itself.

- SNOMED CT, LOINC, RxNorm (`snomed-v2:`, `loinc-v2:`, `rxnorm-v2:` in the JS library): $lookup
  of an active and an inactive concept, $validate-code (right display, wrong display, unknown
  code), $subsumes both ways, and a filtered $expand page (is-a a parent; RxNorm TTY = SCD).
  PASS when JS starts and every answer agrees on the compared fields. Differences that are engine
  behaviour, not the file, are listed below (ORDER_ONLY: compared as a set; KNOWN: one named edition,
  reported as "known"). Any other difference fails.
- Other tx-terminology/1 files (NDC, ICD-11): JS has no sqlite-v2 type for them. PASS when the stock JS
  library refuses the file cleanly at startup ("the file holds <system>, not ..."). Then, for
  information only, the same battery through JS's generic sqlite-v2 provider
  (tools/js_compat_any_v2.cjs lifts the system check) is compared with this server.
- FHIRsmith's own CPT database: skipped.
- A file of the earlier sqlite-v2 schema (user_version 5, `cs_config`): FAIL (neither server reads it).

Writes RUN_DIR/report.json and RUN_DIR/report.txt; exits 1 if any edition fails.
"""
import argparse
import contextlib
import fcntl
import http.client
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time
import urllib.parse

_TOOLS_DIR = Path(__file__).resolve().parent
if str(_TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(_TOOLS_DIR))

from tx_harness import paths as harness_paths, proxy as harness_proxy, servers as harness_servers  # noqa: E402

ROOT = harness_paths.repo_root()
SCRATCH = harness_paths.agent_scratch_root()
DEFAULT_JS = harness_paths.js_repo(default=SCRATCH / "engine-pr-fixes/cut-spike")  # redesign/405
DEFAULT_LOCK = harness_paths.heavy_lock()
HARNESS_COMMON = harness_paths.harness_common_dir()
CORE = harness_paths.js_pkgcache_src() / "hl7.fhir.r4.core#4.0.1"  # as tools/js_oracle.py
NODE = harness_paths.node_bin()
SCT = "http://snomed.info/sct"
LOINC = "http://loinc.org"
RXN = "http://www.nlm.nih.gov/research/umls/rxnorm"
JS_TYPES = {SCT: "snomed-v2", LOINC: "loinc-v2", RXN: "rxnorm-v2"}
PAGE = 20
UNKNOWN_CODE = "not-a-code-82"
WRONG_DISPLAY = "zz not the display of this concept"

# Differences between the two servers on a supported file that are understood and are not a file
# problem: (system, check, why). Such a check compares the listed codes as a set (the selection is
# kept smaller than the page, so the set is the whole selection), not in order. Every entry must say
# why the difference is engine behaviour, not the file.
ORDER_ONLY = [(RXN, check,
     "with fhirsmith_expansion_order (as the replay manifest) this server lists an RxNorm selection in "
     "code-string order, as FHIRsmith's cs-rxnorm.js does; the JS sqlite-v2 provider lists it in "
     "concept_id order (this server does too with the setting off)") for check in ("expand-filter", "expand-relation")]
# Answers that differ on one installed edition for a reason already recorded elsewhere, and that is
# not the file: (version, check, field, why). Reported as "known", not as a failure. Only the named
# edition: the same difference on another edition fails until it is understood.
UK_20230412 = "http://snomed.info/sct/83821000000107/version/20230412"
SCT_LOINC_EXT = "http://snomed.info/sct/11010000107/version/20261021"
KNOWN = [(UK_20230412, check, "display",
          "no term of this file is ranked preferred for its display refset (every item.rank "
          "is 2): this server answers concept.display (the FSN), the JS provider the first active synonym "
          "(docs/history/OFFICIAL-SUITE-FAILURES.md, Task 80, 138875005)")
         for check in ("lookup", "lookup-inactive", "validate-display", "validate-wrong-display")]
KNOWN += [(SCT_LOINC_EXT, check, "name",
           "$lookup name of a module FHIRsmith's edition table does not know: this server reports "
           "code_system.name, the JS provider 'SNOMED CT Unknown Edition' (docs/history/OFFICIAL-SUITE-FAILURES.md, Task 80)")
          for check in ("lookup", "lookup-inactive")]
ORDER_ONLY.append((None, "expand-text", "text matches are ranked by each engine's own scoring; ties and near "
                   "ties can be ordered differently"))


def resolve_editions(manifest):
    base = manifest.parent
    m = json.loads(manifest.read_text())
    for ref in m["editions"]:
        if isinstance(ref, str):
            ref = {"path": ref}
        if "receipt" in ref:
            receipt = (base / ref["receipt"])
            configured = receipt.parent / json.loads(receipt.read_text())["edition"]["path"]
        else:
            configured = base / ref["path"]
        yield Path(os.path.abspath(configured)), ref.get("id")


def ro(path):
    """A read-only connection, closed at the end of a with block."""
    return contextlib.closing(sqlite3.connect("file:" + urllib.parse.quote(str(path.resolve())) + "?mode=ro&immutable=1", uri=True))


def classify(path):
    with ro(path) as db:
        tables = {r[0] for r in db.execute("select name from sqlite_master where type='table'")}
        if "meta" in tables and db.execute("pragma user_version").fetchone()[0] == 1:
            fmt = db.execute("select value from meta where key = 'format'").fetchone()
            if fmt and fmt[0] == "tx-terminology/1":
                uri, version = db.execute("select uri, version from code_system where served = 1").fetchone()
                return "t1", uri, version
        if {"Information", "Concepts", "Designations"} <= tables:
            return "cpt", None, None
        if "cs_config" in tables:
            return "v5", None, None
        return "unknown", None, None


def battery(path, system, version):
    """The fixed questions for one file, with codes taken from the file itself (read through its catalog)."""
    with ro(path) as db:
        q = lambda sql, *a: db.execute(sql, a).fetchone()
        cs, active, total = q("select cs_id, active_count, concept_count from code_system where served = 1")
        code = lambda cid: q("select code, display from concept where id = ?", cid)
        hier = q("select id from property where cs_id = ? and subsumption = 1 order by id limit 1", cs)
        child = parent = None
        if hier:
            row = q("select subject_id, target_id from link where property_id = ? and group_id = 0 "
                    "and active = 1 and subject_id >= ? and subject_id <= ? and target_id <= ? "
                    "order by subject_id, target_id limit 1", hier[0], max(1, active // 3), active, active)
            if row:
                child, parent = code(row[0]), code(row[1])
        tty = q("select id from property where cs_id = ? and code = 'TTY'", cs) if system == RXN else None
        filt = relation = None
        if tty:
            row = q("select subject_id from literal where property_id = ? and value = 'SCD' and active = 1 "
                    "and subject_id >= ? order by subject_id limit 1", tty[0], max(1, active // 3))
            if row:
                child = code(row[0])
                links = db.execute(
                    "select s.card, k.property_id, k.target_id from link k join ix_set s on s.kind = 5 "
                    "and s.property_id = k.property_id and s.value = k.target_id and s.value_kind = 1 "
                    "where k.subject_id = ? and k.active = 1 "
                    "and k.target_id <= ? and s.card < ? order by s.card desc, k.property_id, k.target_id limit 1",
                    (row[0], active, PAGE)).fetchone()
                if links:
                    # CUI:<rxcui>, as cs-rxnorm.js takes a relationship value (the JS sqlite-v2
                    # reader of the tx-terminology/1 spike refuses a bare RXCUI; this server
                    # accepts both)
                    relation = {"property": q("select code from property where id = ?", links[1])[0],
                                "op": "=", "value": "CUI:" + code(links[2])[0]}
            filt = [{"property": "TTY", "op": "=", "value": "SCD"}] + ([relation] if relation else [])
            relation = [relation] if relation else None
        elif parent:
            filt = [{"property": "concept", "op": "is-a", "value": parent[0]}]
        if child is None:
            child = code(max(1, active // 3))
        inactive = code(active + 1) if total > active else None
        alias = q("select cast(value as text) from identifier where resolves > 0 order by 1 limit 1")
        alias = alias[0] if alias else None
    fts = lambda w: ("select count(*) from ix_text_display where ix_text_display match ?", ('"' + w + '"',))
    return checks_for(path, system, version, child, parent, inactive, filt, relation, alias, fts)


def checks_for(path, system, version, child, parent, inactive, filt, relation, alias, fts):
    sv = {"system": system, "version": version}
    checks = [
        ("lookup", "GET", "CodeSystem/$lookup", {**sv, "code": child[0]}),
        ("validate-display", "GET", "CodeSystem/$validate-code",
         {"url": system, "version": version, "code": child[0], **({"display": child[1]} if child[1] else {})}),
        ("validate-wrong-display", "GET", "CodeSystem/$validate-code",
         {"url": system, "version": version, "code": child[0], "display": WRONG_DISPLAY}),
        ("validate-unknown", "GET", "CodeSystem/$validate-code", {"url": system, "version": version, "code": UNKNOWN_CODE}),
    ]
    if inactive:
        checks.append(("lookup-inactive", "GET", "CodeSystem/$lookup", {**sv, "code": inactive[0]}))
    if parent:
        checks.append(("subsumes-parent-child", "GET", "CodeSystem/$subsumes", {**sv, "codeA": parent[0], "codeB": child[0]}))
        checks.append(("subsumes-child-parent", "GET", "CodeSystem/$subsumes", {**sv, "codeA": child[0], "codeB": parent[0]}))
    for name, f in (("expand-filter", filt), ("expand-relation", relation)):
        if f:
            vs = {"resourceType": "ValueSet", "status": "active",
                  "compose": {"include": [{"system": system, "version": version, "filter": f}]}}
            checks.append((name, "POST", "ValueSet/$expand", {"resourceType": "Parameters", "parameter": [
                {"name": "valueSet", "resource": vs}, {"name": "count", "valueInteger": PAGE}]}))
    words = sorted({w.lower() for w in (child[1] or "").replace("/", " ").split() if w.isalpha() and len(w) >= 5})
    if words:
        # the rarest of them among displays (the trigram index), for a small selection
        with ro(path) as db:
            words.sort(key=lambda w: (db.execute(*fts(w)).fetchone()[0], w))
    if words:
        # a text filter over a small selection: the parent's subtree, else the whole system
        include = {"system": system, "version": version, **({"filter": filt} if filt and system != RXN else {})}
        vs = {"resourceType": "ValueSet", "status": "active", "compose": {"include": [include]}}
        checks.append(("expand-text", "POST", "ValueSet/$expand", {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": vs}, {"name": "filter", "valueString": words[0]},
            {"name": "count", "valueInteger": PAGE}]}))
    if alias:
        checks.append(("lookup-alias", "GET", "CodeSystem/$lookup", {**sv, "code": alias}))
    return checks, {"child": child, "parent": parent, "inactive": inactive, "filter": filt, "relation": relation,
                    "alias": alias}


def request(port, method, path, args, timeout=60):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    headers = {"Accept": "application/fhir+json"}
    if method == "GET":
        url = f"/r4/{path}?" + urllib.parse.urlencode(args)
        body = None
    else:
        url = f"/r4/{path}"
        body = json.dumps(args)
        headers["Content-Type"] = "application/fhir+json"
    try:
        conn.request(method, url, body=body, headers=headers)
        resp = conn.getresponse()
        data = resp.read()
        try:
            return resp.status, json.loads(data)
        except ValueError:
            return resp.status, {"unparsed": data[:300].decode(errors="replace")}
    except OSError as e:
        return 0, {"error": str(e)}
    finally:
        conn.close()


def value(part):
    for k, v in part.items():
        if k.startswith("value"):
            return v.get("code") if isinstance(v, dict) else v
    return None


def params(body):
    out = {}
    for p in body.get("parameter", []):
        out.setdefault(p["name"], []).append(p)
    return out


def summary(check, status, body):
    """The fields compared for one answer."""
    s = {"status": status}
    if status != 200 or body.get("resourceType") == "OperationOutcome":
        s["issues"] = sorted({i.get("code", "") for i in body.get("issue", [])})
        return s
    if check.startswith("lookup"):
        p = params(body)
        for name in ("name", "version", "display", "code"):
            if name in p:
                s[name] = value(p[name][0])
        props = {}
        for prop in p.get("property", []):
            parts = {x["name"]: x for x in prop.get("part", [])}
            c = value(parts["code"]) if "code" in parts else None
            if c in ("parent", "child", "inactive"):
                props.setdefault(c, set()).add(json.dumps(value(parts["value"])) if "value" in parts else None)
        s["properties"] = {k: sorted(v) for k, v in sorted(props.items())}
    elif check.startswith("validate"):
        p = params(body)
        for name in ("result", "code", "display", "version", "inactive"):
            if name in p:
                s[name] = value(p[name][0])
    elif check.startswith("subsumes"):
        p = params(body)
        s["outcome"] = value(p["outcome"][0]) if "outcome" in p else None
    elif check.startswith("expand"):
        e = body.get("expansion", {})
        s["total"] = e.get("total")
        flat = []

        def walk(items):
            for c in items:
                flat.append([c.get("code"), c.get("display")])
                walk(c.get("contains", []))
        walk(e.get("contains", []))
        s["contains"] = flat
    return s


class Server:
    def __init__(self, name, cmd, cwd, env, log, port, startup):
        self.name, self.port, self.log = name, port, log
        with log.open("w") as logf:
            self.proc = subprocess.Popen(
                cmd,
                cwd=cwd,
                env=env,
                stdout=logf,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
                start_new_session=True,
            )
        self.error = None
        try:
            harness_servers.wait_ready(port, "r4", self.proc, log_path=log, timeout_s=startup)
        except TimeoutError:
            self.error = f"not ready in {startup} s"
        except RuntimeError:
            self.error = f"exited with {self.proc.returncode} during startup"

    def stop(self):
        harness_servers.stop_proc_group(self.proc, terminate_timeout=15.0)


def tail(path, n=6):
    lines = [l for l in path.read_text(errors="replace").splitlines() if not l.lstrip().startswith("at ")]
    return lines[-n:]


def start_rust(args, d, path):
    port = harness_proxy.free_port()
    manifest = {"listen": f"127.0.0.1:{port}", "session_db": str(d / "sessions.sqlite"), "resources": [],
                "fhirsmith_expansion_order": True, "editions": [str(path)]}
    (d / "manifest.json").write_text(json.dumps(manifest, indent=2))
    return Server("rust", [str(args.server), "--manifest", str(d / "manifest.json")], d, dict(os.environ),
                  d / "rust.log", port, args.startup_seconds)


def start_js(args, d, path, source_type, any_system=False):
    port = harness_proxy.free_port()
    cache = d / "terminology-cache"
    cache.mkdir(parents=True)
    name = "00-" + path.name
    (cache / name).symlink_to(path.resolve())
    subprocess.run(["cp", "-a", str(CORE.resolve()), str(cache / CORE.name)], check=True)  # 4 MB; JS writes beside it
    library = d / "library.yml"
    library.write_text(f"base:\n  url: http://127.0.0.1:9\nsources:\n  - {source_type}!:{name}\n")
    (d / "config.json").write_text(json.dumps({
        "server": {"port": port, "administratorEmail": "test@example.com"}, "stats": {"enabled": False}, "npmAudit": {"enabled": False},
        "modules": {"tx": {"enabled": True, "librarySource": str(library), "closure": {"enabled": False},
                           "endpoints": [{"path": "/r4", "fhirVersion": "4.0", "context": None}]}}}, indent=2))
    preloads = [HARNESS_COMMON / "loopback-only.cjs", harness_paths.offline_core_preload(),
                HARNESS_COMMON / "loopback-bind.cjs"]
    if any_system:
        preloads.append(ROOT / "tools/js_compat_any_v2.cjs")
    env = dict(os.environ, FHIRSMITH_DATA_DIR=str(d), NODE_ENV="production",
               NODE_OPTIONS=" ".join(f"--require {p}" for p in preloads))
    return Server("js", ["nice", str(NODE), "--max-old-space-size=4096", "server.js"], args.js, env,
                  d / "js.log", port, args.startup_seconds)


def compare(checks, rust, js, system):
    rows = []
    for check, method, path, a in checks:
        rs, rb = request(rust.port, method, path, a)
        js_status, jb = request(js.port, method, path, a)
        r, j = summary(check, rs, rb), summary(check, js_status, jb)
        diff = sorted(k for k in set(r) | set(j) if r.get(k) != j.get(k))
        row = {"check": check, "rust": r, "js": j, "differs": diff}
        why = next((w for s_, c_, w in ORDER_ONLY if s_ in (None, system) and c_ == check), None)
        if why and diff == ["contains"]:
            whole = len(r["contains"]) < PAGE and len(j["contains"]) < PAGE
            if whole and sorted(r["contains"]) == sorted(j["contains"]):
                row.update(differs=[], explained=f"same codes, other order: {why}")
            elif not whole:
                row["differs"] = ["contains (selection fills the page; cannot compare as a set)"]
        rows.append(row)
    return rows


class Lock:
    def __init__(self, path):
        self.path = path

    def __enter__(self):
        if self.path:
            self.f = open(self.path, "a")
            fcntl.flock(self.f, fcntl.LOCK_EX)

    def __exit__(self, *exc):
        if self.path:
            fcntl.flock(self.f, fcntl.LOCK_UN)
            self.f.close()


def check_edition(args, i, path, explicit_id):
    d = args.out / ("%02d-%s" % (i, path.parent.name[:8] + "-" + path.name if path.name == "edition.db" else path.name))
    d.mkdir(parents=True)
    rec = {"file": str(path), "target": str(path.resolve()), "dir": str(d)}
    kind, system, version = classify(path)
    rec.update(kind=kind, system=system, version=version)
    if kind == "cpt":
        rec.update(result="skip", note="FHIRsmith CPT database (not sqlite-v2); JS reads it with its own cpt: provider")
        return rec
    if kind == "v5":
        rec.update(result="FAIL", note="a file of the earlier sqlite-v2 schema (user_version 5): re-import it "
                   "with the tx-terminology/1 importers")
        return rec
    if kind != "t1":
        rec.update(result="FAIL", note="neither tx-terminology/1 nor a known FHIRsmith database")
        return rec
    checks, picked = battery(path, system, version)
    rec["picked"] = picked
    supported = system in JS_TYPES
    with Lock(args.lock):
        t0 = time.time()
        if supported:
            js = start_js(args, d / "js", path, JS_TYPES[system])
            if js.error:
                js.stop()
                rec.update(result="FAIL", note=f"JS {js.error}", js_log=tail(js.log))
                return rec
            rust = start_rust(args, d, path)
            try:
                if rust.error:
                    rec.update(result="FAIL", note=f"this server {rust.error}", rust_log=tail(rust.log))
                    return rec
                rows = compare(checks, rust, js, system)
            finally:
                rust.stop()
                js.stop()
            rec["checks"] = rows
            bad, known = [], []
            for row in rows:
                if row["js"]["status"] in (0, 500) or row["rust"]["status"] in (0, 500):
                    bad.append(f"{row['check']}: no answer or server error")
                    continue
                why = {f: next((w for v, c, f_, w in KNOWN if v == version and c == row["check"] and f_ == f), None)
                       for f in row["differs"]}
                if any(w is None for w in why.values()):
                    bad.append(f"{row['check']}: {', '.join(f for f, w in why.items() if w is None)}")
                elif why:
                    row["known"] = sorted(set(why.values()))
                    known.append(f"{row['check']} {', '.join(why)}")
            agree = sum(not r["differs"] for r in rows)
            if bad:
                rec.update(result="FAIL", note="; ".join(bad))
            elif known:
                rec.update(result="known", note=f"{agree} of {len(rows)} checks agree; known differences: "
                           + "; ".join(known) + " (" + " / ".join(sorted({w for r in rows for w in r.get("known", [])})) + ")")
            else:
                rec.update(result="pass", note=f"{len(rows)} checks agree")
        else:
            other = "rxnorm-v2" if system != RXN else "loinc-v2"
            js = start_js(args, d / "js-stock", path, other)
            js.stop()
            log = js.log.read_text(errors="replace")
            clean = js.error and (f"the file holds {system}, not" in log or "which this server does not implement" in log)
            rec["stock_js"] = {"started": js.error is None, "log": tail(js.log, 3)}
            rec.update(result="pass" if clean else "FAIL",
                       note=("stock JS refuses it at startup (says why)") if clean
                       else "stock JS did not refuse the file cleanly")
            if not args.no_generic:
                js = start_js(args, d / "js-generic", path, other, any_system=True)
                if js.error:
                    rec["generic_js"] = {"error": js.error, "log": tail(js.log)}
                    js.stop()
                else:
                    rust = start_rust(args, d, path)
                    try:
                        rows = compare(checks, rust, js, system) if not rust.error else []
                    finally:
                        rust.stop()
                        js.stop()
                    rec["generic_js"] = {"checks": rows, "differing": [r["check"] for r in rows if r["differs"]]}
        rec["seconds"] = round(time.time() - t0, 1)
    if not args.keep:
        for sub in ("js", "js-stock", "js-generic"):
            shutil.rmtree(d / sub / "terminology-cache", ignore_errors=True)
        for f in d.glob("sessions.sqlite*"):
            f.unlink()
    return rec


def line(rec):
    name = rec["file"].replace(str(Path.home()), "~")
    out = f"{rec['result']:5} {name}\n      {rec.get('system') or ''} {rec.get('version') or ''}: {rec.get('note', '')}"
    g = rec.get("generic_js")
    if g:
        if "error" in g:
            out += f"\n      generic JS provider (information): did not start: {g['error']}"
        else:
            out += (f"\n      generic JS provider (information): {len(g['checks']) - len(g['differing'])} of "
                    f"{len(g['checks'])} checks agree" + (f"; differ: {', '.join(g['differing'])}" if g["differing"] else ""))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--manifest", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True, help="run directory (must not exist)")
    ap.add_argument("--js", type=Path, default=DEFAULT_JS, help="JS FHIRsmith checkout with node_modules (PR #405)")
    ap.add_argument("--server", type=Path, default=ROOT.parents[1] / "target/release/fhirsmith-next")
    ap.add_argument("--only", action="append", help="only editions whose path contains this (repeatable)")
    ap.add_argument("--lock", default=str(DEFAULT_LOCK) if DEFAULT_LOCK.parent.is_dir() else "",
                    help="file locked while servers run ('' for none)")
    ap.add_argument("--startup-seconds", type=int, default=180)
    ap.add_argument("--no-generic", action="store_true", help="skip the informational generic-provider probe")
    ap.add_argument("--keep", action="store_true", help="keep the JS data directories")
    args = ap.parse_args()
    args.out = args.out.resolve()
    args.js = args.js.resolve()
    args.server = args.server.resolve()
    if not args.server.is_file():
        raise SystemExit(f"no server binary at {args.server}")
    args.out.mkdir(parents=True)
    records = []
    js_commit = subprocess.run(["git", "-C", str(args.js), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    for i, (path, explicit_id) in enumerate(resolve_editions(args.manifest.resolve())):
        if args.only and not any(s in str(path) for s in args.only):
            continue
        try:
            rec = check_edition(args, i, path, explicit_id)
        except Exception as e:  # a tool failure is a failed check, with its reason
            rec = {"file": str(path), "result": "FAIL", "note": f"tool error: {e!r}"}
        records.append(rec)
        print(line(rec), flush=True)
    failed = [r for r in records if r["result"] == "FAIL"]
    head = (f"JS {args.js} {js_commit}; server {args.server}; manifest {args.manifest}\n"
            f"{len(records)} editions: {sum(r['result'] == 'pass' for r in records)} pass, "
            f"{sum(r['result'] == 'known' for r in records)} pass with known differences, "
            f"{len(failed)} fail, {sum(r['result'] == 'skip' for r in records)} skipped")
    (args.out / "report.json").write_text(json.dumps({"js_checkout": str(args.js), "js_commit": js_commit,
                                                      "server": str(args.server), "manifest": str(args.manifest.resolve()),
                                                      "editions": records}, indent=1, default=list) + "\n")
    (args.out / "report.txt").write_text(head + "\n" + "\n".join(line(r) for r in records) + "\n")
    print(head)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
