import json, importlib.util, os
spec = importlib.util.spec_from_file_location("c1", os.path.join(os.path.dirname(__file__), "cases1.py")); c1 = importlib.util.module_from_spec(spec); spec.loader.exec_module(c1)
from urllib.parse import quote as q
P, s, u, c, b, i, res, txt, par, pv, pars, issues, demo, vs, E, DEMO, G, SCT, exp = c1.P, c1.s, c1.u, c1.c, c1.b, c1.i, c1.res, c1.txt, c1.par, c1.pv, c1.pars, c1.issues, c1.demo, c1.vs, c1.E, c1.DEMO, c1.G, c1.SCT, c1.exp
props = lambda st, j: "display=" + json.dumps([pv(p) for p in par(j, "display")]) + " property=" + json.dumps([[(x["name"], pv(x)) for x in p["part"]] for p in par(j, "property")]) + " " + txt(j)
rows = lambda st, j: json.dumps({"expansion.property": j["expansion"].get("property"), "contains": [{k: x.get(k) for k in ("code", "version", "display", "property") if x.get(k) is not None} for x in j["expansion"].get("contains", [])][:6]})[:900] if "expansion" in j else txt(j)
def supp(target, code, ver=None, lang=None, desig=None, display=None):
    con = {"code": code, "property": [{"code": "localNote", "valueString": "note from supplement"}]}
    if desig: con["designation"] = desig
    if display: con["display"] = display
    r = {"resourceType": "CodeSystem", "url": "http://example.org/cs/supp", "version": "1.0", "status": "active", "content": "supplement", "supplements": target,
         "property": [{"code": "localNote", "uri": "http://example.org/prop/localNote", "type": "string"}], "concept": [con]}
    if lang: r["language"] = lang
    return r
SUPP = "http://example.org/cs/supp"
def L(id, system, code, sp, *extra, note="", headers=None, rel="r4"):
    return {"id": id, "rel": rel, "path": "/CodeSystem/$lookup", "headers": headers or {}, "note": note, "obs": props,
            "body": P(u("system", system), c("code", code), {"name": "useSupplement", "valueCanonical": SUPP}, res("tx-resource", sp), *extra)}
LO = "http://loinc.org"; ES = [{"language": "es", "value": "Alfa uno (suplemento)"}]
SCTI = "http://snomed.info/sct/900000000000207008/version/20260701"; SCTU = "http://snomed.info/sct/731000124108/version/20250901"
CM5 = {"resourceType": "ConceptMap", "url": "http://example.org/cm/prod", "version": "1.0", "status": "active", "group": [{"source": "http://example.org/src", "target": "http://example.org/tgt",
  "element": [{"code": "A1", "target": [{"code": "B1", "relationship": "equivalent", "product": [{"attribute": "http://example.org/attr/out", "valueCode": "child-dose"}]}]}]}]}
CM4 = {"resourceType": "ConceptMap", "url": "http://example.org/cm/mod", "version": "1.0", "status": "active", "modifierExtension": [{"url": "http://example.org/ext/unknown-modifier", "valueBoolean": True}],
  "group": [{"source": "http://example.org/src", "target": "http://example.org/tgt", "element": [{"code": "A1", "target": [{"code": "B1", "equivalence": "equivalent"}]}]}]}
VSMOD = dict(vs({"system": G}), modifierExtension=[{"url": "http://example.org/ext/unknown-modifier", "valueBoolean": True}])
CASES = [
 {"id": "012-wrong", "rel": "r4", "path": "/CodeSystem/$validate-code", "body": P(u("url", DEMO), c("code", "B"), s("display", "Wrong"), res("tx-resource", demo())), "obs": lambda st, j: str([pv(p) for p in par(j, "message")])},
 {"id": "012-nouse", "rel": "r4", "path": "/CodeSystem/$validate-code", "note": "control: same designation with no 'use'",
  "body": P(u("url", DEMO), c("code", "A1"), s("display", "Wrong"), res("tx-resource", demo())), "obs": lambda st, j: str([pv(p) for p in par(j, "message")])},
 {"id": "013-notnormal", "rel": "r4", "path": "/CodeSystem/$validate-code?url=" + q(SCT) + "&code=" + q("64572001|Disease|:{363698007|Finding site|=39057004}"), "obs": pars, "note": "control: refined expression with terms"},
 E("r5", "007", res("valueSet", vs({"system": "https://fhir-terminology.ohdsi.org", "concept": [{"code": "3000483"}]})), c("property", "*"), obs=rows),
 E("r4", "003-example", res("valueSet", vs({"system": DEMO, "version": "2026-01"})), res("tx-resource", demo(content="example", version="2026-01"))),
 E("r4", "003-absent", res("valueSet", vs({"system": DEMO, "version": "2026-01"})), note="control: no such CodeSystem supplied"),
 E("r4", "009", res("valueSet", vs({"system": SCT, "version": SCTI, "concept": [{"code": "22298006"}]}, {"system": SCT, "version": SCTU, "concept": [{"code": "73211009"}]}, {"valueSet": ["http://hl7.org/fhir/ValueSet/administrative-gender"]})), obs=rows),
 E("r4", "009-direct", res("valueSet", vs({"system": SCT, "version": SCTI, "concept": [{"code": "22298006"}]}, {"system": SCT, "version": SCTU, "concept": [{"code": "73211009"}]}, {"system": G})), obs=rows, note="control: direct include instead of import"),
 L("022-loinc", LO, "8867-4", supp(LO, "8867-4"), c("property", "localNote")),
 L("022-sct", SCT, "22298006", supp(SCT, "22298006"), c("property", "localNote")),
 L("022-ucum", "http://unitsofmeasure.org", "mg", supp("http://unitsofmeasure.org", "mg"), c("property", "localNote")),
 L("022-inline", DEMO, "A1", supp(DEMO, "A1"), c("property", "localNote"), res("tx-resource", demo()), note="control: same supplement on an ordinary CodeSystem resource"),
 E("r4", "022-exp-loinc", res("valueSet", vs({"system": LO, "concept": [{"code": "8867-4"}]})), {"name": "useSupplement", "valueCanonical": SUPP}, res("tx-resource", supp(LO, "8867-4")), c("property", "localNote"), obs=rows),
 E("r4", "022-exp-inline", res("valueSet", vs({"system": DEMO, "concept": [{"code": "A1"}]})), {"name": "useSupplement", "valueCanonical": SUPP}, res("tx-resource", supp(DEMO, "A1")), res("tx-resource", demo()), c("property", "localNote"), obs=rows, note="control"),
 E("r4", "022-exp-uri", res("valueSet", vs({"system": "urn:ietf:rfc:3986", "concept": [{"code": "http://example.org/x"}]})), {"name": "useSupplement", "valueCanonical": SUPP}, res("tx-resource", supp("urn:ietf:rfc:3986", "http://example.org/x")), c("property", "localNote"), obs=rows),
 L("034-nolang", DEMO, "A1", supp(DEMO, "A1", desig=ES), res("tx-resource", demo()), c("displayLanguage", "es"), headers={"Accept-Language": "es"}, note="supplement has no top-level language; designation is tagged es"),
 L("034-lang", DEMO, "A1", supp(DEMO, "A1", lang="es", desig=ES), res("tx-resource", demo()), c("displayLanguage", "es"), headers={"Accept-Language": "es"}, note="supplement has language es; designation is tagged es"),
 L("034-display", DEMO, "A1", supp(DEMO, "A1", lang="es", display="Alfa uno (display)"), res("tx-resource", demo()), c("displayLanguage", "es"), headers={"Accept-Language": "es"}, note="control: supplement has language es and concept.display"),
 {"id": "028", "rel": "r5", "path": "/ConceptMap/$translate", "body": P(u("url", "http://example.org/cm/prod"), u("system", "http://example.org/src"), c("sourceCode", "A1"), res("tx-resource", CM5)),
  "obs": lambda st, j: json.dumps([x for p in par(j, "match") for x in p["part"] if x["name"] == "product"]) + " " + txt(j) + (" result=" + str([pv(p) for p in par(j,"result")]))},
 {"id": "036", "rel": "r4", "path": "/ConceptMap/$translate", "body": P(u("url", "http://example.org/cm/mod"), u("system", "http://example.org/src"), c("code", "A1"), res("tx-resource", CM4)), "obs": pars},
 E("r4", "036-expand", res("valueSet", VSMOD), note="control: $expand on a ValueSet with the same unknown modifierExtension"),
 {"id": "017", "rel": "r4", "path": "/ConceptMap?url=" + q("http://hl7.org/fhir/ConceptMap/102", safe=""),
  "obs": lambda st, j: "entries=%s products=%s targets=%s" % (len(j.get("entry", [])), sum(1 for e in j.get("entry", []) for g in e["resource"].get("group", []) for el in g.get("element", []) for t in el.get("target", []) if t.get("product")), sum(1 for e in j.get("entry", []) for g in e["resource"].get("group", []) for el in g.get("element", []) for t in el.get("target", [])))},
]
