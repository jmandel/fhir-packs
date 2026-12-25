import json, urllib.parse
q = urllib.parse.quote
def P(*ps): return {"resourceType": "Parameters", "parameter": list(ps)}
def s(n, v): return {"name": n, "valueString": v}
def u(n, v): return {"name": n, "valueUri": v}
def c(n, v): return {"name": n, "valueCode": v}
def b(n, v): return {"name": n, "valueBoolean": v}
def i(n, v): return {"name": n, "valueInteger": v}
def res(n, r): return {"name": n, "resource": r}
def txt(j):
    t = [x.get("details", {}).get("text") or x.get("diagnostics") for x in j.get("issue", [])] if j.get("resourceType") == "OperationOutcome" else []
    return " | ".join(str(x) for x in t)
def codes(j): return [x.get("code") for x in j.get("expansion", {}).get("contains", [])]
def exp(st, j): return f'total={j.get("expansion",{}).get("total")} codes={codes(j)[:12]}' if "expansion" in j else f'{j.get("resourceType")}: {txt(j)[:300]}'
def par(j, n): return [p for p in j.get("parameter", []) if p["name"] == n]
def pv(p): return next((v for k, v in p.items() if k.startswith("value")), None)
def pars(st, j): return "; ".join(f'{p["name"]}={json.dumps(pv(p))[:160]}' for p in j.get("parameter", []) if p["name"] != "issues") if j.get("resourceType") == "Parameters" else txt(j)[:300]
def issues(j):
    r = [p["resource"] for p in j.get("parameter", []) if p["name"] == "issues"]
    return " | ".join(txt(x) for x in r)

INACT = "http://hl7.org/fhir/concept-properties#inactive"; NSEL = "http://hl7.org/fhir/concept-properties#notSelectable"
DEMO = "http://example.org/cs/demo"
def demo(**kw):
    cs = {"resourceType": "CodeSystem", "url": DEMO, "version": "1.0", "status": "active", "content": "complete", "caseSensitive": True, "hierarchyMeaning": "is-a",
      "property": [{"code": "inactive", "uri": INACT, "type": "boolean"}, {"code": "notSelectable", "uri": NSEL, "type": "boolean"}, {"code": "note", "uri": "http://example.org/prop/note", "type": "string"}],
      "concept": [
        {"code": "A", "display": "Alpha", "designation": [{"language": "de", "value": "Alpha-DE"}], "property": [{"code": "notSelectable", "valueBoolean": True}],
         "concept": [{"code": "A1", "display": "Alpha one", "designation": [{"language": "de", "value": "Alpha eins"}], "property": [{"code": "note", "valueString": "n1"}]},
                     {"code": "A2", "display": "Alpha two", "designation": [{"language": "de", "value": "Alpha zwei"}], "property": [{"code": "inactive", "valueBoolean": True}, {"code": "note", "valueString": "n2"}]}]},
        {"code": "B", "display": "Beta", "designation": [{"use": {"system": "http://terminology.hl7.org/CodeSystem/designation-usage", "code": "display"}, "value": "Beta alt"}]}]}
    cs.update(kw); return cs
def vs(*inc, **kw): return {"resourceType": "ValueSet", "url": "http://example.org/vs/demo", "status": "active", "compose": {"include": list(inc)}, **kw}
G = "http://hl7.org/fhir/administrative-gender"; SCT = "http://snomed.info/sct"
STORED = {"resourceType": "ValueSet", "url": "http://example.org/vs/stored", "status": "active", "expansion": {"identifier": "urn:uuid:11111111-1111-4111-8111-111111111111", "timestamp": "2020-01-01T00:00:00Z", "total": 3,
  "contains": [{"system": G, "code": "male", "display": "Male"}, {"system": G, "code": "female", "display": "Female"}, {"system": G, "code": "other", "display": "Other", "inactive": True}]}}
def stored(st, j): e = j.get("expansion", {}); return f'identifier={e.get("identifier")} timestamp={e.get("timestamp")} codes={codes(j)} parameter={e.get("parameter")}' if e else txt(j)
def exts(st, j): return "expansion.extension urls=" + json.dumps([x["url"].rsplit("/", 1)[-1] for x in j.get("expansion", {}).get("extension", [])]) if "expansion" in j else txt(j)
FRAG = demo(content="fragment")
def E(rel, id, *ps, obs=exp, note="", headers=None): return {"id": id, "rel": rel, "path": "/ValueSet/$expand", "body": P(*ps), "obs": obs, "note": note, "headers": headers or {}}

CASES = [
 E("r4", "001-count", res("valueSet", STORED), i("count", 1), obs=stored),
 E("r4", "001-filter", res("valueSet", STORED), s("filter", "fem"), obs=stored),
 E("r4", "001-active", res("valueSet", STORED), b("activeOnly", True), obs=stored),
 E("r4", "002", res("valueSet", vs({"system": DEMO, "concept": [{"code": "A1"}]}, {"system": DEMO, "concept": [{"code": "B"}]})), res("tx-resource", FRAG), obs=exts),
 E("r4", "002-one", res("valueSet", vs({"system": DEMO, "concept": [{"code": "A1"}]})), res("tx-resource", FRAG), obs=exts, note="control: one clause"),
 E("r4", "003-example", res("valueSet", vs({"system": DEMO})), res("tx-resource", demo(content="example", version="2026-01"))),
 E("r4", "003-notpresent", res("valueSet", vs({"system": DEMO, "version": "2026-01"})), res("tx-resource", demo(content="not-present", version="2026-01", concept=[]))),
 {"id": "004-partof", "rel": "r4", "path": "/CodeSystem/$subsumes", "body": P(u("system", DEMO), c("codeA", "A"), c("codeB", "A1"), res("tx-resource", demo(hierarchyMeaning="part-of"))), "obs": pars},
 {"id": "004-groupedby", "rel": "r4", "path": "/CodeSystem/$subsumes", "body": P(u("system", DEMO), c("codeA", "A"), c("codeB", "A1"), res("tx-resource", demo(hierarchyMeaning="grouped-by"))), "obs": pars},
 {"id": "006-param", "rel": "r4", "path": "/CodeSystem/$lookup", "body": P(u("system", DEMO), c("code", "A1"), c("displayLanguage", "de"), c("property", "parent"), res("tx-resource", demo())),
  "obs": lambda st, j: f'display={[pv(p) for p in par(j,"display")]} property={[[ (x["name"], pv(x)) for x in p["part"]] for p in par(j,"property")]}'},
 {"id": "006-header", "rel": "r4", "path": "/CodeSystem/$lookup", "headers": {"Accept-Language": "de"}, "body": P(u("system", DEMO), c("code", "A1"), c("property", "parent"), res("tx-resource", demo())), "note": "control: Accept-Language header instead of displayLanguage",
  "obs": lambda st, j: f'display={[pv(p) for p in par(j,"display")]} property={[[ (x["name"], pv(x)) for x in p["part"]] for p in par(j,"property")]}'},
 E("r5", "007", res("valueSet", vs({"system": "https://fhir-terminology.ohdsi.org", "concept": [{"code": "1"}, {"code": "8507"}]})), c("property", "*"),
   obs=lambda st, j: json.dumps([x.get("property") for x in j.get("expansion", {}).get("contains", [])])[:700] if "expansion" in j else txt(j)),
 E("r4", "008-count0", res("valueSet", vs({"system": "urn:iso:std:iso:4217"})), i("count", 0), b("activeOnly", True)),
 E("r4", "008-count1000", res("valueSet", vs({"system": "urn:iso:std:iso:4217"})), i("count", 1000), b("activeOnly", True), obs=lambda st, j: f'total={j["expansion"].get("total")} rows={len(codes(j))}'),
 E("r4", "008-count0-all", res("valueSet", vs({"system": "urn:iso:std:iso:4217"})), i("count", 0), note="control: no activeOnly"),
 E("r4", "023-count0", res("valueSet", vs({"system": DEMO, "filter": [{"property": "note", "op": "exists", "value": "true"}]}, {"system": DEMO})), res("tx-resource", demo()), i("count", 0)),
 E("r4", "023-count100", res("valueSet", vs({"system": DEMO, "filter": [{"property": "note", "op": "exists", "value": "true"}]}, {"system": DEMO})), res("tx-resource", demo()), i("count", 100)),
 E("r4", "029-count0", res("valueSet", vs({"system": DEMO})), res("tx-resource", demo()), i("count", 0), b("excludeNotForUI", True)),
 E("r4", "029-count100", res("valueSet", vs({"system": DEMO})), res("tx-resource", demo()), i("count", 100), b("excludeNotForUI", True)),
 E("r4", "030", res("valueSet", vs({"system": DEMO})), res("tx-resource", demo()), b("activeOnly", True), s("filter", "alpha"),
   obs=lambda st, j: json.dumps([(x["code"], x.get("inactive")) for x in j.get("expansion", {}).get("contains", [])]) if "expansion" in j else txt(j)),
 E("r4", "030-nofilter", res("valueSet", vs({"system": DEMO})), res("tx-resource", demo()), b("activeOnly", True), note="control: no text filter",
   obs=lambda st, j: json.dumps([(x["code"], x.get("inactive")) for x in j.get("expansion", {}).get("contains", [])]) if "expansion" in j else txt(j)),
 E("r4", "024", res("valueSet", vs({"system": DEMO, "filter": [{"property": "concept", "op": "generalizes", "value": "A1"}]})), res("tx-resource", demo())),
 E("r4", "037", res("valueSet", vs({"system": DEMO, "filter": [{"property": "child", "op": "exists", "value": "false"}]})), res("tx-resource", demo(property=[{"code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code"}]))),
 E("r4", "037-undeclared", res("valueSet", vs({"system": DEMO, "filter": [{"property": "child", "op": "exists", "value": "false"}]})), res("tx-resource", demo(property=[])), note="control: 'child' property not declared"),
 E("r4", "016-url", {"name": "url", "valueInteger": 123}),
 {"id": "016-code", "rel": "r4", "path": "/CodeSystem/$validate-code", "body": P(u("url", G), {"name": "code", "valueInteger": 42}), "obs": lambda st, j: json.dumps(par(j, "code")) + " " + txt(j)},
 E("r5", "018", res("valueSet", {"resourceType": "ValueSet", "url": "http://example.org/vs/a", "status": "active", "compose": {"include": [{"valueSet": ["http://example.org/vs/b"]}]}}),
   res("tx-resource", {"resourceType": "ValueSet", "url": "http://example.org/vs/b", "status": "active", "compose": {"include": [{"valueSet": ["http://example.org/vs/a"]}]}})),
 {"id": "019", "rel": "r4", "path": "/CodeSystem/$validate-code?url=urn:ietf:bcp:13&code=" + q("text/plain; =v"), "obs": pars},
 {"id": "035", "rel": "r4", "path": "/CodeSystem/$validate-code?url=urn:ietf:bcp:13&code=" + q('text/plain; charset="utf-8"; foo="a;b"'), "obs": pars},
 E("r4", "020-lang", res("valueSet", vs({"system": "urn:ietf:bcp:47", "filter": [{"property": "language", "op": "=", "value": "notalang"}]}))),
 E("r4", "020-mime", res("valueSet", vs({"system": "urn:ietf:bcp:13", "filter": [{"property": "registered", "op": "=", "value": "maybe"}]}))),
 E("r4", "020-sct", res("valueSet", vs({"system": SCT, "filter": [{"property": "inactive", "op": "=", "value": "maybe"}]}))),
 E("r4", "021", res("valueSet", vs({"system": SCT, "filter": [{"property": "expressions", "op": "=", "value": "false"}]})), i("count", 3)),
 {"id": "026", "rel": "r4", "path": "/ValueSet/$compare?thisUrl=" + q("http://hl7.org/fhir/ValueSet/administrative-gender") + "&otherUrl=" + q("http://hl7.org/fhir/ValueSet/administrative-gender"), "obs": lambda st, j: json.dumps(j)[:400]},
 {"id": "027", "rel": "r4", "path": "/CodeSystem/no-such-id/$subsumes?codeA=male&codeB=female", "obs": lambda st, j: json.dumps(j.get("issue"))[:500]},
 {"id": "031", "rel": "r4", "path": "/CodeSystem/$lookup", "body": P(u("system", SCT), c("code", "64572001:{363698007=39057004}"), c("property", "normalForm")),
  "obs": lambda st, j: "property codes=" + json.dumps([pv(p["part"][0]) for p in par(j, "property")]) + " " + txt(j)},
 {"id": "032", "rel": "r4", "path": "/CodeSystem/$validate-code", "body": P(u("url", DEMO), c("code", "NOPE"), res("tx-resource", {k: v for k, v in demo(content="fragment").items() if k != "version"})), "obs": lambda st, j: pars(st, j) + " ISSUES " + issues(j)},
 {"id": "033", "rel": "r4", "path": "/CodeSystem/$validate-code", "body": P(u("url", "http://unitsofmeasure.org"), c("code", "1"), s("display", "milligram")), "obs": lambda st, j: str([pv(p) for p in par(j, "message")])},
 {"id": "012", "rel": "r4", "path": "/CodeSystem/$validate-code", "body": P(u("url", DEMO), c("code", "B"), s("display", "Beta alt"), res("tx-resource", demo())), "obs": lambda st, j: pars(st, j)},
 {"id": "013-status", "rel": "r4", "path": "/CodeSystem/$validate-code?url=" + q(SCT) + "&code=" + q("<<<73211009"), "obs": pars},
 {"id": "013-term", "rel": "r4", "path": "/CodeSystem/$validate-code?url=" + q(SCT) + "&code=" + q("73211009|Diabetes mellitus|"), "obs": pars},
 {"id": "013-control", "rel": "r4", "path": "/CodeSystem/$validate-code?url=" + q(SCT) + "&code=" + q("64572001:{363698007=39057004}"), "obs": pars, "note": "control: a refined expression"},
 E("r4", "038-emptyver", u("url", "http://hl7.org/fhir/ValueSet/administrative-gender"), {"name": "force-system-version", "valueCanonical": "http://loinc.org|"}),
 E("r4", "038-emptyurl", u("url", "http://hl7.org/fhir/ValueSet/administrative-gender"), {"name": "check-system-version", "valueCanonical": "|2.83"}),
 E("r4", "038-nopipe", u("url", "http://hl7.org/fhir/ValueSet/administrative-gender"), {"name": "force-system-version", "valueCanonical": "http://loinc.org"}, obs=lambda st, j: json.dumps(j.get("issue"))[:400]),
]
def ecl(id, e, note=""): return E("r4", id, res("valueSet", vs({"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": e}]})), i("count", 5), note=note)
CASES += [
 ecl("010-reverse", "* : R 116680003 = 22298006"),
 ecl("010-parents", ">! 22298006", "control: parents of 22298006 by the parent operator"),
 ecl("010-forward", "* : 116680003 = 414795007", "control: forward Is-a refinement"),
 ecl("010-children", "<! 414795007", "control: children of 414795007"),
 ecl("039-dot-unspaced", "<<125605004.363698007"),
 ecl("039-dot-spaced", "<<125605004 . 363698007", "control: same with spaces"),
 ecl("039-minus-chain", "<<125605004 MINUS <<71620000 MINUS <<263225007"),
]
VG = "(" + G + ")"
for id, v in [("041a", "(urn:iso:std:iso:4217)USD"), ("041b", VG + "(concept<<male)"), ("041c", "(" + G + "|4.0.1)(*)"), ("041d", "(" + G + "|4.0.1)*,^http://terminology.hl7.org/ValueSet/Languages"), ("041e", VG + "(male;female);(" + VG + "(*) - " + VG + "male)")]:
    CASES.append({"id": id, "rel": "r4", "path": "/VCL?vcl=" + q(v, safe=""), "note": "vcl=" + v, "obs": lambda st, j: json.dumps(j.get("compose") or j.get("issue") or j)[:600]})
