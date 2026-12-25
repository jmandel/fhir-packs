"""Compare every returned ordered member, total, offset and HTTP status, retaining field-level differences."""
import argparse
from collections import Counter
import json
import sqlite3
from pathlib import Path


def adjudicated_dialect(db, fixture, reference, candidate):
    if candidate.get("system") != "http://snomed.info/sct":
        return False
    if {k: v for k, v in reference.items() if k != "display"} != {
        k: v for k, v in candidate.items() if k != "display"
    }:
        return False
    language = next((p.get("valueCode") for p in fixture["parameter"] if p["name"] == "displayLanguage"), None)
    if language not in ("en", "en-US", "en-GB"):
        return False
    row = db.execute("SELECT concept_id,display FROM concept WHERE code=?", (candidate["code"],)).fetchone()
    if not row:
        return False
    concept, want = row
    preferred = dict(db.execute(
        """SELECT r.code, d.term FROM designation d JOIN designation_use u USING(use_id)
           JOIN designation_acceptability a USING(designation_id) JOIN concept r ON r.concept_id=a.refset_id
           JOIN concept p ON p.concept_id=a.acceptability_id
           WHERE d.concept_id=? AND d.active=1 AND u.code='900000000000013009'
           AND p.code='900000000000548007' AND r.code IN ('900000000000508004','900000000000509007')
           ORDER BY d.designation_id DESC""", (concept,)
    ))
    if language != "en":
        want = preferred.get("900000000000508004" if language == "en-GB" else "900000000000509007", want)
    return candidate.get("display") == want and reference.get("display") in preferred.values()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--full-window-only", action="store_true", help="compare only offset=0,count=1000 windows")
    parser.add_argument("--sct-db", type=Path, help="pinned native source for the adjudicated SNOMED dialect rule")
    parser.add_argument("--fixtures", type=Path, help="request directory defining the requested language")
    args = parser.parse_args()
    if bool(args.sct_db) != bool(args.fixtures):
        parser.error("--sct-db and --fixtures must be given together")
    db = sqlite3.connect(args.sct_db.resolve().as_uri() + "?mode=ro", uri=True) if args.sct_db else None

    def load(arm):
        return {(r["fixture"], r["offset"], r["count"]): r
                for r in map(json.loads, (arm / "capture.jsonl").read_text().splitlines())
                if not args.full_window_only or (r["offset"], r["count"]) == (0, 1000)}

    reference, candidate = load(args.reference), load(args.candidate)
    if reference.keys() != candidate.keys():
        raise ValueError("Each engine must have answered every requested window")
    verdicts = Counter()
    for key in sorted(reference):
        fixture, offset, count = key
        ref, cand = reference[key], candidate[key]
        path = Path("answers") / f"{fixture}-o{offset}-c{count}.json"
        a, b = (json.loads((arm / path).read_bytes()) for arm in (args.reference, args.candidate))
        if ref["request_sha256"] != cand["request_sha256"]:
            raise ValueError(f"Different requests for {key}")
        ea, eb = a.get("expansion", {}), b.get("expansion", {})
        rows_a, rows_b = ea.get("contains", []), eb.get("contains", [])
        comparable = (ref["http"] == cand["http"] and a.get("resourceType") == b.get("resourceType")
                      and ea.get("total") == eb.get("total") and ea.get("offset") == eb.get("offset")
                      and a.get("issue") == b.get("issue"))
        def ids(rows):
            return [(row.get("system"), row.get("version"), row.get("code")) for row in rows]
        if comparable and ids(rows_a) == ids(rows_b):
            verdicts["ordered_ids_total_offset_status"] += 1
            if rows_a == rows_b:
                verdicts["complete_contains"] += 1
            for ra, rb in zip(rows_a, rows_b):
                if ra != rb:
                    accepted = db is not None and adjudicated_dialect(
                        db, json.loads((args.fixtures / (fixture + ".json")).read_bytes()), ra, rb)
                    verdict = "verified_dialect_rows" if accepted else "unresolved_fields"
                    verdicts[verdict] += 1
                    print(json.dumps(dict(window=key, verdict=verdict, id=rb.get("code"), reference=ra, candidate=rb)))
        else:
            verdicts["answer_differences"] += 1
            print(json.dumps(dict(window=key, reference=[ref["http"], ea.get("total"), ids(rows_a)],
                                  candidate=[cand["http"], eb.get("total"), ids(rows_b)])))
    print(json.dumps(dict(windows=len(reference), **verdicts), sort_keys=True))
    if db is not None:
        db.close()
    if verdicts["answer_differences"] or verdicts["unresolved_fields"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
