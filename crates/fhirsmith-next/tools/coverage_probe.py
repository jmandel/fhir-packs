#!/usr/bin/env python3
"""Standing comparison with the JS server on the operations the Publisher replay does not exercise.

For every edition of a Rust manifest it samples codes from the edition file and sends the same
requests to a running Rust server and to the JS FHIRsmith server: `$lookup` (plain, `property=*`,
`displayLanguage=de`, `property=designation`), CodeSystem `$validate-code` with a wrong display
(also with `displayLanguage` en-US, en-AU and fr-CA), `$subsumes` (child-parent, parent-child,
unrelated), the implicit SNOMED CT `?fhir_vs` forms (`isa/` expand, validation of a member and of
an unknown code, a text filter), a few `$translate`, and parse errors and odd forms (media types with a
parameter that is not name=value, BCP 47 tags and SNOMED CT expressions FHIRsmith's parsers reject, NDC
filters the provider does not understand, POSTed with the value set). Answers are compared after dropping ids,
metadata, timestamps and `diagnostics`, with lists sorted. Sampling is seeded, so the
same editions give the same requests.

    tools/coverage_probe.py --manifest M --rust http://127.0.0.1:PORT/r4 --js http://127.0.0.1:PORT/r4 --out OUT.json
    tools/coverage_probe.py --manifest M --rust ... --start-js CHECKOUT --out OUT.json

`--manifest` is the Rust manifest the server runs with (edition paths absolute). `--start-js` starts
the JS server from a FHIRsmith checkout with node_modules, configured from the same manifest by
tools/js_oracle.py (state under OUT.json's directory), and stops it at the end. Edition files are
opened read-only. The output names sampled codes (CPT included): keep it out of the repository.
"""
import argparse
import collections
import json
import random
import re
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

SCT = "http://snomed.info/sct"
CPT = "http://www.ama-assn.org/go/cpt"
DROP = {"id", "meta", "timestamp", "identifier", "date", "lastUpdated"}


def cases(manifest):
    random.seed(92)
    out = []
    for e in json.load(open(manifest))["editions"]:
        p = Path(e["path"])
        db = sqlite3.connect(f"file:{p}?mode=ro", uri=True)
        parents = []
        if p.name.startswith("CodeSystem-cpt"):
            try:
                codes = [r[0] for r in db.execute("select code from Concepts limit 2000")]
            except sqlite3.Error:
                codes = []
            sysurl, ver = CPT, None
            codes = random.sample(codes, min(3, len(codes)))
        else:
            sysurl, ver = db.execute("select uri, version from code_system where served=1").fetchone()
            served = "cs_id=(select cs_id from code_system where served=1)"
            ids = db.execute(f"select id, code from concept where active=1 and {served}").fetchall()
            codes = [c for _, c in random.sample(ids, min(4, len(ids)))]
            inactive = [r[0] for r in db.execute(f"select code from concept where active=0 and {served} limit 200")]
            if inactive:
                codes.append(random.choice(inactive))
            prop = db.execute(f"select id from property where subsumption=1 and {served}").fetchone()
            if prop:
                idmap = dict(ids)
                for s, t in db.execute("select subject_id, target_id from link where property_id=? and active=1 limit 3000", prop):
                    if s in idmap and t in idmap:
                        parents.append((idmap[s], idmap[t]))
                parents = random.sample(parents, min(2, len(parents)))
            codes = codes[:5]
        db.close()
        if not codes:
            continue
        ed = p.name
        v = {"version": ver} if ver and sysurl == SCT else {}
        q = lambda path, **params: (ed, path[0], "/" + path[1] + "?" + urllib.parse.urlencode(params))
        for c in codes:
            out.append(q(("lookup", "CodeSystem/$lookup"), system=sysurl, code=c, **v))
            out.append(q(("lookup-allprops", "CodeSystem/$lookup"), system=sysurl, code=c, property="*", **v))
            out.append(q(("cs-vc-baddisplay", "CodeSystem/$validate-code"), url=sysurl, code=c, display="Wrong display xyz", **v))
        out.append(q(("lookup-displayLanguage-de", "CodeSystem/$lookup"), system=sysurl, code=codes[0], displayLanguage="de", **v))
        for language in ("en-US", "en-AU", "fr-CA"):
            out.append(q((f"cs-vc-baddisplay-{language}", "CodeSystem/$validate-code"), url=sysurl, code=codes[0],
                         display="Wrong display xyz", displayLanguage=language, **v))
        out.append(q(("lookup-designations", "CodeSystem/$lookup"), system=sysurl, code=codes[0], property="designation", **v))
        out.append(q(("lookup-unknown-code", "CodeSystem/$lookup"), system=sysurl, code="t105-no-such-code", **v))
        out.append(q(("lookup-parent", "CodeSystem/$lookup"), system=sysurl, code=codes[0], property="parent", **v))
        for a, b in parents:
            out.append(q(("subsumes-child-parent", "CodeSystem/$subsumes"), system=sysurl, codeA=a, codeB=b, **v))
            out.append(q(("subsumes-parent-child", "CodeSystem/$subsumes"), system=sysurl, codeA=b, codeB=a, **v))
        if len(codes) > 1:
            out.append(q(("subsumes-unrelated", "CodeSystem/$subsumes"), system=sysurl, codeA=codes[0], codeB=codes[1], **v))
        pinned = {"system-version": sysurl + "|" + ver} if ver else {}
        out.append(q(("implicit-vs-expand-filter", "ValueSet/$expand"), url=sysurl + "?fhir_vs", filter="acid", count=5, **pinned))
        if parents:
            isa = sysurl + "?fhir_vs=isa/" + parents[0][1]
            out.append(q(("implicit-isa-expand", "ValueSet/$expand"), url=isa, count=10, **pinned))
            out.append(q(("implicit-isa-vc", "ValueSet/$validate-code"), url=isa, system=sysurl, code=parents[0][0],
                         **({"systemVersion": ver} if ver else {})))
            out.append(q(("implicit-isa-vc-unknown", "ValueSet/$validate-code"), url=isa, system=sysurl, code="t102-no-such-code"))
    t = lambda kind, **params: ("translate", kind, "/ConceptMap/$translate?" + urllib.parse.urlencode(params))
    for c in ["22298006", "73211009", "195967001"]:
        out.append(t("sct-implicit-icd10", url=SCT + "?fhir_cm=447562003", system=SCT, code=c))
        out.append(t("sct-noconceptmap", system=SCT, code=c, targetsystem="http://hl7.org/fhir/sid/icd-10"))
    out.append(t("loinc-answer", system="http://loinc.org", code="LA6576-8", targetsystem=SCT))
    out.append(t("reverse", url=SCT + "?fhir_cm=447562003", targetsystem=SCT, system="http://hl7.org/fhir/sid/icd-10",
                 code="I21.9", reverse="true"))
    # parse errors and odd forms: media types with a parameter that is not name=value, BCP 47 tags FHIRsmith's parser
    # rejects, SNOMED CT expressions its grammar rejects; a media type not in normal form in a value set with a filter
    vc = lambda group, kind, system, code: (group, kind, "/CodeSystem/$validate-code?" + urllib.parse.urlencode({"url": system, "code": code}))
    for code in ("text/plain;x", "text/plain; x; charset=UTF-8", "text/plain;", "Text/Plain;Y=1;x"):
        out.append(vc("mime", "cs-vc-parameter-without-value", "urn:ietf:bcp:13", code))
    out.append(("mime", "subsumes-parameter-without-value", "/CodeSystem/$subsumes?" + urllib.parse.urlencode(
        {"system": "urn:ietf:bcp:13", "codeA": "text/plain", "codeB": "text/plain;x"})))
    for code in ("en--US", "en-zzzzzzzzz", "abcdefghi", "xx-!!", "en-US-US", "de-1901-1901", "en-yue", "en-Zzzz", "en-QQ"):
        out.append(vc("bcp47", "cs-vc-invalid-tag", "urn:ietf:bcp:47", code))
    eds = [Path(e["path"]).name for e in json.load(open(manifest))["editions"]]
    if any(n.startswith("sct-") for n in eds):
        for code in ("367430006:{405813007=85562004:272741003=24028007}", "abc", "73211009:", "73211009:{363698007=39057004",
                     "73211009:363698007=#1.", "73211009 |term", "73211009-1", "73211009:363698007=\"\""):
            out.append(vc("sct", "cs-vc-invalid-expression", SCT, code))
    def vs(include, system, code, exclude=None):
        compose = {"include": [include], **({"exclude": [exclude]} if exclude else {})}
        return {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "url": "urn:coverage:vs", "compose": compose}},
            {"name": "system", "valueUri": system}, {"name": "code", "valueCode": code}]}
    mime = "urn:ietf:bcp:13"
    for code in ("text/plain;charset=UTF-8", "Text/Plain", "text/plain;x"):
        out.append(("mime", "vs-vc-base-filter-normal-form", "/ValueSet/$validate-code",
                    vs({"system": mime, "filter": [{"property": "base", "op": "=", "value": "text"}]}, mime, code)))
    # $lookup and $subsumes request forms and registries; an exclude naming an edition that is not available
    lk = lambda group, kind, **params: (group, kind, "/CodeSystem/$lookup?" + urllib.parse.urlencode(params))
    for code in ("text/plain", "text/zz", "not a mime"):
        out.append(lk("mime", "lookup", system=mime, code=code))
    for code in ("en-US", "en-a", "fr-x-", "*", "x-foo", "zh-Hant-TW", "xx-!!"):
        out.append(vc("bcp47", "cs-vc-tag", "urn:ietf:bcp:47", code))
        out.append(lk("bcp47", "lookup", system="urn:ietf:bcp:47", code=code))
    for code in ("mg", "zz"):
        out.append(lk("ucum", "lookup", system="http://unitsofmeasure.org", code=code))
    out.append(lk("forms", "lookup-no-code", system="http://unitsofmeasure.org"))
    post = lambda group, kind, op, *params: (group, kind, "/CodeSystem/$" + op, {"resourceType": "Parameters", "parameter": list(params)})
    out.append(post("forms", "lookup-coding-unknown-version", "lookup",
                    {"name": "coding", "valueCoding": {"system": "http://unitsofmeasure.org", "code": "mg", "version": "0.1"}}))
    out.append(post("forms", "subsumes-systems-differ", "subsumes", {"name": "codingA", "valueCoding": {"system": "http://unitsofmeasure.org", "code": "mg"}},
                    {"name": "codingB", "valueCoding": {"system": "urn:ietf:bcp:47", "code": "en"}}))
    out.append(post("forms", "subsumes-no-codeB", "subsumes", {"name": "system", "valueUri": "http://unitsofmeasure.org"}, {"name": "codeA", "valueCode": "mg"}))
    out.append(post("forms", "subsumes-no-system", "subsumes", {"name": "codeA", "valueCode": "mg"}, {"name": "codeB", "valueCode": "g"}))
    if any(n.startswith("sct-") for n in eds):
        for code in ("===73211009", "<<<73211009", "73211009 |Diabetes mellitus|"):
            out.append(vc("sct", "cs-vc-expression-one-concept", SCT, code))
            out.append(lk("sct", "lookup-expression-one-concept", system=SCT, code=code))
        out.append(lk("sct", "lookup-unknown-code", system=SCT, code="1234567"))
        out.append(post("sct", "subsumes-invalid-expression", "subsumes", {"name": "system", "valueUri": SCT},
                        {"name": "codeA", "valueCode": "73211009"}, {"name": "codeB", "valueCode": "73211009:"}))
        unavailable = {"system": SCT, "version": "http://snomed.info/sct/11000181102", "concept": [{"code": "314208002"}]}
        isa = {"system": SCT, "filter": [{"property": "concept", "op": "is-a", "value": "46635009"}]}
        for code in ("46635009", "73211009"):
            out.append(("sct", "vs-vc-exclude-unavailable-edition", "/ValueSet/$validate-code", vs(isa, SCT, code, exclude=unavailable)))
        out.append(("sct", "vs-expand-exclude-unavailable-edition", "/ValueSet/$expand", {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "url": "urn:coverage:vs",
                                              "compose": {"include": [isa], "exclude": [unavailable]}}}, {"name": "count", "valueInteger": 3}]}))
        cc = vs(dict(isa, version="http://snomed.info/sct/900000000000207008"), SCT, "x")
        cc["parameter"][1:] = [{"name": "codeableConcept", "valueCodeableConcept": {"coding": [
            {"system": SCT, "version": "http://snomed.info/sct/900000000000207008", "code": "46635009"},
            {"system": SCT, "version": "http://snomed.info/sct/11000181102", "code": "314208002"}]}}]
        out.append(("sct", "vs-vc-cc-unavailable-edition-mismatch", "/ValueSet/$validate-code", cc))
    if any(n.startswith("ndc-") for n in eds):
        ndc = "http://hl7.org/fhir/sid/ndc"
        for code in ("0002-1433-80", "abc"):
            package = {"property": "code-type", "op": "=", "value": "package"}
            out.append(("ndc", "vs-vc-filter-not-understood", "/ValueSet/$validate-code", vs({"system": ndc, "filter": [package]}, ndc, code)))
            out.append(("ndc", "vs-vc-exclude-filter-not-understood", "/ValueSet/$validate-code",
                        vs({"system": ndc}, ndc, code, exclude={"system": ndc, "filter": [package]})))
    omop, unii = "https://fhir-terminology.ohdsi.org", "http://fdasis.nlm.nih.gov"
    expand = lambda include, *extra: {"resourceType": "Parameters", "parameter": [
        {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "url": "urn:coverage:vs",
                                          "compose": {"include": [include]}}}, *extra]}
    if any(n.startswith("omop-") for n in eds):
        domain = lambda value: {"system": omop, "filter": [{"property": "domain", "op": "=", "value": value}]}
        out.append(("omop", "expand-domain-properties", "/ValueSet/$expand", expand(
            domain("Drug"), {"name": "property", "valueString": "domain-id"}, {"name": "property", "valueString": "concept-class-id"})))
        out.append(("omop", "expand-domain-unknown", "/ValueSet/$expand", expand(domain("NoSuchDomain"))))
        out.append(("omop", "expand-filter-not-understood", "/ValueSet/$expand",
                    expand({"system": omop, "filter": [{"property": "concept-class-id", "op": "=", "value": "Ingredient"}]})))
        out.append(("omop", "expand-domain-is-a", "/ValueSet/$expand",
                    expand({"system": omop, "filter": [{"property": "domain", "op": "is-a", "value": "Drug"}]})))
        out.append(("omop", "expand-whole", "/ValueSet/$expand", expand({"system": omop})))
        out.append(("omop", "expand-concepts", "/ValueSet/$expand", expand({"system": omop, "concept": [{"code": "45772705"}, {"code": "4042860"}]})))
        out.append(("omop", "expand-concepts-text", "/ValueSet/$expand", expand({"system": omop, "concept": [{"code": "45772705"}]},
                                                                              {"name": "filter", "valueString": "alcohol"})))
        out.append(("omop", "expand-domain-text", "/ValueSet/$expand", expand(domain("Drug"), {"name": "filter", "valueString": "heparin"})))
        for code in ("36274733", "45772705", "3033733", "999"):
            out.append(("omop", "vs-vc-domain", "/ValueSet/$validate-code", vs(domain("Drug"), omop, code)))
            out.append(("omop", "vs-vc-whole", "/ValueSet/$validate-code", vs({"system": omop}, omop, code)))
        for url, extra in ((omop + "/ValueSet/Drug", {}), (omop + "/ValueSet/Measurement", {}), (omop + "/ValueSet/NoSuchDomain", {}),
                           (omop + "/ValueSet/Drug", {"valueSetVersion": "20240716"}), (omop + "/ValueSet/Drug", {"valueSetVersion": "1"}),
                           (omop + "/ValueSet", {})):
            out.append(("omop", "implicit-vs-expand", "/ValueSet/$expand?" + urllib.parse.urlencode({"url": url, **extra})))
        out.append(("omop", "implicit-vs-vc-not-in-domain", "/ValueSet/$validate-code?" + urllib.parse.urlencode(
            {"url": omop + "/ValueSet/Drug", "system": omop, "code": "45772705"})))
        for code in ("45772705", "3033733", "500000801", "04097430"):
            out.append(lk("omop", "lookup", system=omop, code=code))
        for prop in ("domain-id", "Is a", "source-concept-code", "domain", "inactive"):
            out.append(lk("omop", "lookup-property", system=omop, code="45772705", property=prop))
        for code, target in (("37073203", "http://loinc.org"), ("4042860", "http://loinc.org"), ("45772705", SCT),
                             ("45772705", "http://www.whocc.no/atc"), ("21600316", "http://www.whocc.no/atc"),
                             ("45772705", "http://hl7.org/fhir/sid/icd-9-proc"), ("999", SCT)):
            out.append(t("omop", system=omop, code=code, targetsystem=target))
        out.append(t("omop-reverse", system=SCT, code="704198001", targetsystem=omop))
        out.append(t("omop-reverse", system="http://loinc.org", code="LP405117-5", targetsystem=omop))
        out.append(t("omop-by-url", url=omop + "/ConceptMap/44819102", system=omop, code="37073203"))
        out.append(("omop", "subsumes", "/CodeSystem/$subsumes?" + urllib.parse.urlencode({"system": omop, "codeA": "4042860", "codeB": "45772705"})))
        out.append(("omop", "subsumes-unknown", "/CodeSystem/$subsumes?" + urllib.parse.urlencode({"system": omop, "codeA": "4042860", "codeB": "1"})))
    if any(n.startswith("unii-") for n in eds):
        for code in ("R16CO5Y76E", "362O9ITL9D", "NOTACODE00", "r16co5y76e"):
            out.append(lk("unii", "lookup", system=unii, code=code))
            out.append(vc("unii", "cs-vc", unii, code))
            out.append(("unii", "vs-vc-whole", "/ValueSet/$validate-code", vs({"system": unii}, unii, code)))
        out.append(("unii", "expand-whole", "/ValueSet/$expand", expand({"system": unii})))
        out.append(("unii", "expand-whole-text", "/ValueSet/$expand", expand({"system": unii}, {"name": "filter", "valueString": "aspirin"})))
        out.append(("unii", "expand-concepts", "/ValueSet/$expand", expand({"system": unii, "concept": [{"code": "R16CO5Y76E"}, {"code": "NOTACODE00"}]})))
        out.append(("unii", "expand-filter", "/ValueSet/$expand", expand({"system": unii, "filter": [{"property": "code", "op": "regex", "value": "R16.*"}]})))
        out.append(("unii", "subsumes", "/CodeSystem/$subsumes?" + urllib.parse.urlencode({"system": unii, "codeA": "R16CO5Y76E", "codeB": "362O9ITL9D"})))
    if any(n.startswith("icd11-mms") for n in eds):
        mms = "http://id.who.int/icd/release/11/mms"
        for code in ("1A00&XN8P1", "2110065613&271422288&2040998541/1847586521&1021954298&1670965842"):
            for language in ("en", "fr"):
                out.append(lk("icd11", "lookup-expression", system=mms, code=code, displayLanguage=language))
    # the bundled tables of FHIRsmith's internal providers (ISO 4217, UN M49, USPS)
    cur, m49, usps = "urn:iso:std:iso:4217", "http://unstats.un.org/unsd/methods/m49/m49.htm", "https://www.usps.com/"
    for system, code in ((cur, "USD"), (cur, "CLF"), (m49, "001"), (m49, "840"), (usps, "CA"), (usps, "AE")):
        out.append(lk("finite", "lookup", system=system, code=code))
        out.append(lk("finite", "lookup-allprops", system=system, code=code, property="*"))
        out.append(vc("finite", "cs-vc", system, code))
    out.append(lk("finite", "lookup-property", system=cur, code="USD", property="decimals"))
    for op, value in (("equals", "3"), ("equals", "-1"), ("=", "3"), ("in", "3"), ("equals", "x")):
        f = {"system": cur, "filter": [{"property": "decimals", "op": op, "value": value}]}
        out.append(("finite", f"expand-decimals-{op}", "/ValueSet/$expand", expand(f)))
        out.append(("finite", f"vs-vc-decimals-{op}", "/ValueSet/$validate-code", vs(f, cur, "BHD")))
    out.append(("finite", "expand-currency-property", "/ValueSet/$expand", expand({"system": cur, "concept": [{"code": "USD"}]},
                                                                                {"name": "property", "valueString": "decimals"})))
    for prop, value in (("class", "region"), ("type", "country"), ("class", "nothing")):
        out.append(("finite", "expand-m49", "/ValueSet/$expand", expand({"system": m49, "filter": [{"property": prop, "op": "=", "value": value}]},
                                                                        {"name": "count", "valueInteger": 5})))
    out.append(("finite", "expand-usps", "/ValueSet/$expand", expand({"system": usps})))
    out.append(("finite", "vs-vc-usps", "/ValueSet/$validate-code", vs({"system": usps}, usps, "UM")))
    # operations and endpoints beyond the four compared above (task 107): $translate with a supplied map, the core maps,
    # instance level, reverse; $batch-validate-code; $compare; $cache-control and $closure; routing, reads and errors
    P = lambda *params: {"resourceType": "Parameters", "parameter": list(params)}
    src, tgt = "urn:coverage:src", "urn:coverage:tgt"
    cs = lambda url, codes: {"resourceType": "CodeSystem", "url": url, "version": "1.0", "status": "active", "content": "complete",
                             "concept": [{"code": c} for c in codes]}
    cm = {"resourceType": "ConceptMap", "url": "urn:coverage:cm", "version": "1.0", "status": "active",
          "group": [{"source": src, "target": tgt, "element": [
              {"code": "a", "target": [{"code": "A", "display": "not echoed", "equivalence": "equivalent"}]},
              {"code": "b", "target": [{"equivalence": "unmatched", "comment": "no map"}]},
              {"code": "c", "target": [{"code": "C", "equivalence": "wider", "product": [{"property": "urn:p", "system": tgt, "value": "A"}]}]}],
              "unmapped": {"mode": "fixed", "code": "A", "display": "fixed"}},
              {"source": src, "target": "urn:coverage:other", "element": [{"code": "a", "target": [{"code": "X", "equivalence": "equal"}]}],
               "unmapped": {"mode": "provided"}}]}
    tx = [{"name": "tx-resource", "resource": r} for r in (cs(src, ["a", "b", "c", "d"]), cs(tgt, ["A", "C"]), cm)]
    tr = lambda kind, *params: ("translate", kind, "/ConceptMap/$translate", P(*params, *tx))
    for code in ("a", "b", "c", "d"):
        out.append(tr("supplied-map-url", {"name": "url", "valueUri": "urn:coverage:cm"}, {"name": "system", "valueUri": src}, {"name": "code", "valueCode": code}))
        out.append(tr("supplied-map-targetsystem", {"name": "system", "valueUri": src}, {"name": "code", "valueCode": code}, {"name": "targetsystem", "valueUri": tgt}))
    out.append(tr("supplied-map-no-target", {"name": "system", "valueUri": src}, {"name": "code", "valueCode": "a"}))
    out.append(tr("supplied-map-reverse", {"name": "system", "valueUri": tgt}, {"name": "code", "valueCode": "A"},
                  {"name": "reverse", "valueBoolean": True}, {"name": "targetsystem", "valueUri": src}))
    out.append(tr("supplied-map-targetcode", {"name": "targetCode", "valueCode": "A"}, {"name": "targetSystem", "valueUri": tgt}))
    out.append(tr("supplied-map-unknown-param", {"name": "url", "valueUri": "urn:coverage:cm"}, {"name": "system", "valueUri": src},
                  {"name": "code", "valueString": "a"}, {"name": "coverage-x", "valueString": "y"}))
    out.append(tr("unknown-map", {"name": "url", "valueUri": "urn:coverage:nope"}, {"name": "system", "valueUri": src}, {"name": "code", "valueCode": "a"}))
    g, gv3 = "http://hl7.org/fhir/administrative-gender", "http://terminology.hl7.org/CodeSystem/v3-AdministrativeGender"
    for code in ("male", "other"):
        out.append(t("core-map-targetsystem", system=g, code=code, targetsystem=gv3))
    out.append(("translate", "core-map-instance", "/ConceptMap/core-101/$translate?" + urllib.parse.urlencode(
        {"system": "http://hl7.org/fhir/address-use", "code": "old", "url": "ignored"})))
    out.append(("translate", "core-map-product", "/ConceptMap/$translate?" + urllib.parse.urlencode(
        {"url": "http://hl7.org/fhir/ConceptMap/102", "system": "http://terminology.hl7.org/CodeSystem/v2-0487", "code": "ACNFLD"})))
    entry = lambda *params: {"name": "validation", "resource": P(*params)}
    gvs = "http://hl7.org/fhir/ValueSet/administrative-gender"
    out.append(("batch", "vs-globals", "/ValueSet/$batch-validate-code", P({"name": "url", "valueUri": gvs},
        entry({"name": "system", "valueUri": g}, {"name": "code", "valueCode": "male"}),
        entry({"name": "coding", "valueCoding": {"system": g, "code": "nope"}}),
        entry({"name": "cache-id", "valueId": "ignored"}, {"name": "system", "valueUri": g}, {"name": "code", "valueCode": "female"}))))
    out.append(("batch", "cs-url-wins", "/CodeSystem/$batch-validate-code", P({"name": "url", "valueUri": g},
        entry({"name": "system", "valueUri": "urn:coverage:other"}, {"name": "code", "valueCode": "male"}))))
    out.append(("batch", "vs-no-entries", "/ValueSet/$batch-validate-code", P({"name": "url", "valueUri": gvs})))
    vs = lambda url, concepts: {"resourceType": "ValueSet", "url": url, "status": "active",
                                "compose": {"include": [{"system": g, **({"concept": [{"code": c} for c in concepts]} if concepts is not None else {})}]}}
    for a, b in ((["male"], None), (None, ["male", "female"]), ([], ["male"]), ([], [])):
        out.append(("compare", "inline", "/ValueSet/$compare", P({"name": "thisValueSet", "resource": vs("urn:coverage:a", a)},
                                                                {"name": "otherValueSet", "resource": vs("urn:coverage:b", b)})))
    out.append(("compare", "expand-empty-concept-list", "/ValueSet/$expand", P({"name": "valueSet", "resource": vs("urn:coverage:e", [])})))
    for path in ("/$cache-control", "/$cache-control?mode=bogus", "/$cache-control?mode=check", "/$cache-control?mode=end&cache-id=x",
                 "/$closure?name=x", "/", "/$versions", "/Patient", "/ValueSet/$foo", "/CodeSystem/$expand", "/ValueSet/x/$lookup",
                 "/CodeSystem/no_such-id!", "/ValueSet/coverage-nope/$expand", "/ConceptMap/coverage-nope/$translate?system=a&code=b",
                 "/ValueSet/$validate-code", "/CodeSystem/$lookup?system=" + g + "&code=male&_pretty=true&coverage-x=1",
                 "/ValueSet/$expand?url=" + gvs + "&exclude-system=" + urllib.parse.quote(g + "|4.0.1"),
                 "/ValueSet/$expand?url=" + gvs + "&profile=urn:coverage:profile"):
        out.append(("http", "route", path))
    # searches (tx/workers/search.js) and $expand edge parameters (task 111)
    for q in ({"_summary": "count"}, {"publisher": "HL7", "_summary": "count"}, {"url:below": "http://hl7.org/fhir/ValueSet/a", "_elements": "url"},
              {"url:contains": "GENDER", "_elements": "url,version"}, {"text": "gender", "_summary": "count"}, {"name": "gender", "_summary": "true", "_count": "2"},
              {"_count": "2", "_offset": "3", "_sort": "url", "_elements": "url"}, {"_count": "abc", "_summary": "count"}, {"system": "http://loinc.org", "_summary": "count"},
              {"jurisdiction": "001", "_summary": "count"}, {"identifier": "urn:ietf:rfc:3986", "_elements": "url"}, {"status": "act", "_summary": "count"},
              {"_id": "core-administrative-gender,core-101", "_elements": "url"}, {"version": "4.0.x", "_summary": "count"}, {"coverage-x": "1", "_summary": "count"},
              {"_count": "0"}, {"_summary": "text", "_count": "1"}, {"_total": "none", "_count": "1", "_elements": "id"}):
        for kind in ("CodeSystem", "ValueSet", "ConceptMap"):
            out.append(("search", kind, f"/{kind}?" + urllib.parse.urlencode(q)))
    out.append(("search", "repeated-name", "/ValueSet?name=a&name=b"))
    out.append(("search", "posted-json", "/CodeSystem/_search", {"name": "gender", "_elements": "url"}))
    for q in ({"count": "-5"}, {"offset": "abc", "count": "2"}, {"filter": "  "}, {"property": "*", "count": "3"}, {"includeDefinition": "true", "count": "1"}):
        for url in (gvs, "http://terminology.hl7.org/ValueSet/v3-ActEncounterCode", SCT + "?fhir_vs=isa/22298006", "http://loinc.org/vs/LL715-4"):
            out.append(("expand", "edge", "/ValueSet/$expand?" + urllib.parse.urlencode({"url": url, **q})))
    out.append(("expand", "loinc-check-version", "/ValueSet/$expand", P({"name": "url", "valueUri": "http://loinc.org/vs/LL715-4"},
        {"name": "check-system-version", "valueCanonical": "http://loinc.org|2.82"})))
    out.append(("http", "wrong-resource-body", "/CodeSystem/$lookup", {"resourceType": "Patient"}))
    out.append(("http", "valueset-body-expand", "/ValueSet/$expand", {"resourceType": "ValueSet", "url": "urn:coverage:nocompose", "status": "active"}))
    return out


def call(base, path, body=None):
    request = base + path
    if body is not None:
        request = urllib.request.Request(request, json.dumps(body).encode(),
                                         {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"})
    try:
        with urllib.request.urlopen(request, timeout=120) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        try:
            return e.code, json.loads(e.read())
        except ValueError:
            return e.code, None
    except Exception as ex:  # a timeout or a refused connection is an answer of its own
        return "EXC " + str(ex)[:60], None


def norm(x):
    if isinstance(x, dict):
        d = {k: norm(v) for k, v in x.items() if k not in DROP}
        if d.get("name") == "diagnostics" and len(d) == 2:
            return None
        return d
    if isinstance(x, list):
        items = [norm(v) for v in x]
        return sorted((i for i in items if i is not None), key=lambda i: json.dumps(i, sort_keys=True))
    if isinstance(x, str):  # search links and fullUrls name the server
        return re.sub(r"//127\.0\.0\.1:\d+/", "//HOST/", x)
    return x


def start_js(checkout, manifest, dest, release):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import js_oracle
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    dest.mkdir(parents=True)
    env = js_oracle.prepare(release, port, dest, manifest.resolve(), checkout.resolve())
    log = (dest / "server.log").open("w")
    proc = subprocess.Popen(["nice", str(js_oracle.NODE), "--max-old-space-size=4096", "server.js"],
                            cwd=checkout, env=env, stdout=log, stderr=log)
    base = f"http://127.0.0.1:{port}/{release}"
    deadline = time.time() + 600
    while True:
        if proc.poll() is not None:
            raise SystemExit(f"JS server exited during startup; see {dest / 'server.log'}")
        if time.time() > deadline:
            proc.kill()
            raise SystemExit("JS server not ready in 600 s")
        try:
            with urllib.request.urlopen(base + "/metadata", timeout=2):
                return proc, base
        except OSError:
            time.sleep(0.5)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--manifest", type=Path, required=True)
    ap.add_argument("--rust", required=True, help="Rust base URL, e.g. http://127.0.0.1:PORT/r4")
    ap.add_argument("--js", help="JS base URL of a running JS server")
    ap.add_argument("--start-js", type=Path, help="FHIRsmith checkout to start the JS server from")
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    if bool(args.js) == bool(args.start_js):
        ap.error("give one of --js and --start-js")
    proc, js = None, args.js
    if args.start_js:
        proc, js = start_js(args.start_js, args.manifest, args.out.parent / (args.out.stem + "-js"),
                            args.rust.rstrip("/").rsplit("/", 1)[-1])
    try:
        res, groups = [], collections.Counter()
        for ed, kind, path, *body in cases(args.manifest):
            rs, rb = call(args.rust, path, *body)
            jst, jb = call(js, path, *body)
            same = rs == jst and norm(rb) == norm(jb)
            res.append({"edition": ed, "kind": kind, "path": path, "rust": [rs, rb], "js": [jst, jb],
                        "same": same, "same_status": rs == jst})
            if not same:
                groups[(ed, kind, "status" if rs != jst else "body")] += 1
            print(("SAME " if same else "DIFF-STATUS " if rs != jst else "DIFF-BODY ") + f"{rs}/{jst} {ed} {kind}", flush=True)
    finally:
        if proc:
            proc.terminate()
            proc.wait(timeout=30)
    json.dump(res, open(args.out, "w"), indent=0)
    print("\ndiffering groups (edition, kind, what differs: count):")
    for (ed, kind, what), n in sorted(groups.items()):
        print(f"  {ed} {kind} {what}: {n}")
    print(f"\n{sum(r['same'] for r in res)} of {len(res)} identical after normalising; "
          f"status differs in {sum(not r['same_status'] for r in res)}")


if __name__ == "__main__":
    main()
