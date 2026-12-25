"""Join the six captures on the ten fixed clinical controls and enforce source truth."""

import argparse, hashlib, json
from pathlib import Path
from urllib.parse import quote
import sqlite3


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", type=Path, required=True)
    ap.add_argument("--database", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    db = sqlite3.connect(
        "file:" + quote(str(a.database.absolute())) + "?mode=ro&immutable=1", uri=True
    )

    def source(query, params):
        return list(db.execute(query, params))

    focus = "371145003"
    attr = "1142135004"
    values = source(
        """SELECT l.group_id, l.value,p.value_kind,p.fhir_type FROM concept_literal l JOIN property_def p USING(property_id)
                           JOIN concept c USING(concept_id) WHERE c.code=? AND p.code=? AND l.active""",
        (focus, attr),
    )
    assert values == [(1, 2.0, "literal", "decimal")], values
    lookup = "SELECT c.code FROM concept a JOIN concept_link e ON e.source_id=a.concept_id JOIN property_def p USING(property_id) JOIN concept c ON c.concept_id=e.target_id WHERE a.code=? AND p.code=? AND e.active"
    concept_edges = {t[0] for t in source(lookup, (focus, attr))}
    object_targets = {t[0] for t in source(lookup, ("10075000", "260686004"))}
    reverse = source(
        """SELECT count(*) FROM concept c JOIN concept_literal l USING(concept_id) JOIN property_def p USING(property_id)
                           WHERE c.code=? AND p.code=? AND l.active AND l.value=2""",
        ("10075000", "260686004"),
    )[0][0]
    ids = source(
        "SELECT concept_id,code,display FROM concept WHERE code IN ('138875005','48176007','14679004') ORDER BY concept_id",
        (),
    )
    expected = {
        "valid-decimal-equal": [focus] if any(v[1] == 2 for v in values) else [],
        "valid-decimal-miss": [focus] if any(v[1] == 3 for v in values) else [],
        "valid-decimal-greater": [focus] if any(v[1] > 1 for v in values) else [],
        "malformed-single": [focus] if "48176007" in concept_edges else [],
        "malformed-multiple": (
            [focus] if concept_edges & {"48176007", "138875005"} else []
        ),
        "malformed-no-collision": [focus] if "14679004" in concept_edges else [],
        "unrelated-concept-literal": ["10075000"] if reverse else [],
        "valid-concept": ["10075000"] if "360270004" in object_targets else [],
        "same-group-wrong-type": [focus] if "48176007" in concept_edges else [],
        "cardinality-wrong-type": [focus] if "48176007" in concept_edges else [],
    }
    rows = {k: {"source_expected": v} for k, v in expected.items()}
    keys = [
        "baseline-matched",
        "candidate-guarded",
        "fix-only",
        "reference-v2",
        "reference-classic",
        "tx-dev",
    ]
    for src in keys:
        records = json.loads((a.data / (src + ".json")).read_text())
        assert set(records) == set(expected)
        for case, r in records.items():
            body = r["body"]
            ex = body["expansion"]
            assert (
                r.get("status", 200) == 200 and r.get("result", "success") == "success"
            )
            codes = [x["code"] for x in ex.get("contains", [])]
            assert ex["total"] == len(codes)
            if src == "tx-dev":
                assert any(
                    p.get("name") == "used-codesystem"
                    and p.get("valueUri")
                    == "http://snomed.info/sct|http://snomed.info/sct/900000000000207008/version/20260701"
                    for p in ex["parameter"]
                )
            rows[case][src] = codes
        mismatches = [case for case, v in rows.items() if v[src] != expected[case]]
        wanted = {
            "reference-v2": [
                "malformed-single",
                "malformed-multiple",
                "same-group-wrong-type",
            ],
            "baseline-matched": ["malformed-single", "malformed-multiple"],
            "candidate-guarded": ["malformed-single", "malformed-multiple"],
        }.get(src, [])
        assert set(mismatches) == set(wanted), (src, mismatches)
    out = dict(
        edition=db.execute("SELECT version FROM code_system WHERE id=1").fetchone()[0],
        literal_rows=values,
        operand_ordinals=ids,
        typed_concept_edges=sorted(concept_edges),
        reference_js_commit="32e35f4d7aac726148d812155359467cd7d6c48b",
        fix_commit="1f34d5c8b14f9439802412ca5350fb7212e82094",
        rule="An expression comparison requires a concept-valued relationship. A concrete numeric comparison uses a #-prefixed number.",
        syntax_spec="https://docs.snomed.org/snomed-ct-specifications/snomed-ct-expression-constraint-language/design/5-syntax-specification",
        results=rows,
    )
    a.out.write_text(json.dumps(out, indent=2) + "\n")


if __name__ == "__main__":
    main()
