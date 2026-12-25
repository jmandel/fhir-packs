#!/usr/bin/env python3
"""Compare this server's answers on a v5 edition file and on the tx-terminology/1 file of the
same release, and time both.

    tools/format1_compare.py requests --file NEW.db --out requests.jsonl
    tools/format1_compare.py run --requests requests.jsonl --out RUN_DIR \
        --a-server BIN_A --a-file V5.db --b-server BIN_B --b-file NEW.db [--repeat 5]

`requests` writes a request list taken from the file itself (codes, parents, refsets, literal
values, words of displays): $lookup, $validate-code, $subsumes, $expand with each kind of
filter the server reads from the file, text filters, ECL (SNOMED CT), whole-system pages.

`run` starts one server per side, each holding only its file (the replay manifest's
fhirsmith_expansion_order), sends every request to both, compares the normalised responses
(resource ids, meta, timestamps and expansion identifiers removed), then times each request
`--repeat` times per side, alternating, after the comparison pass has warmed both. Stored
answers (`answer_reuse`) are off on both sides, so every timed request reads the edition.
Writes RUN_DIR/report.json (every request, both answers where they differ, timings) and
RUN_DIR/report.txt. Run it under the heavy-run lock.
"""
import argparse
import http.client
import json
import os
import re
from pathlib import Path
import socket
import sqlite3
import statistics
import subprocess
import sys
import time
import urllib.parse

SCT = "http://snomed.info/sct"
LOINC = "http://loinc.org"
RXN = "http://www.nlm.nih.gov/research/umls/rxnorm"
NDC = "http://hl7.org/fhir/sid/ndc"


def ro(path):
    return sqlite3.connect("file:" + urllib.parse.quote(str(Path(path).resolve())) + "?mode=ro&immutable=1", uri=True)


def expand(system, version, filters=None, count=20, offset=0, text=None, extra=None, include=None, active=None,
           designations=False, lang=None):
    inc = {"system": system, "version": version}
    if filters:
        inc["filter"] = filters
    if include:
        inc.update(include)
    vs = {"resourceType": "ValueSet", "status": "active", "compose": {"include": [inc]}}
    if active is not None:
        vs["compose"]["inactive"] = not active
    params = [{"name": "valueSet", "resource": vs}, {"name": "count", "valueInteger": count}]
    if offset:
        params.append({"name": "offset", "valueInteger": offset})
    if text:
        params.append({"name": "filter", "valueString": text})
    if active is not None:
        params.append({"name": "activeOnly", "valueBoolean": active})
    if designations:
        params.append({"name": "includeDesignations", "valueBoolean": True})
    if lang:
        params.append({"name": "displayLanguage", "valueCode": lang})
    for e in extra or []:
        params.append(e)
    return {"method": "POST", "path": "ValueSet/$expand", "body": {"resourceType": "Parameters", "parameter": params}}


def f(prop, op, value):
    return {"property": prop, "op": op, "value": value}


def requests_for(path):
    db = ro(path)
    q = lambda sql, *a: db.execute(sql, a).fetchall()
    one = lambda sql, *a: (q(sql, *a) or [None])[0]
    cs, system, version, total, active = one("select cs_id, uri, version, concept_count, active_count from code_system where served = 1")
    code = lambda cid: one("select code from concept where id = ?", cid)[0]
    disp = lambda cid: one("select display from concept where id = ?", cid)[0]
    pid = lambda c: (one("select id from property where cs_id = ? and code = ?", cs, c) or [None])[0]
    out = []
    add = lambda name, r: out.append({"name": name, **r})
    lookup = lambda c, **kw: {"method": "GET", "path": "CodeSystem/$lookup", "query": {"system": system, "version": version, "code": c, **kw}}
    validate = lambda c, **kw: {"method": "GET", "path": "CodeSystem/$validate-code", "query": {"url": system, "version": version, "code": c, **kw}}
    subsumes = lambda a, b: {"method": "GET", "path": "CodeSystem/$subsumes", "query": {"system": system, "version": version, "codeA": a, "codeB": b}}

    # concepts spread over the id space, active and inactive
    step = max(1, total // 120)
    sample = [i for i in range(1, total + 1, step)][:120]
    sample += [active, active + 1, total] if total > active else [active]
    for cid in sample:
        add(f"lookup {cid}", lookup(code(cid)))
    for cid in sample[:60]:
        c, d = code(cid), disp(cid)
        add(f"validate {cid}", validate(c, **({"display": d} if d else {})))
        add(f"validate-wrong {cid}", validate(c, display="zz not the display"))
    add("validate unknown", validate("not-a-code-f1"))
    add("lookup unknown", lookup("not-a-code-f1"))
    add("lookup properties", lookup(code(sample[3]), property="*"))
    hier = one("select id from property where cs_id = ? and subsumption = 1 order by id", cs)
    parents = []
    if hier:
        parents = q("select subject_id, target_id from link where property_id = ? and group_id = 0 and active = 1 "
                    "and subject_id % 997 = 1 and subject_id <= ? and target_id <= ? order by subject_id limit 30",
                    hier[0], active, active)
        for s, t in parents:
            add(f"subsumes {s}>{t}", subsumes(code(t), code(s)))
            add(f"subsumes {s}<{t}", subsumes(code(s), code(t)))
            add(f"lookup parent {t}", lookup(code(t)))
        # broad, middle and narrow hierarchies
        sizes = q("select value, card from ix_set where kind = 4 and value_kind = 1 order by card desc")
        picks = [sizes[0], sizes[len(sizes) // 50], sizes[len(sizes) // 5], sizes[len(sizes) // 2], sizes[-1]] if sizes else []
        for value, card in picks:
            c = code(int(value))
            for op in ("is-a", "descendent-of"):
                add(f"expand {op} {c} ({card})", expand(system, version, [f("concept", op, c)]))
                add(f"expand {op} {c} active", expand(system, version, [f("concept", op, c)], active=True))
            add(f"expand is-a {c} offset", expand(system, version, [f("concept", "is-a", c)], offset=card // 2, count=7))
            add(f"expand is-not-a {c}", expand(system, version, [f("concept", "is-not-a", c)], count=10))
            add(f"expand child-of {c}", expand(system, version, [f("concept", "child-of", c)]))
            add(f"expand descendent-leaf {c}", expand(system, version, [f("concept", "descendent-leaf", c)]))
        for s, t in parents[:5]:
            add(f"expand generalizes {s}", expand(system, version, [f("concept", "generalizes", code(s))]))
    # whole system pages
    add("expand whole", expand(system, version, count=25))
    add("expand whole active", expand(system, version, count=25, active=True))
    add("expand whole deep", expand(system, version, count=11, offset=total // 2))
    add("expand whole deep active", expand(system, version, count=11, offset=active // 2, active=True))
    add("expand whole tail", expand(system, version, count=11, offset=total - 5))
    add("expand inactive=true", expand(system, version, [f("inactive", "=", "true")], count=15))
    add("expand concept in", expand(system, version, [f("concept", "in", ",".join(code(c) for c in sample[1:8]))]))
    add("expand concept =", expand(system, version, [f("concept", "=", code(sample[5]))]))
    add("expand code regex", expand(system, version, [f("code", "regex", code(sample[9])[:3] + ".*")], count=10))
    add("expand list", {"method": "POST", "path": "ValueSet/$expand", "body": {"resourceType": "Parameters", "parameter": [
        {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [
            {"system": system, "version": version, "concept": [{"code": code(c)} for c in sample[:15]]}]}}},
        {"name": "includeDesignations", "valueBoolean": True}]}})
    # filters on each filterable link / literal property: the commonest and a rare value
    props = q("select id, code, shape from property where cs_id = ? and filterable = 1 and shape in ('link','literal') "
              "and inverse_of is null and closure_from is null and subsumption = 0 "
              "and coalesce((select card from ix_set where kind = 6 and property_id = property.id), 0) > 0 "
              "order by (select card from ix_set where kind = 6 and property_id = property.id) desc", cs)
    if system == SCT:
        props = props[:25]
    for p, pcode, shape in props:
        vk = 1 if shape == "link" else 2
        sets = q("select value, card from ix_set where kind = 5 and property_id = ? and value_kind = ? order by card desc", p, vk)
        if not sets:
            continue
        for value, card in [sets[0], sets[len(sets) // 2], sets[-1]]:
            v = code(int(value)) if vk == 1 else str(value)
            name = "moduleId" if pcode == "moduleId" else pcode
            add(f"expand {name} = {v} ({card})", expand(system, version, [f(name, "=", v)]))
        add(f"expand {pcode} exists", expand(system, version, [f(pcode, "exists", "true")], count=10))
        add(f"expand {pcode} exists false", expand(system, version, [f(pcode, "exists", "false")], count=10))
        if len(sets) > 2:
            vals = [code(int(x[0])) if vk == 1 else str(x[0]) for x in sets[-3:]]
            add(f"expand {pcode} in", expand(system, version, [f(pcode, "in", ",".join(vals))]))
    # text filters: words of displays, within the system and within a hierarchy
    words = []
    for cid in sample[:40]:
        d = disp(cid) or ""
        for w in d.replace("/", " ").replace("-", " ").split():
            if w.isalpha() and len(w) >= 4 and w.lower() not in words:
                words.append(w.lower())
    for w in words[:25]:
        add(f"text {w}", expand(system, version, text=w))
    for w in words[:6]:
        add(f"text {w} deep", expand(system, version, text=w, offset=10, count=5))
    for d in [disp(c) for c in sample[10:16] if disp(c)]:
        add(f"text phrase {d[:30]}", expand(system, version, text=" ".join(d.split()[:3])))
    add("text code prefix", expand(system, version, text=code(sample[7])[:4]))
    if parents:
        root = code(parents[0][1])
        for w in words[:5]:
            add(f"text {w} in {root}", expand(system, version, [f("concept", "is-a", root)], text=w))
    add("designations", expand(system, version, [f("concept", "in", ",".join(code(c) for c in sample[20:26]))],
                               designations=True))

    # catalog resources, and membership through ValueSet/$validate-code
    add("CodeSystem search", {"method": "GET", "path": "CodeSystem", "query": {"url": system}})
    add("metadata", {"method": "GET", "path": "metadata", "query": {"mode": "terminology"}})
    vsv = lambda c, filters: {"method": "POST", "path": "ValueSet/$validate-code", "body": {"resourceType": "Parameters", "parameter": [
        {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [
            {"system": system, "version": version, "filter": filters}]}}},
        {"name": "coding", "valueCoding": {"system": system, "version": version, "code": c}}]}}
    for s_, t in parents[:6]:
        for root in (t, s_):
            add(f"vs-validate {code(s_)} is-a {code(root)}", vsv(code(s_), [f("concept", "is-a", code(root))]))
            add(f"vs-validate {code(s_)} descendent-of {code(root)}", vsv(code(s_), [f("concept", "descendent-of", code(root))]))
            add(f"vs-validate {code(s_)} is-not-a {code(root)}", vsv(code(s_), [f("concept", "is-not-a", code(root))]))
    for p, pcode, shape in props[:8]:
        vk = 1 if shape == "link" else 2
        row = one("select value from ix_set where kind = 5 and property_id = ? and value_kind = ? order by card limit 1", p, vk)
        if row:
            v = code(int(row[0])) if vk == 1 else str(row[0])
            for cid in sample[:3]:
                add(f"vs-validate {code(cid)} {pcode}={v}", vsv(code(cid), [f(pcode, "=", v)]))
    if system == SCT:
        add_snomed(q, one, code, disp, add, expand, lookup, validate, system, version, cs, sample, active)
    if system == LOINC:
        add_loinc(q, one, code, add, expand, lookup, validate, system, version, cs, pid)
    if system == RXN:
        add_rxnorm(q, one, code, add, expand, lookup, system, version, cs, pid, active, total)
    if system.startswith("http://id.who.int/icd/"):
        add_icd11(q, one, code, add, expand, lookup, validate, system, version, cs, pid, sample)
    if system == NDC:
        add_ndc(q, one, code, add, expand, lookup, validate, system, version, cs, pid, sample, active, total)
    return out


def add_icd11(q, one, code, add, expand, lookup, validate, system, version, cs, pid, sample):
    """ICD-11: short codes (identifier resolves 1), named-only and expansion properties, titles and
    designations per language, definitions, the Foundation map, postcoordinated expressions and
    the scale ValueSets derived from the axis records."""
    aliases = q("select cast(value as text), subject_id from identifier where resolves = 1 and subject_id % 211 = 3 limit 12")
    # short codes that are all digits (stored as INTEGER)
    aliases += q("select cast(value as text), subject_id from identifier where resolves = 1 and typeof(value) = 'integer' limit 6")
    ext = "http://id.who.int/icd/schema/extension/classificationCode"
    for a, cid in aliases:
        add(f"lookup alias {a}", lookup(a))
        add(f"validate alias {a}", validate(a))
        add(f"validate canonical {code(cid)}", validate(code(cid)))
        add(f"expand list alias {a}", {"method": "POST", "path": "ValueSet/$expand", "body": {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [
                {"system": system, "version": version, "concept": [{"code": a}, {"code": code(cid)}]}]}}}]}})
    for a, cid in aliases[:4]:
        for value in (a, "XX99"):
            add(f"validate extension {code(cid)} {value}", {"method": "POST", "path": "CodeSystem/$validate-code", "body": {
                "resourceType": "Parameters", "parameter": [{"name": "coding", "valueCoding": {
                    "system": system, "version": version, "code": code(cid),
                    "extension": [{"url": ext, "valueString": value}]}}]}})
    for cid in sample[:10]:
        c = code(cid)
        for lang in ("es", "fr", "zh", "ar"):
            add(f"lookup {c} {lang}", lookup(c, displayLanguage=lang))
        for prop in ("child", "browserUrl", "residual", "source", "source.details", "definition", "designation"):
            add(f"lookup {c} {prop}", lookup(c, property=prop))
    add("expand designations es", expand(system, version, [f("concept", "in", ",".join(code(c) for c in sample[30:36]))],
                                         designations=True, lang="es"))
    for rel in ("postcoordinationAxis",):
        rid = pid(rel)
        if not rid:
            continue
        stems = q("select subject_id, json_extract(fields,'$[4]'), json_extract(fields,'$[1]') from record where relation_id = ? and subject_id % 97 = 5 order by subject_id, seq limit 15", rid)
        for stem, vs, axis in stems:
            c = code(stem)
            add(f"lookup pc-metadata {c}", lookup(c, **{"post-coordination-metadata": "true"}))
            add(f"validate stem {c}", validate(c))
            add(f"ValueSet read {vs}", {"method": "GET", "path": "ValueSet", "query": {"url": vs}})
            add(f"expand scale {vs}", {"method": "GET", "path": "ValueSet/$expand", "query": {"url": vs, "count": "15"}})
            root = one("select target_id from record where relation_id = ? and subject_id = ? and target_id is not null order by seq limit 1",
                       pid("postcoordinationRoot"), stem)
            if root:
                r = code(root[0])
                expr = f"{c}&{axis}={r}"
                for e in (f"{c}&{r}", f"{c}/{r}", expr, f"{c}&{r}&{r}", f"{c}&zz"):
                    add(f"lookup expr {e}", lookup(e))
                    add(f"validate expr {e}", validate(e))
                add(f"expand expr in whole {c}", {"method": "POST", "path": "ValueSet/$validate-code", "body": {"resourceType": "Parameters", "parameter": [
                    {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [{"system": system, "version": version}]}}},
                    {"name": "coding", "valueCoding": {"system": system, "version": version, "code": f"{c}&{r}"}}]}})
                add(f"subsumes expr {c}", subsumes_req(system, version, c, f"{c}&{r}"))
        add("expand whole count 0", expand(system, version, count=0))
    add("text short code", expand(system, version, text="1A0"))
    add("expand classKind", expand(system, version, [f("classKind", "=", "category")], count=10))


def subsumes_req(system, version, a, b):
    return {"method": "GET", "path": "CodeSystem/$subsumes", "query": {"system": system, "version": version, "codeA": a, "codeB": b}}


def add_ndc(q, one, code, add, expand, lookup, validate, system, version, cs, pid, sample, active, total):
    """NDC: 11 digit codes (identifier resolves 2, and 0 for the shared codes a package loses),
    the alias literals, the filter list (behaviour.filters), the listing order."""
    eleven = q("select cast(value as text), subject_id from identifier where resolves = 2 and subject_id % 4999 = 7 limit 12")
    eleven += q("select cast(value as text), subject_id from identifier where resolves = 2 and typeof(value) = 'text' limit 4")
    lost = q("select cast(value as text), subject_id from identifier where resolves = 0 limit 3")
    for v, cid in eleven + lost:
        add(f"lookup 11 {v}", lookup(v))
        add(f"lookup 11 {v} all", lookup(v, property="*"))
        add(f"validate 11 {v}", validate(v))
        add(f"validate 10 of {v}", validate(code(cid)))
        add(f"expand list 11 {v}", {"method": "POST", "path": "ValueSet/$expand", "body": {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [
                {"system": system, "version": version, "concept": [{"code": v}, {"code": code(cid)}]}]}}}]}})
    for cid in sample[:8]:
        add(f"lookup {code(cid)} kind", lookup(code(cid), property="kind"))
    for flt in ([f("code-type", "=", "11-digit")], [f("code-type", "=", "10-digit")], [f("code-type", "=", "product")],
                [f("kind", "=", "package")], [f("kind", "=", "product")], [f("inactive", "=", "true")], [f("inactive", "=", "false")],
                [f("category", "=", "HUMAN PRESCRIPTION DRUG")], [f("category", "in", "HUMAN OTC DRUG,VACCINE")],
                [f("code-type", "=", "11-digit"), f("kind", "=", "package")], [f("route", "=", "ORAL")], [f("kind", "=", "other")],
                [f("kind", "in", "product")], [f("code-type", "=", "12-digit")], [f("category", "regex", "HUMAN.*")]):
        name = " & ".join(f"{x['property']} {x['op']} {x['value']}" for x in flt)
        add(f"expand {name}", expand(system, version, flt, count=12))
        add(f"expand {name} deep", expand(system, version, flt, count=7, offset=40000))
        add(f"expand {name} active", expand(system, version, flt, count=12, active=True))
    for v, cid in eleven[:4]:
        add(f"vs-validate 11 {v} code-type", {"method": "POST", "path": "ValueSet/$validate-code", "body": {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [
                {"system": system, "version": version, "filter": [f("code-type", "=", "11-digit")]}]}}},
            {"name": "coding", "valueCoding": {"system": system, "version": version, "code": v}}]}})
    for w in ("aspirin", "tablet", "insulin", "0002"):
        add(f"text {w} 11-digit", expand(system, version, [f("code-type", "=", "11-digit")], text=w, count=10))


def add_snomed(q, one, code, disp, add, expand, lookup, validate, system, version, cs, sample, active):
    ecl = lambda e: [f("constraint", "=", e)]
    refsets = q("select p.concept_id, p.code, p.role, p.subject_kind, s.card from property p join ix_set s on s.kind = 7 and s.property_id = p.id "
                "where p.cs_id = ? and p.shape = 'record' order by s.card", cs)
    for cid, rcode, role, sk, card in refsets:
        add(f"expand refset = {rcode} ({role or sk})", expand(system, version, [f("concept", "in", rcode)], count=10))
        add(f"ecl ^ {rcode}", expand(system, version, ecl(f"^ {rcode}"), count=10))
        add(f"validate refset member {rcode}", {"method": "GET", "path": "CodeSystem/$lookup",
                                                "query": {"system": system, "version": version, "code": rcode}})
    # members of a refset with a lookup each, and history
    for code_ in [r[0] for r in q("select c.code from record r join concept c on c.id = r.subject_id where r.relation_id = "
                                     "(select id from property where cs_id = ? and code = '900000000000527005') and r.active = 1 limit 5", cs)]:
        add(f"lookup same-as {code_}", lookup(code_))
    exprs = ["<< 404684003", "< 64572001", "> 22298006", ">> 22298006", "<! 64572001", ">! 22298006",
             "<< 404684003 : 363698007 = << 39057004", "<< 404684003 : { 363698007 = << 39057004, 116676008 = << 415582006 }",
             "<< 373873005 : 1142135004 > #10", "<< 373873005 : 1142139005 = #1", "<< 763158003 : 411116001 = 385055001",
             "< 19829001 AND < 301867009", "< 19829001 OR < 301867009", "< 19829001 MINUS < 301867009",
             "^ 900000000000497000 AND << 404684003", "* : 246075003 = 387517004", "<< 404684003 . 363698007",
             "< 404684003 : R 363698007 = 39057004", "<<404684003 {{ C definitionStatus = defined }}",
             "<< 404684003 {{ D term = \"heart\" }}", "<< 404684003 {{ D term = wild:\"*attack*\", typeId = 900000000000013009 }}",
             "<< 404684003 {{ C effectiveTime > 20250101 }}", "<< 195967001 {{ D language = en }}",
             "^ 900000000000527005 {{ M targetComponentId = 22298006 }}", "<< 22298006 {{ +HISTORY-MIN }}",
             "<< 22298006 {{ +HISTORY }}", "!!> (<< 22298006)", "!!< (> 22298006)", "*", "<< 138875005 {{ C active = false }}",
             "^ 723264001", "(<< 404684003 : 363698007 = << 80891009) MINUS << 22298006"]
    for e in exprs:
        add(f"ecl {e}", expand(system, version, ecl(e), count=15))
        add(f"ecl total {e}", expand(system, version, ecl(e), count=0))
    add("expressions = false", expand(system, version, [f("expressions", "=", "false"), f("concept", "is-a", "22298006")]))
    add("display regex", expand(system, version, [f("display", "regex", "Myocardial infarction.*")], count=10))
    add("mapped exists", expand(system, version, [f("mapped:30051010000102", "exists", "true")], count=10))
    for c in ["22298006", "404684003", "138875005", "73211009", "195967001"]:
        add(f"lookup {c}", lookup(c))
        add(f"lookup {c} en-GB", lookup(c, displayLanguage="en-GB"))
        add(f"lookup {c} all", lookup(c, property="*"))
    for e in ["22298006:363698007=80891009", "64572001:116676008=55641003,363698007=80891009",
              "22298006 + 64572001", "73211009:{246075003=387517004}", "404684003:1142139005=#2"]:
        add(f"lookup expr {e}", lookup(e))
        add(f"validate expr {e}", validate(e))
    # description ids as codes; displays of each kind
    for did, cid in q("select external_id, concept_id from item where cs_id = ? and kind = 0 and concept_id <= ? and id % 50021 = 0 limit 5", cs, active):
        add(f"validate description id {did}", validate(str(did)))
        dterm = one("select text from item where concept_id = ? and kind = 0 and active = 1 order by rank desc, id limit 1", cid)
        if dterm:
            add(f"validate synonym {cid}", validate(code(cid), display=dterm[0]))
    inactive_desc = q("select c.code, i.text from item i join concept c on c.id = i.concept_id where i.active = 0 and i.kind = 0 and c.active = 1 and i.id % 1009 = 0 limit 5")
    for c, t in inactive_desc:
        add(f"validate retired term {c}", validate(c, display=t))
    add("translate implicit", {"method": "GET", "path": "ConceptMap/$translate",
                               "query": {"url": "http://snomed.info/sct?fhir_cm=900000000000527005", "system": system, "code": "1003370004"}})
    add("expand moduleId", expand(system, version, [f("moduleId", "=", "449080006")], count=10))
    add("expand child-of 22298006", expand(system, version, [f("concept", "child-of", "22298006")]))


def add_loinc(q, one, code, add, expand, lookup, validate, system, version, cs, pid):
    for c in ["2345-7", "LP14082-9", "LA6113-0", "LL1-9", "8480-6", "94500-6", "LP7786-9", "LG41762-2", "LP29693-6", "55399-0"]:
        add(f"lookup {c}", lookup(c))
        add(f"lookup {c} all", lookup(c, property="*"))
        add(f"lookup {c} fr", lookup(c, displayLanguage="fr-FR"))
    lists = q("select subject_id, count(*) from link where property_id = ? and active = 1 group by 1 order by 2 desc limit 3", pid("Answer"))
    small = q("select subject_id from link where property_id = ? and active = 1 group by 1 having count(*) between 3 and 12 limit 3", pid("Answer"))
    for (l, *_) in lists + small:
        ll = code(l)
        add(f"expand LIST {ll}", expand(system, version, [f("LIST", "=", ll)]))
        add(f"expand answers-for {ll}", expand(system, version, [f("answers-for", "=", ll)]))
        add(f"expand refset {ll}", expand(system, version, [f("refset", "=", ll)]))
        add(f"lookup list {ll}", lookup(ll))
    for (t,) in q("select subject_id from link where property_id = ? and active = 1 limit 3", pid("answers-for")):
        add(f"expand answers-for {code(t)}", expand(system, version, [f("answers-for", "=", code(t))]))
    for (a,) in q("select target_id from link where property_id = ? and active = 1 limit 3", pid("Answer")):
        add(f"expand AnswerList {code(a)}", expand(system, version, [f("AnswerList", "=", code(a))]))
    add("expand AnswerList exists", expand(system, version, [f("AnswerList", "exists", "true")], count=10))
    add("expand child exists", expand(system, version, [f("child", "exists", "true")], count=10))
    add("expand child = LP29693-6", expand(system, version, [f("child", "=", "LP29693-6")]))
    add("expand parent = LP29693-6", expand(system, version, [f("parent", "=", "LP29693-6")]))
    add("expand ancestor = LP29693-6", expand(system, version, [f("ancestor", "=", "LP29693-6")]))
    add("expand ancestor in", expand(system, version, [f("ancestor", "in", "LP29693-6,LP7786-9")]))
    add("expand copyright LOINC", expand(system, version, [f("copyright", "=", "LOINC")], count=10))
    add("expand copyright 3rdParty", expand(system, version, [f("copyright", "=", "3rdParty")], count=10))
    add("expand CLASSTYPE label", expand(system, version, [f("CLASSTYPE", "=", "Laboratory class")], count=10))
    add("expand CLASSTYPE 2", expand(system, version, [f("CLASSTYPE", "=", "2")], count=10))
    add("expand ORDER_OBS case", expand(system, version, [f("ORDER_OBS", "=", "observation")], count=10))
    add("expand STATUS NotStated", expand(system, version, [f("STATUS", "=", "NotStated")], count=10))
    add("expand STATUS DEPRECATED", expand(system, version, [f("STATUS", "=", "DEPRECATED")], count=10))
    add("expand COMPONENT display", expand(system, version, [f("COMPONENT", "=", "Glucose")], count=10))
    add("expand CLASS regex", expand(system, version, [f("CLASS", "regex", "CHEM.*")], count=10))
    add("expand two filters", expand(system, version, [f("CLASS", "=", "CHEM"), f("SCALE_TYP", "=", "LP7753-9")], count=10))
    add("expand answer-list", expand(system, version, [f("answer-list", "=", "LA6113-0")], count=10))
    for w, lang in [("glucose", "en"), ("sang", "fr-FR"), ("Blut", "de-DE"), ("혈액", "ko-KR"), ("sangre", "es-ES"), ("blood pressure", None)]:
        add(f"text {w} {lang}", expand(system, version, text=w, lang=lang))
        add(f"text {w} {lang} CHEM", expand(system, version, [f("CLASS", "=", "CHEM")], text=w, lang=lang))
    add("translate loinc sct", {"method": "GET", "path": "ConceptMap/$translate",
                                "query": {"url": "http://loinc.org/cm/sct", "system": system, "code": "LP14082-9"}})
    add("validate LA", validate("LA6113-0", display="Oral"))


def add_rxnorm(q, one, code, add, expand, lookup, system, version, cs, pid, active, total):
    for c in ["161", "1191", "197361", "213269", "1049630", "2178272", "316072", "1000001"]:
        add(f"lookup {c}", lookup(c))
        add(f"lookup {c} all", lookup(c, property="*"))
    archived = q("select c.code from concept c where c.id > ? and not exists (select 1 from literal l where l.subject_id = c.id and l.property_id = ?) limit 5", active, pid("SUPPRESS"))
    obsolete = q("select c.code from concept c where c.id > ? and exists (select 1 from literal l where l.subject_id = c.id and l.property_id = ?) limit 5", active, pid("SUPPRESS"))
    for (c,) in archived + obsolete:
        add(f"lookup inactive {c}", lookup(c))
        add(f"validate inactive {c}", {"method": "GET", "path": "CodeSystem/$validate-code", "query": {"url": system, "version": version, "code": c}})
        add(f"expand list inactive {c}", {"method": "POST", "path": "ValueSet/$expand", "body": {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": {"resourceType": "ValueSet", "status": "active", "compose": {"include": [
                {"system": system, "version": version, "concept": [{"code": c}]}]}}}]}})
    for tty in ["SCD", "SBD", "IN", "BN", "PIN", "DF", "SY", "TMSY"]:
        add(f"expand TTY {tty}", expand(system, version, [f("TTY", "=", tty)]))
        add(f"expand tty lower {tty}", expand(system, version, [f("tty", "=", tty)], count=5))
    add("expand TTY in", expand(system, version, [f("TTY", "in", "SCD,SBD")]))
    add("expand TTY not-in", expand(system, version, [f("TTY", "not-in", "SCD,SBD")], count=10))
    add("expand SAB", expand(system, version, [f("SAB", "=", "RXNORM")], count=10))
    add("expand STY", expand(system, version, [f("STY", "=", "T200")], count=10))
    add("expand SUPPRESS", expand(system, version, [f("SUPPRESS", "=", "O")], count=10))
    for rel in ["RB", "RO", "RN"]:
        add(f"expand {rel} = 161", expand(system, version, [f(rel, "=", "161")]))
        add(f"expand {rel} exists", expand(system, version, [f(rel, "exists", "true")], count=10))
        add(f"expand {rel} not-in", expand(system, version, [f(rel, "not-in", "161")], count=10))
    for rela, v in [("has_ingredient", "161"), ("tradename_of", "213269"), ("has_dose_form", "317541"), ("isa", "161"),
                    ("has_precise_ingredient", "161"), ("has_active_ingredient", "161"), ("consists_of", "315266")]:
        add(f"expand {rela} = {v}", expand(system, version, [f(rela, "=", v)]))
        add(f"expand {rela} = CUI:{v}", expand(system, version, [f(rela, "=", "CUI:" + v)], count=5))
    add("expand TTY+rel", expand(system, version, [f("TTY", "=", "SCD"), f("has_ingredient", "=", "161")]))
    for w in ["acetaminophen", "aspirin 81", "insulin glargine", "tablet", "oral solution", "lisinopril 10 mg"]:
        add(f"text {w}", expand(system, version, text=w))
        add(f"text {w} SCD", expand(system, version, [f("TTY", "=", "SCD")], text=w))


def sha256(path):
    import hashlib
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, name, binary, edition, d, startup=300, catalog_id=None):
        self.port = free_port()
        d.mkdir(parents=True, exist_ok=True)
        (d / "manifest.json").write_text(json.dumps({
            "listen": f"127.0.0.1:{self.port}", "session_db": str(d / "sessions.sqlite"), "resources": [],
            "fhirsmith_expansion_order": True,
            "editions": [{"path": str(edition), "id": catalog_id, "sha256": sha256(edition),
                          **({"ordinals_sha256": sha256(str(edition) + ".ordinals")} if Path(str(edition) + ".ordinals").exists() else {})}
                         if catalog_id else str(edition)],
            # stored answers off: every request reads the edition (answers are the same either way)
            "answer_reuse": {k: False for k in ("listed_ordinals", "filter_sets")}},
            indent=2))
        self.log = d / "server.log"
        self.proc = subprocess.Popen([str(binary), "--manifest", str(d / "manifest.json")], cwd=d,
                                     stdout=self.log.open("w"), stderr=subprocess.STDOUT)
        t0 = time.time()
        while True:
            if self.proc.poll() is not None:
                raise SystemExit(f"{name}: server exited: {self.log.read_text()[-2000:]}")
            try:
                c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=2)
                c.request("GET", "/r4/metadata")
                if c.getresponse().status == 200:
                    break
            except OSError:
                pass
            if time.time() - t0 > startup:
                self.stop()
                raise SystemExit(f"{name}: not ready in {startup}s")
            time.sleep(0.2)
        self.ready_seconds = time.time() - t0
        self.conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)

    def send(self, r):
        path = "/r4/" + r["path"]
        if r.get("query"):
            path += "?" + urllib.parse.urlencode(r["query"])
        body = json.dumps(r["body"]).encode() if r.get("body") else None
        headers = {"Content-Type": "application/fhir+json", "Accept": "application/fhir+json"} if body else {"Accept": "application/fhir+json"}
        for attempt in (0, 1):
            try:
                t = time.perf_counter()
                self.conn.request(r["method"], path, body=body, headers=headers)
                resp = self.conn.getresponse()
                data = resp.read()
                return resp.status, data, time.perf_counter() - t
            except (http.client.HTTPException, OSError):
                self.conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
                if attempt:
                    raise

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()


DROP = {"id", "meta", "timestamp", "identifier", "lastUpdated"}


def normalise(v):
    if isinstance(v, str):
        return re.sub(r"127\.0\.0\.1:\d+", "127.0.0.1:PORT", v)
    if isinstance(v, dict):
        return {k: normalise(x) for k, x in v.items() if k not in DROP}
    if isinstance(v, list):
        return [normalise(x) for x in v]
    return v


def first_difference(a, b, path="$"):
    if type(a) is not type(b):
        return path, a, b
    if isinstance(a, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                return f"{path}.{k}", a.get(k, "<absent>"), b.get(k, "<absent>")
            d = first_difference(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return None
    if isinstance(a, list):
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_difference(x, y, f"{path}[{i}]")
            if d:
                return d
        if len(a) != len(b):
            return f"{path}.length", len(a), len(b)
        return None
    return None if a == b else (path, a, b)


def short(v, n=400):
    s = json.dumps(v, ensure_ascii=False)
    return s if len(s) <= n else s[:n] + "..."


def run(args):
    reqs = [json.loads(l) for l in Path(args.requests).read_text().splitlines() if l.strip()]
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    a = Server("a", args.a_server, args.a_file, out / "a", catalog_id=args.a_id)
    b = Server("b", args.b_server, args.b_file, out / "b", catalog_id=args.b_id)
    try:
        rows = []
        for r in reqs:
            sa, da, ta = a.send(r)
            sb, db_, tb = b.send(r)
            try:
                ja, jb = normalise(json.loads(da)), normalise(json.loads(db_))
            except ValueError:
                ja, jb = da.decode(errors="replace"), db_.decode(errors="replace")
            same = sa == sb and ja == jb
            row = {"name": r["name"], "request": r, "status": [sa, sb], "same": same}
            if not same:
                d = first_difference(ja, jb) if sa == sb else ("$status", sa, sb)
                row["first_difference"] = [d[0], short(d[1]), short(d[2])] if d else None
                row["a"], row["b"] = ja, jb
            rows.append(row)
        # warm timings, alternating which side goes first
        for row, r in zip(rows, reqs):
            ta, tb = [], []
            for i in range(args.repeat):
                if i % 2:
                    tb.append(b.send(r)[2] * 1000)
                    ta.append(a.send(r)[2] * 1000)
                else:
                    ta.append(a.send(r)[2] * 1000)
                    tb.append(b.send(r)[2] * 1000)
            row["ms"] = [round(statistics.median(ta), 3), round(statistics.median(tb), 3)]
    finally:
        a.stop()
        b.stop()
    same = sum(r["same"] for r in rows)
    lines = [f"a: {args.a_server} {args.a_file} (ready {a.ready_seconds:.2f} s)",
             f"b: {args.b_server} {args.b_file} (ready {b.ready_seconds:.2f} s)",
             f"{same}/{len(rows)} answers identical; {len(rows) - same} differ",
             f"warm median per request, sum over all requests: {sum(r['ms'][0] for r in rows):.1f} ms -> {sum(r['ms'][1] for r in rows):.1f} ms"]
    for r in rows:
        if not r["same"]:
            lines.append(f"DIFF {r['name']}: status {r['status']} at {r['first_difference']}")
    (out / "report.json").write_text(json.dumps({"rows": rows}, indent=1, ensure_ascii=False))
    (out / "report.txt").write_text("\n".join(lines) + "\n")
    print("\n".join(lines[:4]))
    print(f"{len(rows) - same} differences listed in {out / 'report.txt'}")


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    g = sub.add_parser("requests")
    g.add_argument("--file", required=True)
    g.add_argument("--out", required=True)
    r = sub.add_parser("run")
    r.add_argument("--requests", required=True)
    r.add_argument("--out", required=True)
    for side in ("a", "b"):
        r.add_argument(f"--{side}-server", required=True)
        r.add_argument(f"--{side}-file", required=True)
        r.add_argument(f"--{side}-id", help="the manifest entry's catalog id")
    r.add_argument("--repeat", type=int, default=5)
    args = ap.parse_args()
    if args.cmd == "requests":
        reqs = requests_for(args.file)
        Path(args.out).write_text("".join(json.dumps(x, ensure_ascii=False) + "\n" for x in reqs))
        print(f"{len(reqs)} requests -> {args.out}")
    else:
        run(args)


if __name__ == "__main__":
    main()
