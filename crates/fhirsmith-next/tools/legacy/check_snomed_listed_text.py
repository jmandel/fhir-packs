"""Check listed versus whole-system SNOMED expansion against fixed July 2026 release facts."""
import argparse
import http.client
import json
from pathlib import Path

from architecture_fixtures import server


SYSTEM = "http://snomed.info/sct"
VERSION = SYSTEM + "/900000000000207008/version/20260701"
URL = "http://example.org/ValueSet/ex04-snomed"
ACTIVE = "27716002"  # Lactococcus garvieae. "Enterococcus seriolicida" is a nonpreferred synonym.
RETIRED = "111431001"  # Its preferred English description includes "pregnancy".
ACTIVE_DISPLAY = "Lactococcus garvieae"
RETIRED_DISPLAY = "Legal termination of pregnancy complicated by damage to pelvic organ and/or tissues"


def value_set(shape):
    clause = {"system": SYSTEM, "version": VERSION}
    if shape != "whole":
        clause["concept"] = [{"code": RETIRED}, {"code": ACTIVE}]
    if shape == "dialects":
        clause["concept"] = [{"code": "159615003"}, {"code": "40491004"}]
    if shape == "annotated":
        clause["concept"][1]["designation"] = [
            {"language": "en", "value": "Historical enterococcus label"},
            {"language": "fr", "value": "Croissant"},
        ]
    return {"resourceType": "ValueSet", "id": shape, "url": URL + "-" + shape,
            "status": "active", "compose": {"include": [clause]}}


# Each answer includes the exact requested page and total, except the whole-system
# control, whose sole assertion is the presence of the appropriate code and display.
ROW_A = (ACTIVE, ACTIVE_DISPLAY)
ROW_R = (RETIRED, RETIRED_DISPLAY)
CASES = [
    ("whole", "Enterococcus seriolicida", 20, 0, None, None, [ROW_A]),
    ("plain", "enterococcus", 2, 0, None, 0, []),
    ("plain", "lactococcus organism", 2, 0, None, 1, [ROW_A]),  # FSN, absent from default display
    ("plain", "27716", 2, 0, None, 1, [ROW_A]),
    ("plain", "pregnancy", 2, 0, None, 1, [ROW_R]),
    ("plain", "pregnancy", 2, 0, False, 1, [ROW_R]),
    ("plain", "pregnancy", 2, 0, True, 0, []),
    ("plain", "pregnancy", 0, 0, None, 1, []),
    ("plain", "pregnancy", 2, 1, None, 1, []),
    # The first preferred English synonym in release order wins, even if a later one
    # is preferred in the default dialect. The primary display is independently searchable.
    ("dialects", "petrol", 2, 0, None, 1, [("159615003", "Gas station attendant")]),
    ("dialects", "gas", 2, 0, None, 1, [("159615003", "Gas station attendant")]),
    ("dialects", "estate agent", 2, 0, None, 0, []),
    ("annotated", "enterococcus", 2, 0, None, 1, [ROW_A]),
    ("annotated", "croissant", 2, 0, None, 0, []),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--edition", type=Path, required=True, help="Native SNOMED International July 2026 SQLite database")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    catalog = out / "sets.json"
    catalog.write_text(json.dumps({"resourceType": "Bundle", "type": "collection", "entry": [
        {"resource": value_set(shape)} for shape in ("plain", "annotated", "dialects", "whole")
    ]}))
    config = out / "editions.json"
    config.write_text(json.dumps({"resources": [str(catalog)], "r5_resources": [str(catalog)],
                                  "editions": [str(args.edition.absolute())]}))
    outcomes = []
    with server(args.binary.resolve(), config, out) as port:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        for release in ("r4", "r5"):
            for mode in ("installed", "inline"):
                for shape, text, count, offset, active, total, expected in CASES:
                    vs = value_set(shape)
                    selector = ({"name": "valueSet", "resource": vs} if mode == "inline"
                                else {"name": "url", "valueUri": vs["url"]})
                    params = [selector, {"name": "filter", "valueString": text},
                              {"name": "count", "valueInteger": count}, {"name": "offset", "valueInteger": offset}]
                    if active is not None:
                        params.append({"name": "activeOnly", "valueBoolean": active})
                    conn.request("POST", f"/{release}/ValueSet/$expand", json.dumps({
                        "resourceType": "Parameters", "parameter": params}), {"Content-Type": "application/fhir+json"})
                    response = conn.getresponse()
                    body = json.load(response)
                    expansion = body.get("expansion", {})
                    actual = [(r.get("code"), r.get("display")) for r in expansion.get("contains", [])]
                    same = ((expansion.get("total") == total and actual == expected) if total is not None
                            else all(row in actual for row in expected))
                    result = {"release": release, "mode": mode, "shape": shape, "filter": text,
                              "count": count, "offset": offset, "activeOnly": active, "ok": response.status == 200 and same}
                    if not result["ok"]:
                        result.update(expected=expected, expectedTotal=total, body=body)
                    outcomes.append(result)
        conn.close()
    (out / "checks.json").write_text(json.dumps(outcomes, ensure_ascii=False, indent=2) + "\n")
    passed = sum(r["ok"] for r in outcomes)
    print(f"{passed}/{len(outcomes)} SNOMED listed/whole expansion checks passed")
    return int(passed != len(outcomes))


if __name__ == "__main__":
    raise SystemExit(main())
