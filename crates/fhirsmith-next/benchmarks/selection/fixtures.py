"""Generate replayable inline R4 expansion requests from a pinned LOINC sqlite-v2 edition."""
import argparse
import json
import sqlite3
from pathlib import Path

SCT = "http://snomed.info/sct"
LOINC = "http://loinc.org"


def requests(db, sct_version, loinc_version, timing=False, sentinels=False):
    def clause(system, **kwargs):
        version = sct_version if system == SCT else loinc_version
        return {"system": system, "version": version, **kwargs}

    def filtering(prop, op, value):
        return {"property": prop, "op": op, "value": value}

    def hierarchy(code):
        return clause(SCT, filter=[filtering("concept", "is-a", code)])

    def ecl(expr):
        return clause(SCT, filter=[filtering("constraint", "=", expr)])

    findings = hierarchy("404684003")
    disease = hierarchy("64572001")
    chemistry = clause(LOINC, filter=[filtering("CLASS", "=", "CHEM")])
    concepts = [{"code": r[0]} for r in db.execute(
        "SELECT code FROM concept WHERE active=1 AND code GLOB '[0-9]*-*' ORDER BY concept_id LIMIT 30000"
    )]
    assert len(concepts) == 30000
    cases = [
        ("list-30-common", "in", "en", [clause(LOINC, concept=concepts[:30])], []),
        ("list-30000", "potassium chloride", "en", [clause(LOINC, concept=concepts)], []),
        ("list-30000-nonempty", "potassium", "en", [clause(LOINC, concept=concepts)], []),
        ("hierarchy-rare", "lissencephaly", "en", [disease], []),
        ("hierarchy-common", "pressure", "en-US", [findings], []),
        ("hierarchy-code", "7321", "en", [hierarchy("73211009")], []),
        ("hierarchy-multiword", "open reduction", "en-GB", [hierarchy("71388002")], []),
        ("hierarchy-language", "pulmonary", "fr", [findings], []),
        ("ecl-minus", "cardiomyopathy", "en", [ecl("<< 404684003 MINUS << 73211009")], []),
        ("ecl-attribute", "brain injury", "en", [ecl("<< 404684003 : 363698007 = 12738006")], []),
        ("two-systems", "calcium", "en", [chemistry, disease], []),
        ("exclude", "diabetic neuropathy", "en", [findings], [hierarchy("73211009")]),
    ]
    if sentinels:
        cases = [
            ("ecl-two-hop", "body temp", "en", [ecl("(58491000087106) . 363702006 . 363714003")], []),
            ("ecl-same-description", "diabetes", "en",
             [ecl('<< 73211009 {{ D term = "diabetes", language = en, typeId = 900000000000013009 }}')], []),
            ("ecl-unknown", "temperature", "en", [ecl("<< 999999999999999999")], []),
            ("hierarchy-unknown", "temperature", "en", [hierarchy("999999999999999999")], []),
        ]
    if timing:
        # Real, distinct terms per shape. Each engine receives the same bytes once.
        terms = {
            "list-30-common": "serum plasma antibody igg level blood fluid urine culture assay mass arb sample specimen measurement csf by of and titer".split(),
            "list-30000-nonempty": "glucose sodium bilirubin calcitriol albumin estradiol troponin ferritin creatinine iron copper bromide magnesium ammonia dexamethasone fibrinogen insulin myoglobin prolactin phosphate".split(),
            "hierarchy-rare": "achondroplasia acromegaly amyloidosis brucellosis candidiasis dracunculiasis eosinophilia fibrosarcoma galactosemia histoplasmosis ichthyosis keratopathy leishmaniasis mastocytosis nocardiosis onychomycosis polycythemia rhabdomyolysis sarcoidosis thrombocytopenia".split(),
            "ecl-minus": "aneurysm arteritis ataxia bradycardia bronchitis bursitis cataract cellulitis cirrhosis colitis dermatitis dysphagia embolism endocarditis emphysema encephalitis hepatitis myelopathy otitis spondylosis".split(),
            "two-systems": "acid cortisol nickel creatine hemoglobin selenium lead cobalt chromium potassium aldosterone zinc iodine cyanide respiration urea protein mercury folate oxygen".split(),
            "exclude": "nephropathy retinopathy vasculitis edema bleeding ulcer infarction asthma angina hypoxia apnea abscess arthritis synovitis meningitis phlebitis stenosis glaucoma papilloma malformation".split(),
        }
        assert len({word for words in terms.values() for word in words}) == 120
        cases = [(f"{label}--{index:02}", word, lang, includes, excludes)
                 for label, _, lang, includes, excludes in cases if label in terms
                 for index, word in enumerate(terms[label])]
    for label, term, lang, includes, excludes in cases:
        compose = {"include": includes}
        if excludes:
            compose["exclude"] = excludes
        vs = {"resourceType": "ValueSet", "status": "active", "compose": compose}
        yield label, {"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":vs},
            {"name":"filter","valueString":term},
            {"name":"displayLanguage","valueCode":lang},
            {"name":"excludeNested","valueBoolean":True},
        ]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("edition", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--sct-version", required=True)
    parser.add_argument("--loinc-version", default="2.82")
    parser.add_argument("--timing", action="store_true", help="20 distinct terms per selection family")
    parser.add_argument("--sentinels", action="store_true", help="ECL fallback and invalid hierarchy controls")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with sqlite3.connect(args.edition.resolve().as_uri() + "?mode=ro", uri=True) as db:
        for label, body in requests(db, args.sct_version, args.loinc_version, args.timing, args.sentinels):
            (args.out / (label + ".json")).write_text(json.dumps(body, separators=(",", ":")))


if __name__ == "__main__":
    main()
