#!/usr/bin/env python3
"""Bind R5 official failures to case-specific controls from the frozen QA run."""
import argparse
from collections import Counter
import gzip
import hashlib
import json
from pathlib import Path
import re
import sqlite3


def load(path):
    return json.loads(path.read_text())


def digest(data):
    return hashlib.sha256(data).hexdigest()


def report(path):
    counts = Counter()
    rows = {}
    for entry in load(path)["test"]:
        name = entry["name"]
        counts[name] += 1
        rows[name, counts[name]] = entry["action"][0]["operation"]
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--tests", type=Path, default=Path.home() / ".fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package/tests")
    args = parser.parse_args()
    root = args.run
    broad = report(root / "r5/report.json")
    aligned = report(root / "named-r5/report.json")
    log = (root / "r5/runner.log").read_text()
    fixtures = {(s["name"], test["name"]):test for s in load(args.tests/"test-cases.json")["suites"] for test in s["tests"]}
    cpt = {}
    with gzip.open(root / "wire.jsonl.gz", "rt") as capture:
        for line in capture:
            record = json.loads(line)
            if record["path"] != "/r5/ValueSet/$expand":
                continue
            exp = (record["response"] or {}).get("expansion", {})
            if any("ama-assn.org" in p.get("valueUri", "") for p in exp.get("parameter", [])):
                count = next((p.get("valueInteger") for p in record["request"]["parameter"] if p["name"] == "count"), None)
                cpt[count] = record
    raw = cpt[1100]["response"]
    assert len(raw["expansion"]["contains"]) == 1000 and raw["expansion"]["total"] == 11064
    links = [e["valueReference"]["reference"] for e in raw["expansion"]["extension"] if e["url"].endswith("/expansion-issue")]
    outcome = next(r for r in raw["contained"] if "#" + r["id"] in links)
    assert any(e.get("valueString") == "VALUESET_EXPANSION_CODESYSTEM_LIMITED" for i in outcome["issue"] for e in i.get("extension", []))
    compared = load(root / "r5/actual/bugs/expand-cpt-1000-response.json")
    assert not any(e["url"].endswith("/expansion-issue") for e in compared["expansion"]["extension"])
    clinical = next(e for e in load(root/"manifest.json")["editions"] if "cpt-" in e.get("path","").lower())
    with sqlite3.connect(Path(clinical["path"]).as_uri() + "?mode=ro", uri=True) as db:
        source_codes = [code for code, in db.execute("select code from Concepts order by rowid limit 100")]
    expected = load(root/"r5/expected/bugs/expand-cpt-100-response.json")["expansion"]["contains"]
    assert source_codes == [r["code"] for r in cpt[100]["response"]["expansion"]["contains"]]
    assert source_codes[:96] == [r["code"] for r in expected[:96]] and source_codes[96] != expected[96]["code"]
    cases=[]
    for (name, occurrence), op in broad.items():
        if op["result"] not in {"error", "fail"}:
            continue
        fixture = fixtures[tuple(name.split("/",1))]
        diag = op.get("message","")
        aligned_outcome = aligned.get((name,occurrence),{}).get("result")
        if op["result"] == "error":
            assert fixture["http-code"] == "200|4xx" and {"response:200","response:4xx"} <= fixture.keys()
            if not diag:
                match = re.search(r"Tested "+re.escape(name.split("/")[-1])+r":[^\n]+Exception: null\s+null\s+java\.lang\.NullPointerException",log)
                assert match, name
                diag = match[0]
            cause = "runner-alternative-response"
            detail = "Java failed while loading the two allowed HTTP response branches. The invocation recorded an error."
        elif aligned_outcome == "pass":
            assert "snomed" in name.lower() or name.startswith("bugs/sct-")
            cause = "snomed-default-release"
            detail = "Same binary and fixture passed with International SNOMED 20260701 as the clinical default; the broad profile selects 20250201."
        elif name == "bugs/cpt-1000":
            cause = "runner-extension-removal"
            detail = "The actual R5 HTTP response contains the expansion-issue reference and its VALUESET_EXPANSION_CODESYSTEM_LIMITED warning. The Java comparison input removed the extension."
        elif name == "bugs/cpt-100":
            cause = "source-order"
            detail = "The raw 100-code page matches the licensed 2023 source's first 100 rows in provider order. The published fixture selects different codes from index 96 onward."
        elif name == "tx.fhir.org/hgvs-expand-all":
            assert "UNKNOWN_CODESYSTEM_EXP" in diag
            cause = "provider-unavailable"
            detail = "The fixture expects a recognized but non-enumerable HGVS provider. The installation has no HGVS provider and reports the missing code system."
        elif name == "bugs/sct-ver":
            assert "Valid versions:" in diag
            cause = "version-inventory"
            detail = "The unknown-version issue lists the installed clinical edition inventory, which differs from the named fixture on both default settings."
        elif name == "UCUM/expand-ucum-canonical":
            assert 'Expected:"68"' in diag and 'Actual  :"38"' in diag
            cause = "r5-common-units"
            detail = "The pinned worker and Rust both return 38 ordered mass units from R5 common-units. The published fixture expects 68."
        else:
            raise ValueError(f"No controlled cause for {name}: {diag}")
        cases.append({"name":name,"occurrence":occurrence,"result":op["result"],"diagnostic_sha256":digest(diag.encode()),"fixture_sha256":digest(json.dumps(fixture,sort_keys=True,separators=(",",":")).encode()),"aligned_result":aligned_outcome,"cause":cause,"explanation":detail})
    assert Counter(c["result"] for c in cases) == {"fail":27,"error":13}
    artifact={"release":"r5","run":root.name,"binary_sha256":(root/"binary.sha256").read_text().split()[0],"test_manifest_sha256":digest((args.tests/"test-cases.json").read_bytes()),"cause_counts":dict(Counter(c["cause"] for c in cases)),"raw_cpt_1000_response_sha256":cpt[1100]["response_sha256"],"cases":cases}
    args.out.write_text(json.dumps(artifact,indent=2)+"\n")


if __name__ == "__main__":
    main()
