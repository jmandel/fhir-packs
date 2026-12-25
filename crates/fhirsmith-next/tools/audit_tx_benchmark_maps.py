"""Compare the published CM01 and CM02 requests to native associations and package maps."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import sqlite3
from urllib.error import HTTPError
from urllib.parse import urlencode, urlsplit
from urllib.request import urlopen

SCT = "http://snomed.info/sct"
REFSET = "900000000000526001"


def associations(path):
    with sqlite3.connect(path.resolve().as_uri() + "?mode=ro&immutable=1", uri=True) as db:
        # the refset is a record relation; its targetComponentId is record.target_id
        rows = db.execute(
            """
            SELECT s.code, t.code FROM record m
            JOIN concept s ON s.id=m.subject_id JOIN concept t ON t.id=m.target_id
            WHERE m.relation_id=(SELECT p.id FROM property p JOIN code_system c USING (cs_id)
                                 WHERE c.served=1 AND p.code=? AND p.shape='record')
        """,
            (REFSET,),
        )
        mapping = defaultdict(set)
        for source, target in rows:
            mapping[source].add((SCT, target, "equivalent"))
    return mapping


def package_maps(inputs, required):
    maps = {}
    for pkg in inputs:
        p = Path(pkg)
        package = p / "package" if (p / "package").is_dir() else p
        for file in package.glob("ConceptMap-*.json"):
            resource = json.loads(file.read_text())
            url = resource.get("url")
            if url not in required:
                continue
            if url in maps:
                raise ValueError(f"Ambiguous source for {url}")
            out = defaultdict(set)
            for g in resource.get("group", []):
                for e in g.get("element", []):
                    values = out[(g.get("source"), g.get("target"), e.get("code"))]
                    for t in e.get("target", []):
                        equivalence = t.get("equivalence")
                        if t.get("code") and equivalence not in (
                            "disjoint",
                            "unmatched",
                        ):
                            values.add((g.get("target"), t["code"], equivalence))
            maps[url] = out
    assert set(maps) == required
    return maps


def read_result(base, query):
    try:
        response = urlopen(
            base + "/ConceptMap/$translate?" + urlencode(query), timeout=25
        )
    except HTTPError as error:
        response = error
    with response:
        body = json.load(response)
        params = body.get("parameter", [])
        decision = next(
            (p.get("valueBoolean") for p in params if p["name"] == "result"), None
        )
        targets = []
        for p in params:
            if p["name"] != "match":
                continue
            parts = {part["name"]: part for part in p.get("part", [])}
            code = parts.get("concept", {}).get("valueCoding")
            if code is not None:
                targets.append(
                    (
                        code.get("system"),
                        code.get("code"),
                        parts.get("equivalence", {}).get("valueCode"),
                    )
                )
        return response.status, decision, sorted(targets), body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("pools", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--base", default="http://127.0.0.1:19888/r4")
    a = parser.parse_args()
    if urlsplit(a.base).hostname not in ("127.0.0.1", "::1", "localhost"):
        parser.error("This clinical content audit requires a loopback endpoint")
    cfg = json.loads(a.manifest.read_text())
    pg = lambda f: json.loads((a.pools / f).read_text())
    native = pg("snomed-replacedby.json")
    generic = pg("cm-packages.json")
    path = next(
        Path(e["path"]) for e in cfg["editions"] if "sct-intl-20260701" in e["path"]
    )
    assoc = associations(path)
    authored = package_maps(cfg["resources"], {q["url"] for q in generic})
    known_query = dict(
        url=SCT + "?fhir_cm=" + REFSET, system=SCT, code="225983005", target=SCT
    )
    st, decision, targets, _ = read_result(a.base, known_query)
    known_expected = sorted(assoc["225983005"])
    assert known_expected == [(SCT, "441207001", "equivalent")]
    results = {
        "known_snomed": {
            "query": known_query,
            "expected": known_expected,
            "returned": targets,
            "correct": st == 200 and decision and targets == known_expected,
        }
    }
    audit = []
    for case, pool in [("CM01", native), ("CM02", generic)]:
        counts = Counter()
        for i, q in enumerate(pool):
            if case == "CM01":
                expected = assoc[q["code"]]
                req = dict(url=q["url"], system=SCT, code=q["code"], target=SCT)
            else:
                key = q["system"], q["target"], q["code"]
                assert key in authored[q["url"]], (q, key)
                expected = authored[q["url"]][key]
                req = q
            status, decision, got, raw = read_result(a.base, req)
            correct = (
                status == 200 and decision is bool(expected) and got == sorted(expected)
            )
            counts.update(
                {
                    "queries": 1,
                    "expected_positive": bool(expected),
                    "expected_negative": not expected,
                    "correct_decision_and_targets": correct,
                    "positive_assertion_fail": decision is not True,
                    "returned_coded_matches": len(got),
                    "expected_coded_matches": len(expected),
                }
            )
            audit.append(
                dict(
                    case=case,
                    i=i,
                    query=req,
                    expected=sorted(expected),
                    status=status,
                    returned=got,
                    decision=decision,
                    correct=correct,
                    **({"unexpected_response": raw} if not correct else {}),
                )
            )
        results[case] = dict(counts)
    a.out.mkdir(parents=True, exist_ok=True)
    (a.out / "map-audit.jsonl").write_text("".join(json.dumps(r) + "\n" for r in audit))
    (a.out / "map-audit-summary.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
