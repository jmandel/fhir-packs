#!/usr/bin/env python3
"""Generate the supplement workload (task 87): synthetic CodeSystem supplements, a server
manifest that installs some of them, and the request list.

    benchmarks/supplements/gen.py --out DIR [--editions DIR]

Everything is derived deterministically from the edition files (codes are taken at an even
stride in concept-id order), so the same editions give the same workload. See README.md for
what each case is.
"""
import argparse
import hashlib
import json
import sqlite3
from pathlib import Path

HOME = Path.home()
SCRATCH = HOME / "hobby/.agent-scratch"
EDITIONS = SCRATCH / "fhirsmith-next/editions-t1"
ATC = SCRATCH / "chaos-data/tc/fhir.tx.support#1.0.4/package/CodeSystem-atc.json"
UZ = SCRATCH / "suppdisk/loinc-supplement-uz.json"
LANG = SCRATCH / "engine-pr-fixes/cut/tx/data/lang.dat"
SCT, LOINC, ATCU = "http://snomed.info/sct", "http://loinc.org", "http://www.whocc.no/atc"
SCT_VERSION = "http://snomed.info/sct/900000000000207008/version/20260701"

# base -> (property the base itself owns, value the supplement gives it)
OWNED = {"sct": ("definitionStatusId", "900000000000073002", "valueCode"),
         "loinc": ("ORDER_OBS", "Both", "valueString"),
         "atc": ("dddUnit", "mg", "valueString")}
SYSTEM = {"sct": SCT, "loinc": LOINC, "atc": ATCU}
# supply mode, size: installed (in manifest) or request (tx-resource)
MODES = {
    "sct": [("inst", 1000), ("inst", 50000), ("inst", 500000), ("req", 1000), ("req", 50000)],
    "loinc": [("inst", 1000), ("inst", 50000), ("req", 1000), ("req", 50000)],
    "atc": [("inst", 1000), ("inst", 5000), ("req", 1000), ("req", 5000)],
}
# a request-supplied 500k supplement is ~100 MB per request: only these effects
REQ_500K = ["decorate", "filter-ext-eq", "text-supp-grp"]


def base_codes(base, editions):
    if base == "atc":
        r = json.loads(ATC.read_text())
        out, stack = [], list(reversed(r["concept"]))
        while stack:
            c = stack.pop()
            out.append((c["code"], c.get("display", "")))
            stack.extend(reversed(c.get("concept", [])))
        return out
    path = editions / ("sct-intl-20260701.db" if base == "sct" else "loinc-2.82.db")
    with sqlite3.connect(f"file:{path}?mode=ro", uri=True) as db:
        where = "" if base == "sct" else "WHERE code LIKE '%-%' AND code NOT LIKE 'L%'"
        return db.execute(f"SELECT code, coalesce(display,'') FROM concept {where} ORDER BY id").fetchall()


def supplement(base, size, mode, codes):
    url = f"urn:task87:supp:{base}:{mode}:{size}"
    key, value, vtype = OWNED[base]
    step = len(codes) / size
    concepts = []
    for i in range(size):
        code, display = codes[int(i * step)]
        review = "approved" if i % 20 < 14 else "draft" if i % 20 < 19 else "retired"  # 70/25/5 %
        props = [{"code": "x-review", "valueCode": review},
                 {"code": "x-score", "valueString": f"{(i * 37) % 1000:03d}"}]
        if i % 10 == 0:
            props.append({"code": key, vtype: value})
        concepts.append({"code": code,
                         "designation": [{"language": "nl", "value": f"{display} grp{i % 20:02d} kv{i % 1000:03d}"}],
                         "property": props})
    return {
        "resourceType": "CodeSystem", "id": f"task87-{base}-{mode}-{size}", "url": url, "version": "1",
        "name": f"Task87{base.upper()}{mode}{size}", "status": "active", "content": "supplement",
        "supplements": SYSTEM[base],
        "property": [{"code": "x-review", "type": "code"}, {"code": "x-score", "type": "string"},
                     {"code": key, "type": "code" if vtype == "valueCode" else "string"}],
        "concept": concepts,
    }


def params(*parts):
    return {"resourceType": "Parameters", "parameter": [p for p in parts if p]}


def p(name, **v):
    return {"name": name, **v}


def vs(system, filters=None, version=None):
    inc = {"system": system}
    if version:
        inc["version"] = version
    if filters:
        inc["filter"] = filters
    return {"resourceType": "ValueSet", "status": "active", "compose": {"include": [inc]}}


def filt(prop, op, value):
    return {"property": prop, "op": op, "value": value}


def effects(base, codes):
    """(effect name, builder(supp_parts) -> (path, body)). supp_parts are the parameters that
    apply the supplement (empty for the control)."""
    sysu = SYSTEM[base]
    key, value, _ = OWNED[base]
    decorate_vs = {"sct": vs(SCT, [filt("concept", "is-a", "64572001")]),
                   "loinc": vs(LOINC), "atc": vs(ATCU)}[base]
    both_word = {"sct": "fracture", "loinc": "blood", "atc": "preparations"}[base]
    member = lambda i: codes[int(i * len(codes) / 1000)][0]  # code index i of the 1k supplement
    out = []

    def expand(name, valueset, *extra, count=50):
        out.append((name, lambda s, vs_=valueset, ex=extra, c=count: (
            "/r4/ValueSet/$expand",
            params(p("valueSet", resource=vs_), p("count", valueInteger=c), *ex, *s))))

    expand("decorate", decorate_vs, p("includeDesignations", valueBoolean=True),
           p("property", valueString="x-review"), p("displayLanguage", valueCode="nl"), count=100)
    for tag, prop, ops in [("ext", "x-review", [("eq", "=", "draft"), ("in", "in", "draft,retired"),
                                                ("notin", "not-in", "approved,draft"),
                                                ("exists", "exists", "true"), ("notexists", "exists", "false")]),
                           ("ext", "x-score", [("regex", "regex", "1[0-4][0-9]")]),
                           ("own", key, [("eq", "=", value), ("in", "in", f"{value},zz-none"),
                                         ("notin", "not-in", value), ("exists", "exists", "true"),
                                         ("regex", "regex", value[:3] + ".*")])]:
        for opname, op, val in ops:
            expand(f"filter-{tag}-{opname}", vs(sysu, [filt(prop, op, val)]))
    for tag, q in [("supp-grp", "grp07"), ("supp-kv", "kv042"), ("both", both_word), ("neither", "qqqzzx")]:
        expand(f"text-{tag}", vs(sysu), p("filter", valueString=q), p("displayLanguage", valueCode="nl"))
    expand("text-and-filter", vs(sysu, [filt("x-review", "=", "draft")]), p("filter", valueString=both_word),
           p("displayLanguage", valueCode="nl"))
    draft_vs = vs(sysu, [filt("x-review", "=", "draft")])
    for tag, i in [("in", 14), ("out", 3)]:  # 1k supplement concept 14 is draft, 3 approved
        out.append((f"validate-{tag}", lambda s, i=i: ("/r4/ValueSet/$validate-code", params(
            p("valueSet", resource=draft_vs), p("system", valueUri=sysu), p("code", valueCode=member(i)), *s))))
    out.append(("validate-notin", lambda s: ("/r4/ValueSet/$validate-code", params(
        p("valueSet", resource=vs(sysu, [filt("x-review", "not-in", "approved")])),
        p("system", valueUri=sysu), p("code", valueCode=member(3)), *s))))
    batch_codes = [member(i) for i in range(0, 1000, 5)]  # 200 codes: 50 draft-or-retired
    out.append(("batch-validate", lambda s: ("/r4/ValueSet/$batch-validate-code", params(
        p("valueSet", resource=draft_vs), *s,
        *[p("validation", resource=params(p("coding", valueCoding={"system": sysu, "code": c})))
          for c in batch_codes]))))
    out.append(("lookup", lambda s: ("/r4/CodeSystem/$lookup", params(
        p("system", valueUri=sysu), p("code", valueCode=member(14)), p("property", valueCode="x-review"),
        p("displayLanguage", valueCode="nl"), *s))))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--editions", type=Path, default=EDITIONS)
    a = ap.parse_args()
    out = a.out.resolve()
    (out / "supplements").mkdir(parents=True, exist_ok=True)
    (out / "bodies").mkdir(exist_ok=True)
    installed, requests, files = [], [], {}
    for base, modes in MODES.items():
        codes = base_codes(base, a.editions)
        effs = effects(base, codes)
        for name, build in effs:  # control: the same request without any supplement
            requests.append({"base": base, "mode": "none", "size": 0, "effect": name, "build": build, "supp": []})
        for mode, size in modes + ([("req", 500000)] if base == "sct" else []):
            r = supplement(base, size, mode, codes)
            path = out / "supplements" / f"{r['id']}.json"
            path.write_text(json.dumps(r, separators=(",", ":")))
            files[r["id"]] = path
            use = p("useSupplement", valueCanonical=r["url"])
            if mode == "inst":
                installed.append(path)
                supp = [use]
            else:
                supp = [p("tx-resource", resource=r), use]
            for name, build in effs:
                if size == 500000 and mode == "req" and name not in REQ_500K:
                    continue
                requests.append({"base": base, "mode": mode, "size": size, "effect": name, "build": build, "supp": supp})
        if base == "loinc":  # the real installed Uzbek LOINC language pack (24,650 concepts)
            use = [p("useSupplement", valueCanonical="https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz")]
            uz_code = json.loads(UZ.read_text())["concept"][100]["code"]
            for name, body in [
                ("decorate", params(p("valueSet", resource=vs(LOINC)), p("count", valueInteger=100),
                                    p("includeDesignations", valueBoolean=True), p("displayLanguage", valueCode="uz"))),
                ("text-supp-grp", params(p("valueSet", resource=vs(LOINC)), p("count", valueInteger=50),
                                         p("filter", valueString="plazmada"), p("displayLanguage", valueCode="uz"))),
                ("text-both", params(p("valueSet", resource=vs(LOINC)), p("count", valueInteger=50),
                                     p("filter", valueString="glucose"), p("displayLanguage", valueCode="uz")))]:
                for mode, s in [("none", []), ("uz", use)]:
                    requests.append({"base": "loinc", "mode": mode, "size": 24650 if s else 0, "effect": "uz-" + name,
                                     "body": {**body, "parameter": body["parameter"] + s},
                                     "path": "/r4/ValueSet/$expand"})
            for mode, s in [("none", []), ("uz", use)]:
                requests.append({"base": "loinc", "mode": mode, "size": 24650 if s else 0, "effect": "uz-lookup",
                                 "path": "/r4/CodeSystem/$lookup", "body": params(
                                     p("system", valueUri=LOINC), p("code", valueCode=uz_code),
                                     p("displayLanguage", valueCode="uz"), *s)})
    index = []
    for n, r in enumerate(requests):
        if "build" in r:
            path, body = r.pop("build")(r.pop("supp"))
        else:
            path, body = r.pop("path"), r.pop("body")
        raw = json.dumps(body, separators=(",", ":")).encode()
        name = f"{n:04d}-{r['base']}-{r['mode']}-{r['size']}-{r['effect']}"
        (out / "bodies" / f"{name}.json").write_bytes(raw)
        index.append({"n": n, "name": name, **r, "path": path, "bytes": len(raw),
                      "sha256": hashlib.sha256(raw).hexdigest()})
    (out / "requests.json").write_text(json.dumps(index, indent=1))
    manifest = {
        "listen": "127.0.0.1:18787", "max_request_bytes": 256 * 1024 * 1024, "session_db": ":memory:", "fhirsmith_expansion_order": True,
        "supplement_index_dir": str(out / "supplement-index"),
        "language_registry": str(LANG),
        "default_code_system_versions": {SCT: SCT_VERSION},
        "editions": [str(a.editions / "sct-intl-20260701.db"), str(a.editions / "loinc-2.82.db")],
        "resources": [str(ATC), str(UZ)] + [str(x) for x in installed],
    }
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1))
    print(f"{len(index)} requests, {len(installed)} installed supplements -> {out}")


if __name__ == "__main__":
    main()
