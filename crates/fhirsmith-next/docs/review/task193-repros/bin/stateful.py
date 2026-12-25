#!/usr/bin/env python3
import sys, json, urllib.request, urllib.error, importlib.util, os
from pathlib import Path
from urllib.parse import quote as q
spec = importlib.util.spec_from_file_location("c2", os.path.join(os.path.dirname(__file__), "cases2.py")); c2 = importlib.util.module_from_spec(spec); spec.loader.exec_module(c2)
P, s, u, c, res, demo, DEMO, par, pv, txt, pars, supp, SUPP, G = c2.P, c2.s, c2.u, c2.c, c2.res, c2.demo, c2.DEMO, c2.par, c2.pv, c2.txt, c2.pars, c2.supp, c2.SUPP, c2.G
out = Path(sys.argv[1]); ROOT = "http://127.0.0.1:18193"
def send(id, path, body=None, headers=None, obs=None, note="", base=ROOT + "/r4"):
    hdr = {"Accept": "application/fhir+json", **(headers or {})}; data = None
    if body is not None: data = json.dumps(body).encode(); hdr["Content-Type"] = "application/fhir+json"
    req = urllib.request.Request(base + path, data=data, headers=hdr)
    try:
        with urllib.request.urlopen(req, timeout=60) as r: st, raw = r.status, r.read()
    except urllib.error.HTTPError as e: st, raw = e.code, e.read()
    try: j = json.loads(raw)
    except Exception: j = {"_raw": raw.decode("utf8", "replace")[:1500]}
    o = obs(st, j) if obs else json.dumps(j)[:500]
    (out / (id + ".json")).write_text(json.dumps({"id": id, "rel": "r4" if base.endswith("/r4") else "root", "method": req.get_method(), "path": path if base.endswith("/r4") else "(server root)" + path, "headers": headers or {}, "body": body, "status": st, "response": j, "note": note, "observed": o}, indent=1))
    print(f"{id:16} {st} {o}"[:900]); return st, j
# 034: closure display from supplement
sp = c2.supp(DEMO, "A1", desig=[{"language": "es", "value": "Alfa uno (suplemento)"}]); sp["concept"].append({"code": "A", "designation": [{"language": "es", "value": "Alfa (suplemento)"}]})
for tag, spx in (("nolang", sp), ("lang", dict(sp, language="es"))):
    name = "repro-034-" + tag
    send(f"034-closure-{tag}-1", "/$closure", P(s("name", name), res("tx-resource", demo()), res("tx-resource", spx), {"name": "useSupplement", "valueCanonical": SUPP}), note="step 1: initialise closure table with CodeSystem + supplement")
    send(f"034-closure-{tag}-2", "/$closure", P(s("name", name), {"name": "concept", "valueCoding": {"system": DEMO, "code": "A"}}, {"name": "concept", "valueCoding": {"system": DEMO, "code": "A1"}}), headers={"Accept-Language": "es"},
         obs=lambda st, j: json.dumps([(e.get("code"), e.get("display"), [(t.get("code"), t.get("display")) for t in e.get("target", [])]) for g in j.get("group", []) for e in g.get("element", [])]) + " " + txt(j), note="step 2: add concepts with Accept-Language: es")
    send(f"034-closure-{tag}-3", "/$closure", P(s("name", name), {"name": "dispose", "valueBoolean": True}), note="cleanup")
# 015
def start(id):
    st, j = send(id, "/$cache-control", P(c("mode", "start")), note="start a cache"); return pv(par(j, "cache-id")[0])
def batch(id, cid, header, note):
    ps = [u("url", DEMO), res("tx-resource", demo()), {"name": "validation", "resource": P(c("code", "A1"))}]
    if not header: ps.insert(0, {"name": "cache-id", "valueId": cid})
    return send(id, "/CodeSystem/$batch-validate-code", P(*ps), headers={"X-Cache-Id": cid} if header else None, note=note,
                obs=lambda st, j: json.dumps([[ (x["name"], pv(x)) for x in p["resource"]["parameter"] if x["name"] in ("result", "code")] for p in par(j, "validation")]) + " " + txt(j))
def check(id, cid, note): return send(id, "/CodeSystem/$validate-code", P({"name": "cache-id", "valueId": cid}, u("url", DEMO), c("code", "A1")), obs=pars, note=note)
x = start("015-a1"); batch("015-a2", x, False, "batch with cache-id as a body parameter, supplying the CodeSystem as tx-resource"); check("015-a3", x, "later request on the same cache-id, no tx-resource: is the CodeSystem in the cache?")
y = start("015-b1"); batch("015-b2", y, True, "control: same batch with the id in the X-Cache-Id header"); check("015-b3", y, "control: later request on that cache-id")
batch("015-c1", "never-issued-id", False, "batch with a cache-id (body parameter) the server never issued"); check("015-c2", "never-issued-id", "control: $validate-code with the same never-issued id")
# 041 VCL (module is mounted at server root /VCL)
VG = "(" + G + ")"
for id, v in [("041a", "(urn:iso:std:iso:4217)USD"), ("041b", VG + "(concept<<male)"), ("041b-control", VG + "concept<<male"), ("041c", "(" + G + "|4.0.1)(*)"), ("041d", "(" + G + "|4.0.1)*,^http://terminology.hl7.org/ValueSet/Languages"), ("041e", VG + "(male;female);(" + VG + "(*) - " + VG + "male)")]:
    send(id, "/VCL?vcl=" + q(v, safe=""), note="vcl=" + v, base=ROOT, obs=lambda st, j: json.dumps(j.get("compose") or j.get("issue") or j)[:700])
