"""Exercise finite and unrestricted R4 expansion paths in the clinical replay profile."""
import argparse
import json
from pathlib import Path
import sqlite3
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", help="FHIR R4 endpoint")
    parser.add_argument("--cpt-catalog", type=Path, help="Verify CPT wire pages against this native SQLite source")
    args = parser.parse_args()
    uri = "urn:ietf:rfc:3986"
    mime = "urn:ietf:bcp:13"
    lang = "urn:ietf:bcp:47"
    ucum = "http://unitsofmeasure.org"
    icf = "http://hl7.org/fhir/sid/icf"
    cpt = "http://www.ama-assn.org/go/cpt"
    sct = "http://snomed.info/sct"

    def expand(clause, offset, count, dependency=None):
        vs = {"resourceType": "ValueSet", "compose": {"include": [clause]}}
        body = {"resourceType": "Parameters", "parameter": [
            {"name": "valueSet", "resource": vs},
            {"name": "offset", "valueInteger": offset},
            {"name": "count", "valueInteger": count},
            {"name": "excludeNested", "valueBoolean": True}]}
        if dependency is not None:
            body["parameter"].append({"name":"tx-resource", "resource":dependency})
        req = Request(args.base.rstrip("/") + "/ValueSet/$expand",
                      json.dumps(body).encode(), {"Content-Type": "application/fhir+json"})
        try:
            with urlopen(req, timeout=45) as res:
                return res.status, json.load(res)
        except HTTPError as error:
            return error.code, json.load(error)

    def page(clause, offset, count, dependency=None):
        status, response = expand(clause, offset, count, dependency)
        assert status == 200, (clause, status, response)
        value = response["expansion"]
        return ([r["code"] for r in value.get("contains", [])], value.get("total"),
                any(e["url"].endswith("/valueset-unclosed") and e["valueBoolean"]
                    for e in value.get("extension", [])), response)

    finite = {uri: ["urn:example:first", "https://example.org/second"],
              mime: ["text/plain", "application/x-example; charset=utf-8"],
              lang: ["en-US", "de-CH"], ucum: ["mg", "kg"],
              icf: ["b110", "b110.2"], cpt: ["99202", "99202:25"],
              sct: ["404684003", "22298006"]}
    for system, codes in finite.items():
        clause = {"system": system, "concept": [{"code": c} for c in codes]}
        for offset, count, wanted in [(0, 0, []), (0, 2, codes), (1, 1, codes[1:]), (2, 1, [])]:
            rows, total, unclosed, _ = page(clause, offset, count)
            assert (rows, total, unclosed) == (wanted, 2, False), (system, offset, rows, total, unclosed)
        print("finite", system, "count 0, first, second and past-end pages")

    def equality(key, value):
        return {"property": key, "op": "=", "value": value}

    listed = {"resourceType":"ValueSet", "url":"urn:example:finite-media", "status":"active",
              "compose":{"include":[{"system":mime,"concept":[{"code":"text/plain"},
                   {"code":"text/html"}, {"code":"application/json"}]}]}}
    intersect = {"system":mime, "valueSet":[listed["url"]], "filter":[equality("base","text")]}
    assert page(intersect,1,1,listed)[:3] == (["text/html"],2,False)
    print("import intersection", mime, "base=text, finite import, offset 1, total 2")
    for clause in [{"system": uri}, {"system": mime}, {"system": mime, "filter": [equality("base", "text")]},
                   {"system": mime, "filter": [equality("registered", "false")]},
                   {"system": lang, "filter": [equality("script", "Latn")]}]:
        for offset, count in [(0, 0), (0, 2), (5, 2)]:
            status, response = expand(clause, offset, count)
            assert status == 422 and response["resourceType"] == "OperationOutcome", (clause, status)
            issue = response["issue"][0]
            assert issue["code"] == "not-supported" and any(e.get("valueString") == "CODESYSTEM_NOT_ENUMERABLE" for e in issue["extension"]), issue
        print("unbounded", clause, "422 CODESYSTEM_NOT_ENUMERABLE")

    for clause in [{"system": ucum}, {"system": lang}, {"system": icf}, {"system": sct},
                   {"system": cpt}, {"system": mime, "filter": [equality("registered", "true")]},
                   {"system": lang, "filter": [equality("language", "en")]}]:
        rows, total, unclosed, _ = page(clause, 0, 12)
        assert len(rows) == 12, clause
        assert page(clause, 5, 4)[:3] == (rows[5:9], total, unclosed), clause
        assert page(clause, 0, 0)[0] == [], clause
        print("enumerable", clause, "total", total, "open", unclosed, "verified offset 5")
    first, total, _, _ = page({"system": cpt}, 0, 1100)
    assert len(first) == len(set(first)) == 1100
    if args.cpt_catalog:
        with sqlite3.connect(args.cpt_catalog.resolve().as_uri() + "?mode=ro", uri=True) as db:
            # FHIRsmith's CPT database, or its tx-terminology/1 conversion
            legacy = db.execute("SELECT count(*) FROM sqlite_master WHERE name='Concepts'").fetchone() == (1,)
            source = [code for code, in db.execute(
                "SELECT code FROM Concepts ORDER BY rowid" if legacy else "SELECT code FROM concept ORDER BY id")]
        assert len(source) == total and first == source[:1100]
    for offset, count in [(0, 0), (950, 100), (1000, 2), (5000, 1),
                          (total - 1, 2), (total, 1), (12000, 2)]:
        rows, page_total, is_open, vs = page({"system": cpt}, offset, count)
        issues = [i for o in vs.get("contained", []) for i in o.get("issue", [])]
        warning = any(e.get("valueString") == "VALUESET_EXPANSION_CODESYSTEM_LIMITED"
                      for i in issues for e in i.get("extension", []))
        assert (len(rows), page_total, is_open, warning) == (
            min(count, max(0, total - offset)), 11064, True, False)
        if args.cpt_catalog:
            assert rows == source[offset:offset + count]
        if offset + count <= len(first):
            assert rows == first[offset:offset + count]
        print("CPT page", offset, count, len(rows), total)


if __name__ == "__main__":
    main()
