#!/usr/bin/env python3
"""Times individual requests of the Round 0 cases, one at a time, and labels each
with the kind of query it is.

run_matrix.py times whole cases at 50 clients; a case's time hides which kinds
of request cost what.  This tool sends a fixed, seeded sample of every case's
pool to one server at a time, one request at a time, twice, and writes one
JSON line per answer.  query_cost_report.py turns those lines into a per-kind
comparison between servers.

  plan     draw the sample once (the same requests go to every server)
  verify   check the request builder against the requests k6 actually sent
           (the capture logs of a run_matrix.py run)
  run      send a sample to a server that is already running
  session  start a server the way run_matrix.py does, run, stop it

The request for a pool entry is built by request_for(), a line-for-line port
of the upstream k6 lib/fhir.js builders and each case script's `request`
function; `verify` proves the port by comparing with k6's own request log.
"""
import argparse
import fcntl
import hashlib
import http.client
import json
import os
import random
import re
import subprocess
import sys
import time
from collections import defaultdict
from pathlib import Path
from urllib.parse import quote, urlsplit

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

CASES = ["LK01", "LK02", "LK03", "LK04", "LK05", "VC01", "VC02", "VC03", "SS01", "CM01", "CM02", "FS01",
         "EX01", "EX02", "EX03", "EX04", "EX05", "EX06", "EX07", "EX08"]
SNOMED = "http://snomed.info/sct"
LOINC = "http://loinc.org"
RXNORM = "http://www.nlm.nih.gov/research/umls/rxnorm"
LOCK = Path.home() / "hobby/.agent-scratch/MEASURE.lock"


# ---------------------------------------------------------------- requests

def enc(text):
    """JavaScript encodeURIComponent."""
    return quote(str(text), safe="-_.!~*'()")


def js_string(value):
    if value is True:
        return "true"
    if value is False:
        return "false"
    return str(value)


def post(path, parameters):
    return {"method": "POST", "path": path,
            "body": json.dumps({"resourceType": "Parameters", "parameter": parameters},
                               separators=(",", ":"), ensure_ascii=False)}


def lookup(system, code, version=None):
    path = f"/CodeSystem/$lookup?system={enc(system)}&code={enc(code)}"
    if version:
        path += f"&version={enc(version)}"
    return {"method": "GET", "path": path}


def vs_validate(url, system, code, display=None):
    path = f"/ValueSet/$validate-code?url={enc(url)}&system={enc(system)}&code={enc(code)}"
    if display:
        path += f"&display={enc(display)}"
    return {"method": "GET", "path": path}


def expand_get(url, filter=None, count=None, offset=None):
    path = f"/ValueSet/$expand?url={enc(url)}"
    if filter is not None:
        path += f"&filter={enc(filter)}"
    if count is not None:
        path += f"&count={count}"
    if offset is not None:
        path += f"&offset={offset}"
    return {"method": "GET", "path": path}


def expand_post(value_set, filter=None, count=None):
    params = [{"name": "valueSet", "resource": value_set}]
    if filter is not None:
        params.append({"name": "filter", "valueString": filter})
    if count is not None:
        params.append({"name": "count", "valueInteger": count})
    return post("/ValueSet/$expand", params)


def translate(url, system, code, target):
    return {"method": "GET", "path": f"/ConceptMap/$translate?url={enc(url)}&system={enc(system)}"
                                     f"&code={enc(code)}&target={enc(target)}"}


def filtered(system, entry, filter=None):
    return expand_post({"resourceType": "ValueSet",
                        "compose": {"include": [{"system": system, "filter": f} for f in entry["include"]]}},
                       filter, entry.get("count"))


def request_for(case, e, ex03_count=20):
    """The request the case's k6 script sends for pool entry e."""
    if case == "LK01":
        return lookup(SNOMED, e)
    if case == "LK02":
        return lookup(LOINC, e)
    if case == "LK03":
        return lookup(e[0], e[1], e[2])
    if case == "LK04":
        return lookup(RXNORM, e)
    if case == "LK05":
        return lookup(SNOMED, e)
    if case == "VC01":
        return vs_validate(SNOMED + "?fhir_vs", SNOMED, e)
    if case == "VC02":
        return vs_validate(SNOMED + "?fhir_vs", SNOMED, e[0], e[1])
    if case == "VC03":
        return vs_validate(e["valueSetUrl"], SNOMED, e["code"])
    if case == "SS01":
        return {"method": "GET", "path": f"/CodeSystem/$subsumes?system={enc(SNOMED)}"
                                         f"&codeA={enc(e['codeA'])}&codeB={enc(e['codeB'])}"}
    if case == "CM01":
        return translate(e["url"], SNOMED, e["code"], SNOMED)
    if case == "CM02":
        return translate(e["url"], e["system"], e["code"], e["target"])
    if case == "FS01":
        qs = "&".join(f"{k}={enc(js_string(v))}" for k, v in e["params"].items())
        return {"method": "GET", "path": f"/{e['resourceType']}?{qs}"}
    if case == "EX01":
        return expand_get(f"{SNOMED}?fhir_vs=isa/{e['concept']}", None, e.get("count"), e.get("offset"))
    if case == "EX03":
        return expand_get(SNOMED + "?fhir_vs", e, ex03_count)      # the script draws 20 or 100 at random
    if case == "EX04":
        return expand_get(e["url"], e.get("filter"), e.get("count"))
    if case in ("EX02", "EX05"):
        return filtered(SNOMED, e)
    if case == "EX06":
        return filtered(RXNORM, e)
    if case == "EX07":
        return expand_post({"resourceType": "ValueSet", "compose": {"include": [{"system": s} for s in e["systems"]]}},
                           e.get("filter"), e.get("count"))
    if case == "EX08":
        return filtered(SNOMED, e, e.get("textFilter"))
    raise ValueError(case)


def k6_key(req):
    return f"{req['method']} {req['path']} {req.get('body') or ''}"


# ---------------------------------------------------------------- kinds

def bucket(n):
    if n is None:
        return "size unknown"
    if n < 100:
        return "<100"
    if n < 10_000:
        return "<10k"
    if n < 100_000:
        return "<100k"
    return "≥100k"


def words(text):
    n = len(str(text).split())
    return f"{n} word" + ("" if n == 1 else "s")


def page(count):
    if count is None:
        return "no count"
    if count <= 100:
        return "count ≤100"
    return f"count {count}"


def include_kind(group, sizes, rxnorm=False):
    parts = []
    for f in group:
        if rxnorm:
            parts.append(f"{f['property']} {f['op']}")
        elif f["op"] in ("is-a", "descendent-of"):
            parts.append(f"{f['op']} X({bucket(sizes.get(f['value']))})")
        elif f["op"] == "=":
            parts.append("attribute =")
        else:
            parts.append(f["op"])
    return "[" + " + ".join(sorted(parts)) + "]"


def includes_kind(entry, sizes, rxnorm=False):
    kinds = sorted(include_kind(g, sizes, rxnorm) for g in entry["include"])
    return ("1 include " if len(kinds) == 1 else f"{len(kinds)} includes ") + " ∪ ".join(kinds)


def family(system):
    if "dicom.nema.org" in system:
        return "DICOM DCM"
    if "terminology.hl7.org/CodeSystem/v3-" in system:
        return "THO v3"
    if "terminology.hl7.org/CodeSystem/v2-" in system:
        return "THO v2"
    if "terminology.hl7.org" in system:
        return "THO other"
    if system.startswith("http://hl7.org/fhir/"):
        return "FHIR core"
    return "other package"


def kind_of(case, e, sizes):
    """What kind of query this is, from the pool entry alone.  The report adds
    the size of the answer (as the reference server gave it)."""
    if case in ("LK01", "LK02", "LK04"):
        return "lookup " + {"LK01": "SNOMED", "LK02": "LOINC", "LK04": "RxNorm"}[case] + " code that exists"
    if case == "LK03":
        return f"lookup package CodeSystem code ({family(e[0])}), version given"
    if case == "LK05":
        return "lookup SNOMED code that does not exist"
    if case == "VC01":
        return "validate SNOMED code in all-of-SNOMED ValueSet"
    if case == "VC02":
        return "validate SNOMED code + display in all-of-SNOMED ValueSet"
    if case == "VC03":
        concept = e["valueSetUrl"].rsplit("/", 1)[-1]
        return f"validate SNOMED code in isa/X ValueSet, X({bucket(sizes.get(concept))})"
    if case == "SS01":
        return f"subsumes SNOMED pair, pool expects {e.get('expected')}"
    if case == "CM01":
        return "translate SNOMED historical association (implicit map)"
    if case == "CM02":
        return "translate with package ConceptMap"
    if case == "FS01":
        params = e["params"]
        if "url" in params:
            return f"search {e['resourceType']} by " + "+".join(k for k in params if k != "_count")
        return f"list {e['resourceType']} summaries (_count, _summary=true)"
    if case == "EX01":
        count = "count ≤10" if e["count"] <= 10 else "count 100–1000"
        return (f"expand isa/X by URL, X({bucket(sizes.get(e['concept']))}); {count}; "
                + ("offset 0" if not e.get("offset") else "offset >0"))
    if case in ("EX02", "EX05"):
        return f"expand SNOMED {includes_kind(e, sizes)}; no text; {page(e.get('count'))}"
    if case == "EX08":
        return f"expand SNOMED {includes_kind(e, sizes)}; text {words(e['textFilter'])}; {page(e.get('count'))}"
    if case == "EX06":
        return f"expand RxNorm {includes_kind(e, sizes, True)}; no text; {page(e.get('count'))}"
    if case == "EX03":
        shortest = min(len(w) for w in e.split()) if e.split() else 0
        length = "1–2 chars" if shortest <= 2 else "3–4 chars" if shortest <= 4 else "≥5 chars"
        return f"expand all SNOMED with text filter, {words(e)}, shortest word {length}"
    if case == "EX04":
        text = f"text {words(e['filter'])}" if e.get("filter") is not None else "no text"
        return f"expand VSAC ValueSet by URL; {text}; {page(e.get('count'))}"
    if case == "EX07":
        names = "+".join({"http://snomed.info/sct": "SNOMED", LOINC: "LOINC", RXNORM: "RxNorm"}.get(s, s) for s in e["systems"])
        count = "count 10" if e["count"] <= 10 else "count 200–400"
        return f"expand {names} whole systems with text filter, {words(e['filter'])}; {count}"
    raise ValueError(case)


def hierarchy_operands(case, e):
    if case == "EX01":
        return [e["concept"]]
    if case == "VC03":
        return [e["valueSetUrl"].rsplit("/", 1)[-1]]
    if case in ("EX02", "EX05", "EX08"):
        return [f["value"] for g in e["include"] for f in g if f["op"] in ("is-a", "descendent-of")]
    return []


# ---------------------------------------------------------------- http

class Client:
    def __init__(self, base, timeout):
        self.url = urlsplit(base)
        self.timeout = timeout
        self.conn = None

    def send(self, req):
        """Returns (ms, status, body bytes).  Status 0 is a transport failure or timeout."""
        headers = {"Accept": "application/fhir+json"}
        body = None
        if req["method"] == "POST":
            headers["Content-Type"] = "application/fhir+json"
            body = req["body"].encode()
        for attempt in (1, 2):
            if self.conn is None:
                self.conn = http.client.HTTPConnection(self.url.hostname, self.url.port, timeout=self.timeout)
                try:
                    self.conn.connect()
                except OSError as error:
                    self.conn = None
                    return 0.0, 0, repr(error).encode()
                fresh = True
            else:
                fresh = False
            began = time.perf_counter()
            try:
                self.conn.request(req["method"], self.url.path + req["path"], body=body, headers=headers)
                response = self.conn.getresponse()
                data = response.read()
                return (time.perf_counter() - began) * 1000, response.status, data
            except (http.client.RemoteDisconnected, BrokenPipeError, ConnectionResetError) as error:
                # an idle keep-alive connection the server closed: retry once on a new one
                self.close()
                if fresh or attempt == 2:
                    return (time.perf_counter() - began) * 1000, 0, repr(error).encode()
            except Exception as error:      # timeout and anything else
                self.close()
                return (time.perf_counter() - began) * 1000, 0, repr(error).encode()

    def close(self):
        if self.conn is not None:
            try:
                self.conn.close()
            except Exception:
                pass
            self.conn = None

    def wait_until_answering(self, seconds):
        began = time.monotonic()
        while time.monotonic() - began < seconds:
            ms, status, _ = self.send({"method": "GET", "path": "/metadata?_summary=true"})
            if status:
                return time.monotonic() - began
            time.sleep(1)
        return None


def classify(case, status, j):
    """As tools/measure/checked.js."""
    if status == 0 or status >= 500:
        return "error"
    not_found = status == 404 or (isinstance(j, dict) and j.get("resourceType") == "OperationOutcome"
                                  and (j.get("issue") or [{}])[0].get("code") == "not-found")
    if case == "LK05":
        return "negative" if not_found else ("full" if status == 200 else "error")
    if status != 200 or not isinstance(j, dict):
        return "error"
    kind = j.get("resourceType")
    if kind == "ValueSet":
        if "expansion" not in j:
            return "error"
        return "full" if j["expansion"].get("contains") else "empty"
    if kind == "Bundle":
        return "full" if j.get("entry") else "empty"
    if kind == "Parameters":
        for p in j.get("parameter") or []:
            if p.get("name") == "result" and p.get("valueBoolean") is False:
                return "negative"
        return "full"
    return "error"


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def measure_answer(j):
    """Size and content of an answer in a form that can be compared across servers."""
    if not isinstance(j, dict):
        return {}
    kind = j.get("resourceType")
    if kind == "ValueSet" and "expansion" in j:
        rows = j["expansion"].get("contains") or []
        codes = [f"{c.get('system')}|{c.get('code')}" for c in rows]
        return {"total": j["expansion"].get("total"), "rows": len(rows),
                "ordered": sha(" ".join(codes)), "set": sha(" ".join(sorted(codes)))}
    if kind == "Bundle":
        urls = sorted(f"{(x.get('resource') or {}).get('url')}|{(x.get('resource') or {}).get('version')}"
                      for x in j.get("entry") or [])
        return {"total": j.get("total"), "rows": len(urls), "set": sha(" ".join(urls))}
    if kind == "Parameters":
        out, targets, properties, designations = {}, [], 0, 0
        for p in j.get("parameter") or []:
            name = p.get("name")
            if name == "result":
                out["result"] = p.get("valueBoolean")
            elif name == "outcome":
                out["outcome"] = p.get("valueCode") or p.get("valueString")
            elif name == "display":
                out["display"] = p.get("valueString")
            elif name == "property":
                properties += 1
            elif name == "designation":
                designations += 1
            elif name == "match":
                for part in p.get("part") or []:
                    if part.get("name") == "concept" and part.get("valueCoding"):
                        targets.append(f"{part['valueCoding'].get('system')}|{part['valueCoding'].get('code')}")
        if targets:
            out["targets"] = " ".join(sorted(targets))
        if properties or designations:
            out["properties"], out["designations"] = properties, designations
        return out
    if kind == "OperationOutcome":
        issue = (j.get("issue") or [{}])[0]
        return {"issue": issue.get("code"), "text": ((issue.get("details") or {}).get("text") or issue.get("diagnostics") or "")[:160]}
    return {"type": kind}


def loadavg():
    return Path("/proc/loadavg").read_text().split()[:3]


# ---------------------------------------------------------------- plan

def pool_file(root, case):
    script = (Path(root) / case[:2] / f"{case}.js").read_text()
    return Path(root) / "pools" / re.search(r"loadPool\('([^']+)'\)", script).group(1)


def load_pools(specs):
    pools = {}
    for spec in specs:
        name, root = spec.split("=", 1)
        pools[name] = {case: json.loads(pool_file(root, case).read_text()) for case in CASES}
    return pools


def resolve_sizes(pools, base, cache):
    """Members of isa/X for every hierarchy operand in the pools, asked of a running server."""
    sizes = json.loads(cache.read_text()) if cache.exists() else {}
    wanted = sorted({c for by_case in pools.values() for case, entries in by_case.items()
                     for e in entries for c in hierarchy_operands(case, e)} - set(sizes))
    if not wanted and None not in sizes.values():
        return sizes
    if not base:
        raise SystemExit(f"{len(wanted)} hierarchy operands have no size yet; pass --sizes-base")
    client = Client(base, 60)
    for i, concept in enumerate(wanted):
        _, status, body = client.send(expand_get(f"{SNOMED}?fhir_vs=isa/{concept}", None, 1))
        try:
            sizes[concept] = json.loads(body)["expansion"].get("total")
        except Exception:
            sizes[concept] = None
        if i % 5000 == 0:
            print(f"sizes {i}/{len(wanted)}", flush=True)
    # The Rust server gives no total for a hierarchy it does not count (over 10,000
    # members); find the size by bisecting on the offset of a one-row page.
    def has_row(concept, offset):
        _, status, body = client.send(expand_get(f"{SNOMED}?fhir_vs=isa/{concept}", None, 1, offset))
        return bool(json.loads(body)["expansion"].get("contains"))
    for concept in [c for c, n in sizes.items() if n is None]:
        try:
            low, high = 0, 1 << 21                 # has_row(low) is true, has_row(high) false
            if not has_row(concept, 0):
                sizes[concept] = 0
                continue
            while high - low > 1:
                middle = (low + high) // 2
                low, high = (middle, high) if has_row(concept, middle) else (low, middle)
            sizes[concept] = high
        except Exception as error:
            print("no size for", concept, repr(error), flush=True)
    cache.write_text(json.dumps(sizes))
    return sizes


def plan(args):
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    pools = load_pools(args.pools)
    sizes = resolve_sizes(pools, args.sizes_base, out / "operand_sizes.json")
    rng = random.Random(args.seed)
    summary = []
    with open(out / "sample.jsonl", "w") as f:
        for case in CASES:
            for pool_name, by_case in pools.items():
                entries = by_case[case]
                strata = defaultdict(list)
                for index, e in enumerate(entries):
                    strata[kind_of(case, e, sizes)].append(index)
                chosen = {}
                for kind, members in sorted(strata.items()):
                    share = round(args.per_cell * len(members) / len(entries))
                    take = min(len(members), max(args.per_kind, share))
                    chosen[kind] = rng.sample(members, take)
                # Rarest kinds first in each round, so a server too slow for the whole
                # sample still answers some of every kind.
                order, depth = [], 0
                kinds = sorted(chosen, key=lambda k: (len(strata[k]), k))
                while True:
                    row = [(k, chosen[k][depth]) for k in kinds if depth < len(chosen[k])]
                    if not row:
                        break
                    order += row
                    depth += 1
                for position, (kind, index) in enumerate(order):
                    e = entries[index]
                    extra = {}
                    if case == "EX03":
                        extra["ex03_count"] = rng.choice([20, 100])
                    req = request_for(case, e, **extra)
                    f.write(json.dumps({
                        "id": f"{case}.{pool_name}.{index}", "case": case, "pool": pool_name, "position": position,
                        "index": index, "entry": e, "kind": kind,
                        # how many pool entries this sampled request stands for
                        "weight": round(len(strata[kind]) / len(chosen[kind]), 4),
                        "pool_entries": len(entries), **req}, ensure_ascii=False) + "\n")
                summary.append({"case": case, "pool": pool_name, "pool_entries": len(entries), "sampled": len(order),
                                "kinds": {k: [len(strata[k]), len(chosen[k])] for k in kinds}})
                print(f"{case} {pool_name}: {len(entries)} entries, {len(strata)} kinds, {len(order)} sampled", flush=True)
    (out / "sample.summary.json").write_text(json.dumps({"seed": args.seed, "per_cell": args.per_cell,
                                                         "per_kind": args.per_kind, "pools": args.pools,
                                                         "cells": summary}, indent=1, ensure_ascii=False))


def verify(args):
    """Every request k6 logged for a pool must be one this tool builds for that pool."""
    pools = load_pools(args.pools)
    bad = 0
    for pool_name, by_case in pools.items():
        for case in CASES:
            built = set()
            for e in by_case[case]:
                for count in ((20, 100) if case == "EX03" else (20,)):
                    built.add(k6_key(request_for(case, e, count)))
            log = Path(args.captures) / pool_name / f"{case}.jsonl"
            seen = set()
            for line in log.read_text().splitlines() if log.exists() else []:
                try:
                    seen.add(json.loads(line)["key"])
                except (ValueError, KeyError):
                    pass
            missing = seen - built
            bad += len(missing)
            print(f"{case} {pool_name}: k6 sent {len(seen)} distinct requests, {len(seen) - len(missing)} built identically"
                  + (f"; NOT built: {sorted(missing)[:2]}" if missing else ""))
    raise SystemExit(1 if bad else 0)


# ---------------------------------------------------------------- run

def run(args, base=None, server=None):
    base, server = base or args.base, server or args.server
    out = Path(args.out)
    rows = [json.loads(line) for line in Path(args.sample).read_text().splitlines()]
    if args.only:
        only = set(Path(args.only).read_text().split())
        rows = [r for r in rows if r["id"] in only]
    cells = defaultdict(list)
    for r in rows:
        cells[(r["case"], r["pool"])].append(r)
    passes = [int(p) for p in args.passes.split(",")]
    client = Client(base, args.timeout)
    began_run, load_start = time.time(), loadavg()
    cell_log = []
    with open(out / f"{server}.jsonl", "a") as f:
        for (case, pool_name), cell in cells.items():
            if args.cases and case not in args.cases.split(","):
                continue
            with open(LOCK, "a") as lock:
                waited = time.time()
                fcntl.flock(lock, fcntl.LOCK_EX)
                waited = time.time() - waited
                answered = None                     # ids the first pass got to; later passes send the same
                info = {"case": case, "pool": pool_name, "sample": len(cell), "lock_wait_s": round(waited, 1),
                        "load_before": loadavg()[0], "passes": {}}
                for number in passes:
                    began, sent, timeouts = time.monotonic(), 0, 0
                    for r in cell:
                        if answered is not None and r["id"] not in answered:
                            continue
                        if answered is None and time.monotonic() - began > args.budget:
                            break
                        ms, status, body = client.send(r)
                        try:
                            j = json.loads(body) if status else None
                        except ValueError:
                            j = None
                        row = {"id": r["id"], "case": case, "pool": pool_name, "kind": r["kind"], "entry": r["entry"],
                               "pass": number, "ms": round(ms, 3), "status": status, "class": classify(case, status, j),
                               "bytes": len(body), **measure_answer(j)}
                        if status == 0:
                            row["failure"] = body.decode(errors="replace")[:200]
                            timeouts += 1
                            back = client.wait_until_answering(args.recover)
                            row["server_answered_again_after_s"] = None if back is None else round(back, 1)
                            if back is None:
                                f.write(json.dumps(row, ensure_ascii=False) + "\n")
                                raise SystemExit(f"{server} stopped answering during {case} {pool_name}")
                        f.write(json.dumps(row, ensure_ascii=False) + "\n")
                        sent += 1
                        if answered is None and timeouts >= args.max_failures:
                            break
                    if answered is None:
                        answered = {r["id"] for r in cell[:sent]}
                    info["passes"][number] = {"sent": sent, "seconds": round(time.monotonic() - began, 1), "failures": timeouts}
                    f.flush()
                info["load_after"] = loadavg()[0]
                fcntl.flock(lock, fcntl.LOCK_UN)
            cell_log.append(info)
            print(f"{server} {case} {pool_name}: " + ", ".join(
                f"pass {n}: {p['sent']} in {p['seconds']} s" + (f" ({p['failures']} failed)" if p["failures"] else "")
                for n, p in info["passes"].items()) + f"; load {info['load_before']}", flush=True)
    record = {"server": server, "base": base, "sample": args.sample, "only": args.only, "passes": passes,
              "budget_s_per_cell_pass": args.budget, "timeout_s": args.timeout,
              "started": time.strftime("%Y-%m-%dT%H:%M:%S%z", time.localtime(began_run)),
              "seconds": round(time.time() - began_run, 1), "load_average_start": load_start,
              "load_average_end": loadavg(), "cells": cell_log}
    with open(out / "runs.jsonl", "a") as f:
        f.write(json.dumps(record) + "\n")
    return record


def session(args):
    """Start one server the way run_matrix.py does, run the sample, stop the server."""
    import run_matrix
    os.environ["FHIRSMITH_EXPANSION_ORDER"] = "off"
    out = Path(args.out)
    if args.server.startswith("rust-"):
        server = run_matrix.Rust(args, args.server[5:])
    elif args.server == "termbox":
        server = run_matrix.TermBox(args)
        # leave nothing behind: `down` (containers only; the data volume stays), not `stop`
        server.stop = lambda: server.compose("down")
    else:
        server = run_matrix.Node(args, args.server, args.node_port)
    began = time.time()
    try:
        started = server.start(out)
    except Exception as error:
        try:
            server.stop()
        except Exception:
            pass
        raise SystemExit(f"{args.server} did not start: {error}")
    row = {"kind": "server", "server": args.server, **started, "memory_at_load": server.memory(),
           "pid": getattr(getattr(server, "proc", None), "pid", getattr(server, "pid", None))}
    print(json.dumps({k: v for k, v in row.items() if k != "reuse_at_start"}), flush=True)
    try:
        if args.sizes_only:
            pools = load_pools(args.pools)
            resolve_sizes(pools, server.base, out / "operand_sizes.json")
        else:
            row["run"] = {k: v for k, v in run(args, server.base, args.server).items() if k != "cells"}
    finally:
        row["memory_at_end"] = server.memory()
        if args.server.startswith("rust-"):
            row["reuse_at_end"] = server.reuse_counters()
        server.stop()
        row["session_seconds"] = round(time.time() - began, 1)
        with open(out / "servers.jsonl", "a") as f:
            f.write(json.dumps(row) + "\n")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)

    def pools_option(s):
        s.add_argument("--pools", nargs="+", required=True, help="NAME=K6ROOT (a k6 tree with the case scripts and pools/)")

    s = sub.add_parser("plan")
    pools_option(s)
    s.add_argument("--out", required=True)
    s.add_argument("--seed", default="querycost-1")
    s.add_argument("--per-cell", type=int, default=500)
    s.add_argument("--per-kind", type=int, default=30)
    s.add_argument("--sizes-base", help="base URL of a running server to ask for isa/X sizes")

    s = sub.add_parser("verify")
    pools_option(s)
    s.add_argument("--captures", required=True, help="WORK/capture/SERVER of a run_matrix.py run")

    def run_options(s):
        s.add_argument("--sample", required=True)
        s.add_argument("--out", required=True)
        s.add_argument("--server", required=True)
        s.add_argument("--passes", default="1,2")
        s.add_argument("--only", help="file of sample ids; send only these")
        s.add_argument("--cases", default="")
        s.add_argument("--budget", type=float, default=600, help="seconds the first pass of one case and pool may take")
        s.add_argument("--timeout", type=float, default=60, help="seconds for one request")
        s.add_argument("--recover", type=float, default=300, help="seconds to wait for a server after a failed request")
        s.add_argument("--max-failures", type=int, default=5, help="failed requests after which a case's first pass stops")

    s = sub.add_parser("run")
    run_options(s)
    s.add_argument("--base", required=True)

    s = sub.add_parser("session")
    run_options(s)
    pools_option(s)
    s.add_argument("--sizes-only", action="store_true", help="only resolve isa/X sizes into OUT/operand_sizes.json")
    s.add_argument("--manifest")
    s.add_argument("--rust-binary")
    s.add_argument("--rust-port", type=int, default=50741)
    s.add_argument("--node-port", type=int, default=19811)
    s.add_argument("--server-cpus", default="0-2,6-8")

    args = p.parse_args()
    {"plan": plan, "verify": verify, "run": run, "session": session}[args.command](args)


if __name__ == "__main__":
    main()
