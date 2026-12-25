//! Seed-driven combinatorial "Validator-Envelope Cross-Product" mutator
//! (`validator_envelope_deep`, short alias `venv`).
//!
//! Deliberately synthesizes nasty real-world HL7 FHIR Validator request envelopes across
//! **R3 (`/r3`), R4 (`/r4`), and R5 (`/r5`)** in both **JSON** and **XML** by crossing
//! four orthogonal failure-inducing axes:
//!
//! 1. **Multi-level Grouping ValueSet Trees**:
//!    2- and 3-level `compose.include[].valueSet` hierarchies (3–8 interdependent ValueSets
//!    passed via `tx-resource`), mixing explicit child `system` + `version`, unversioned
//!    parents, union vs intersection (`compose.include[].valueSet` array), and `compose.exclude`.
//! 2. **Global Validator Envelope Parameters**:
//!    Conflicting, matching, AND unrelated `system-version`, `check-system-version`,
//!    `force-system-version`, `default-to-latest-version`, `lenient-display-validation`,
//!    `activeOnly`, `inferSystem`, `displayLanguage` (`en`, `en-US`, `fr-LU`, `nl-NL`,
//!    `de-DE`, `es`), `mode=lenient-display-validation`, and `Accept-Language`.
//! 3. **Multi-Coding `CodeableConcept` Cross-Products**:
//!    Valid member coding A paired with coding B/C from an unrelated system NOT in VS,
//!    a different version of the same system, an unknown CodeSystem, a missing `code`,
//!    an inactive code, or a wrong/retired display, plus `text`, across order permutations.
//! 4. **Double-Fault & Triple-Fault Combinations**:
//!    - Unknown CodeSystem × missing `code` (`CodeSystem/$validate-code` & `ValueSet/$validate-code`)
//!    - Unknown CodeSystem version × missing `code` / valid `code` / inactive `code`
//!    - Non-member code × inactive synonym display / wrong display / non-English `displayLanguage`
//!    - Version-mismatched edition-specific codes (SNOMED US/UK/NL-only under `system-version: Intl`,
//!      LOINC 2.82 vs 2.83, inline CS v1 vs v2) × whole-system vs enumerated vs filtered vs grouping VS
//!    - Untagged VS `compose.include.concept.display` × non-English `displayLanguage`
//!    - Cross-coding `ConceptMap` checks on multi-coding `CodeableConcept` with versioned `system|version`
//!    - `$batch-validate-code` mixing these envelopes in one batch + `$expand` on the same grouping ValueSets

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};
#[cfg(test)]
use crate::xml_cmp::release_from_str;

use super::{
    ADMIN_GENDER, BCP47, LOINC, RXNORM, SCT, case_raw, is_r3, is_r5, p_bool, p_canon_rel, p_cc,
    p_code, p_coding, p_int, p_res, p_uri, params, pick, rand_tok, serialize_xml,
};

pub const FAM: &str = "validator_envelope_deep";
pub const ALIAS: &str = "venv";

const FHIR_XML: &str = "application/fhir+xml";
const EXT_STANDARDS_STATUS: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status";

// Real SNOMED edition URIs present in the 16-edition aligned 3-way matrix
const SCT_INTL_2026: &str = "http://snomed.info/sct/900000000000207008/version/20260701";
const SCT_INTL_2025: &str = "http://snomed.info/sct/900000000000207008/version/20250201";
const SCT_INTL_ED: &str = "http://snomed.info/sct/900000000000207008";
const SCT_US_2025: &str = "http://snomed.info/sct/731000124108/version/20250901";
const SCT_US_ED: &str = "http://snomed.info/sct/731000124108";
const SCT_UK_2026: &str = "http://snomed.info/sct/83821000000107/version/20261021";
const SCT_UK_ED: &str = "http://snomed.info/sct/83821000000107";
const SCT_NL_2026: &str = "http://snomed.info/sct/11000146104/version/20260930";
const SCT_NL_ED: &str = "http://snomed.info/sct/11000146104";

// Verified national-edition-only SNOMED active codes (absent from Intl 20260701)
const SCT_US_ONLY: &[(&str, &str)] = &[
    ("453231000124104", "Primary care provider"),
    ("651501000124106", "Pediatric emergency medicine physician"),
    ("440051000124108", "Medical examiner"),
    ("457141000124107", "Locum attending physician"),
];

const SCT_UK_ONLY: &[(&str, &str)] = &[
    ("388791000000109", "Co-operative general practitioner"),
    ("1052581000000109", "Health visitor"),
    ("1730591000000109", "Phlebotomist"),
    (
        "1091711000000107",
        "General practitioner with special interest",
    ),
];

const SCT_NL_ONLY: &[(&str, &str)] = &[
    (
        "161000146107",
        "Family medicine specialist at after hours clinic",
    ),
    ("143291000146105", "Dispensing general practitioner"),
    ("171000146101", "Medical doctor in nursing home"),
    ("181000146104", "Medical doctor in hospital"),
];

// Core Intl SNOMED codes with well-known FSN, PT, and Dutch NL synonyms
const SCT_SHARED: &[(&str, &str, &str, &str)] = &[
    // (code, PT, FSN, NL preferred/synonym)
    ("195967001", "Asthma", "Asthma (disorder)", "astma"),
    (
        "22298006",
        "Myocardial infarction",
        "Myocardial infarction (disorder)",
        "myocardinfarct",
    ),
    (
        "233604007",
        "Pneumonia",
        "Pneumonia (disorder)",
        "pneumonie",
    ),
    (
        "73211009",
        "Diabetes mellitus",
        "Diabetes mellitus (disorder)",
        "Diabetes mellitus",
    ),
    (
        "38341003",
        "Hypertensive disorder",
        "Hypertensive disorder, systemic arterial (disorder)",
        "Hypertensive disorder",
    ),
];

// Real SNOMED Intl active concept carrying an inactive description
const SCT_INACTIVE_SYNONYM: (&str, &str, &str) = (
    "138875005",
    "SNOMED CT Concept",
    "SNOMED CT First Release: 20020131 [R]",
);

// Real SNOMED inactive codes (present in Intl & national editions)
const SCT_INACTIVE_CODES: &[(&str, &str)] = &[
    ("11000124108", "Lasiurus ega"),
    ("21000000", "Idiosyncratic intoxication"),
    ("100000000", "BITTER-3"),
];

const LOINC_SAMPLE: &[(&str, &str)] = &[
    ("2339-0", "Glucose [Mass/volume] in Blood"),
    ("2345-7", "Glucose [Mass/volume] in Serum or Plasma"),
    ("4548-4", "Hemoglobin A1c/Hemoglobin.total in Blood"),
    ("2951-2", "Sodium [Moles/volume] in Serum or Plasma"),
    ("718-7", "Hemoglobin [Mass/volume] in Blood"),
];

const RXNORM_SAMPLE: &[(&str, &str)] = &[
    ("197361", "amlodipine 5 MG Oral Tablet"),
    ("310798", "hydrochlorothiazide 25 MG Oral Tablet"),
];

const UNKNOWN_SYSTEMS: &[&str] = &[
    "http://www.genenames.org",
    "http://www.ebi.ac.uk/ipd/imgt/hla",
    "http://hl7.org/fhir/sid/icd-10-cm",
    "http://example.org/fhir/CodeSystem/never-installed",
];

const DISPLAY_LANGS: &[&str] = &["en", "en-US", "fr-LU", "nl-NL", "de-DE", "es"];

/// Emit either JSON POST or XML POST (`application/fhir+xml`) deterministically via `as_xml`.
fn emit_case(
    case_id: String,
    subkind: impl Into<String>,
    rel: &str,
    path: impl Into<String>,
    payload: Value,
    as_xml: bool,
    extra_headers: &[(&str, &str)],
) -> FuzzCase {
    let mut c = if as_xml {
        let xml = serialize_xml(&payload, rel);
        case_raw(case_id, FAM, subkind, rel, "POST", path, xml)
            .with_header("Content-Type", FHIR_XML)
            .with_header("Accept", FHIR_XML)
    } else {
        FuzzCase::post(case_id, FAM, subkind, rel, path, payload)
            .with_header("Content-Type", "application/fhir+json")
            .with_header("Accept", "application/fhir+json")
    };
    for &(k, v) in extra_headers {
        c = c.with_header(k, v);
    }
    c
}

/// Build a pair of rich inline multi-version CodeSystems (`1.0.0` and `2.0.0`) with shared codes,
/// version-exclusive codes, inactive codes, deprecated designations, and multilingual designations
/// (`en`, `fr`, `nl`, `de`, `es`), plus a separate unrelated CodeSystem (`other`).
fn make_inline_cs_suite(rel: &str, tok: &str) -> (String, Value, Value, String, Value) {
    let url_multi = format!("http://example.org/fhir/{rel}/CodeSystem/venv-multi-{tok}");
    let url_other = format!("http://example.org/fhir/{rel}/CodeSystem/venv-other-{tok}");

    let status_prop_def = json!({
        "code": "status",
        "uri": "http://hl7.org/fhir/concept-properties#status",
        "type": "code"
    });
    let inactive_prop_def = json!({
        "code": "inactive",
        "uri": "http://hl7.org/fhir/concept-properties#inactive",
        "type": "boolean"
    });

    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": url_multi,
        "version": "1.0.0",
        "status": "active",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "property": [status_prop_def, inactive_prop_def],
        "concept": [
            {
                "code": "root",
                "display": "Root Concept",
                "concept": [
                    {
                        "code": "shared-a",
                        "display": "Shared Alpha",
                        "designation": [
                            {"language": "en", "value": "Shared Alpha Synonym"},
                            {"language": "nl", "value": "Gedeelde Alfa"},
                            {"language": "fr", "value": "Alpha Partage"},
                            {"language": "de", "value": "Geteiltes Alpha"},
                            {"language": "es", "value": "Alfa Compartido"},
                            {
                                "language": "en",
                                "value": "Retired Shared Alpha",
                                "extension": [{
                                    "url": EXT_STANDARDS_STATUS,
                                    "valueCode": "deprecated"
                                }]
                            }
                        ]
                    },
                    {
                        "code": "shared-b",
                        "display": "Shared Beta",
                        "designation": [
                            {"language": "nl", "value": "Gedeelde Beta"},
                            {
                                "language": "en",
                                "value": "Legacy Beta Term",
                                "extension": [{
                                    "url": EXT_STANDARDS_STATUS,
                                    "valueCode": "deprecated"
                                }]
                            }
                        ]
                    },
                    {
                        "code": "only-v1",
                        "display": "Only Version One"
                    },
                    {
                        "code": "retired-v1",
                        "display": "Retired In V1",
                        "property": [
                            {"code": "inactive", "valueBoolean": true},
                            {"code": "status", "valueCode": "retired"}
                        ]
                    }
                ]
            }
        ]
    });

    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": url_multi,
        "version": "2.0.0",
        "status": "active",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "property": [status_prop_def, inactive_prop_def],
        "concept": [
            {
                "code": "root",
                "display": "Root Concept",
                "concept": [
                    {
                        "code": "shared-a",
                        "display": "Shared Alpha",
                        "designation": [
                            {"language": "en", "value": "Shared Alpha Synonym"},
                            {"language": "nl", "value": "Gedeelde Alfa"},
                            {"language": "fr", "value": "Alpha Partage"},
                            {"language": "de", "value": "Geteiltes Alpha"},
                            {"language": "es", "value": "Alfa Compartido"},
                            {
                                "language": "en",
                                "value": "Retired Shared Alpha",
                                "extension": [{
                                    "url": EXT_STANDARDS_STATUS,
                                    "valueCode": "deprecated"
                                }]
                            }
                        ]
                    },
                    {
                        "code": "shared-b",
                        "display": "Shared Beta",
                        "designation": [
                            {"language": "nl", "value": "Gedeelde Beta"},
                            {
                                "language": "en",
                                "value": "Legacy Beta Term",
                                "extension": [{
                                    "url": EXT_STANDARDS_STATUS,
                                    "valueCode": "deprecated"
                                }]
                            }
                        ]
                    },
                    {
                        "code": "only-v2",
                        "display": "Only Version Two",
                        "designation": [
                            {"language": "nl", "value": "Alleen Versie Twee"},
                            {"language": "de", "value": "Nur Version Zwei"}
                        ]
                    },
                    {
                        "code": "retired-v2",
                        "display": "Retired In V2",
                        "property": [
                            {"code": "inactive", "valueBoolean": true},
                            {"code": "status", "valueCode": "retired"}
                        ]
                    }
                ]
            }
        ]
    });

    let cs_other = json!({
        "resourceType": "CodeSystem",
        "url": url_other,
        "version": "1.0.0",
        "status": "active",
        "caseSensitive": true,
        "content": "complete",
        "concept": [
            {"code": "HOSP", "display": "Hospital"},
            {"code": "CLIN", "display": "Outpatient Clinic"},
            {"code": "HOME", "display": "Home Care"}
        ]
    });

    (url_multi, cs_v1, cs_v2, url_other, cs_other)
}

/// Build a release-valid ValueSet JSON resource.
fn make_vs(url: &str, version: Option<&str>, includes: Vec<Value>, excludes: Vec<Value>) -> Value {
    let mut compose = serde_json::Map::new();
    compose.insert("include".into(), Value::Array(includes));
    if !excludes.is_empty() {
        compose.insert("exclude".into(), Value::Array(excludes));
    }
    let mut vs = serde_json::Map::new();
    vs.insert("resourceType".into(), json!("ValueSet"));
    vs.insert("url".into(), json!(url));
    if let Some(v) = version {
        vs.insert("version".into(), json!(v));
    }
    vs.insert("status".into(), json!("active"));
    vs.insert("compose".into(), Value::Object(compose));
    Value::Object(vs)
}

type CmElement<'a> = (&'a str, Option<(&'a str, &'a str, &'a str)>);

/// Build a release-valid ConceptMap across R3, R4, and R5.
fn make_concept_map(
    rel: &str,
    url: &str,
    source_sys: &str,
    target_sys: &str,
    elements: &[CmElement<'_>],
) -> Value {
    // elements: (src_code, Option<(dst_code, r3_r4_equiv, r5_relationship)>)
    let elem_json: Vec<Value> = elements
        .iter()
        .map(|&(src, tgt)| {
            if let Some((dst, eq34, rel5)) = tgt {
                if is_r5(rel) {
                    json!({
                        "code": src,
                        "target": [{
                            "code": dst,
                            "relationship": rel5
                        }]
                    })
                } else {
                    json!({
                        "code": src,
                        "target": [{
                            "code": dst,
                            "equivalence": eq34
                        }]
                    })
                }
            } else if is_r5(rel) {
                json!({
                    "code": src,
                    "noMap": true
                })
            } else {
                json!({
                    "code": src,
                    "target": [{
                        "equivalence": "unmatched"
                    }]
                })
            }
        })
        .collect();

    let mut cm = serde_json::Map::new();
    cm.insert("resourceType".into(), json!("ConceptMap"));
    cm.insert("url".into(), json!(url));
    cm.insert("version".into(), json!("1.0.0"));
    cm.insert("status".into(), json!("active"));
    cm.insert(
        "group".into(),
        json!([{
            "source": source_sys,
            "target": target_sys,
            "element": elem_json
        }]),
    );
    Value::Object(cm)
}

/// Push randomized HL7 Validator global envelope parameters (Axis 2).
#[allow(clippy::too_many_arguments)]
fn inject_global_envelope(
    rel: &str,
    rng: &mut Rng,
    ps: &mut Vec<Value>,
    sys_ver_pins: &[(&str, &str)], // (param_name, canonical system|version)
    force_lang: Option<&str>,
    include_unrelated_pins: bool,
) -> Vec<(&'static str, &'static str)> {
    for &(pname, pin) in sys_ver_pins {
        ps.push(p_canon_rel(rel, pname, pin));
    }

    if include_unrelated_pins {
        // Inject unrelated system-version / check-system-version noise just like real HL7 Validator
        let unrelated = *pick(
            rng,
            &[
                ("system-version", "http://loinc.org|2.82"),
                (
                    "system-version",
                    "http://www.nlm.nih.gov/research/umls/rxnorm|03022026",
                ),
                (
                    "check-system-version",
                    "http://example.org/fhir/CodeSystem/unrelated-noise|9.9.9",
                ),
                (
                    "system-version",
                    "http://snomed.info/sct|http://snomed.info/sct/900000000000207008",
                ),
            ],
        );
        ps.push(p_canon_rel(rel, unrelated.0, unrelated.1));
    }

    if rng.gen_bool(1, 2) {
        ps.push(p_bool("default-to-latest-version", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(1, 2) {
        if rng.gen_bool(1, 2) {
            ps.push(p_bool("lenient-display-validation", rng.gen_bool(1, 2)));
        } else {
            ps.push(p_code("mode", "lenient-display-validation"));
        }
    }
    if rng.gen_bool(1, 2) {
        ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(1, 3) {
        ps.push(p_bool("inferSystem", rng.gen_bool(1, 2)));
    }

    let mut hdrs: Vec<(&'static str, &'static str)> = Vec::new();
    if let Some(lang) = force_lang {
        ps.push(p_code("displayLanguage", lang));
    } else if rng.gen_bool(2, 3) {
        let lang = *pick(rng, DISPLAY_LANGS);
        ps.push(p_code("displayLanguage", lang));
        if rng.gen_bool(1, 3) {
            hdrs.push(("Accept-Language", lang));
        }
    }
    hdrs
}

/// Pick real SNOMED/LOINC codes from corpus if available, falling back to verified constants.
fn pick_loinc(corpus: &FuzzCorpus, rng: &mut Rng) -> (String, String) {
    if let Some(eds) = corpus.by_system.get(LOINC)
        && let Some(ed) = eds.first()
        && !ed.active_codes.is_empty()
    {
        let (c, d) = pick(rng, &ed.active_codes);
        return (c.clone(), d.clone());
    }
    let &(c, d) = pick(rng, LOINC_SAMPLE);
    (c.to_string(), d.to_string())
}

fn pick_rxnorm(corpus: &FuzzCorpus, rng: &mut Rng) -> (String, String) {
    if let Some(eds) = corpus.by_system.get(RXNORM)
        && let Some(ed) = eds.first()
        && !ed.active_codes.is_empty()
    {
        let (c, d) = pick(rng, &ed.active_codes);
        return (c.clone(), d.clone());
    }
    let &(c, d) = pick(rng, RXNORM_SAMPLE);
    (c.to_string(), d.to_string())
}

// ---------------------------------------------------------------------------
// 1. Axis 1 x Axis 2: Multi-Level Grouping ValueSet Trees + Global Envelope
//    ($validate-code AND $expand on 2- and 3-level trees of 3-8 ValueSets)
// ---------------------------------------------------------------------------

fn gen_grouping_tree_cases(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..(scale * 4) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 3) == 2;
        let (url_multi, cs_v1, cs_v2, url_other, cs_other) = make_inline_cs_suite(rel, &tok);

        // Pick a national SNOMED edition for leaf A
        let (nat_ver, nat_ed_only, nat_pool, nat_tag) = match iter % 3 {
            0 => (SCT_US_2025, SCT_US_ED, SCT_US_ONLY, "us"),
            1 => (SCT_UK_2026, SCT_UK_ED, SCT_UK_ONLY, "uk"),
            _ => (SCT_NL_2026, SCT_NL_ED, SCT_NL_ONLY, "nl"),
        };
        let &(nat_code, nat_disp) = pick(rng, nat_pool);
        let &(shared_sct_code, shared_sct_pt, _, _) = pick(rng, SCT_SHARED);
        let (loinc_code, loinc_disp) = pick_loinc(corpus, rng);

        // Build a 3-level grouping ValueSet graph (5-7 interdependent ValueSets!)
        let base = format!("http://example.org/fhir/{rel}/ValueSet/venv-tree-{tok}");
        let leaf_nat_url = format!("{base}-leaf-{nat_tag}");
        let leaf_inline_v2_url = format!("{base}-leaf-inline-v2");
        let leaf_loinc_url = format!("{base}-leaf-loinc282");
        let leaf_exclude_url = format!("{base}-leaf-excl");
        let mid_clinical_url = format!("{base}-mid-clinical");
        let mid_inline_url = format!("{base}-mid-inline");
        let root_url = format!("{base}-root");

        // Leaf 1: Explicit national SNOMED version pinning
        let leaf_nat = make_vs(
            &leaf_nat_url,
            Some("1.0.0"),
            vec![json!({
                "system": SCT,
                "version": nat_ver,
                "concept": [
                    {"code": nat_code, "display": nat_disp},
                    {"code": shared_sct_code, "display": shared_sct_pt}
                ]
            })],
            vec![],
        );

        // Leaf 2: Inline CS pinned to 2.0.0
        let leaf_inline_v2 = make_vs(
            &leaf_inline_v2_url,
            Some("1.0.0"),
            vec![json!({
                "system": url_multi,
                "version": "2.0.0",
                "concept": [
                    {"code": "shared-a"},
                    {"code": "shared-b"},
                    {"code": "only-v2"},
                    {"code": "retired-v2"}
                ]
            })],
            vec![],
        );

        // Leaf 3: LOINC 2.82 explicit version
        let leaf_loinc = make_vs(
            &leaf_loinc_url,
            Some("1.0.0"),
            vec![json!({
                "system": LOINC,
                "version": "2.82",
                "concept": [{"code": loinc_code}]
            })],
            vec![],
        );

        // Leaf 4: Exclusion ValueSet (excludes shared-b from inline or shared_sct from SNOMED)
        let leaf_excl = make_vs(
            &leaf_exclude_url,
            Some("1.0.0"),
            vec![
                json!({
                    "system": url_multi,
                    "version": "2.0.0",
                    "concept": [{"code": "shared-b"}]
                }),
                json!({
                    "system": SCT,
                    "version": nat_ver,
                    "concept": [{"code": shared_sct_code}]
                }),
            ],
            vec![],
        );

        // Mid-level 1 (unversioned parent importing leaf_nat + leaf_loinc, optionally excluding leaf_excl)
        let use_exclude = rng.gen_bool(2, 3);
        let mid_clinical = make_vs(
            &mid_clinical_url,
            Some("1.0.0"),
            vec![
                json!({"valueSet": [leaf_nat_url]}),
                json!({"valueSet": [leaf_loinc_url]}),
            ],
            if use_exclude {
                vec![json!({"valueSet": [leaf_exclude_url]})]
            } else {
                vec![]
            },
        );

        // Mid-level 2 (unversioned parent importing leaf_inline_v2, with optional direct exclude)
        let mid_inline = make_vs(
            &mid_inline_url,
            Some("1.0.0"),
            vec![
                json!({"valueSet": [leaf_inline_v2_url]}),
                json!({"system": url_other, "concept": [{"code": "HOSP"}]}),
            ],
            if use_exclude {
                vec![json!({
                    "system": url_multi,
                    "concept": [{"code": "shared-b"}]
                })]
            } else {
                vec![]
            },
        );

        // Root grouping ValueSet (3rd level! Imports mid_clinical + mid_inline)
        let root_vs = make_vs(
            &root_url,
            Some("1.0.0"),
            vec![
                json!({"valueSet": [mid_clinical_url]}),
                json!({"valueSet": [mid_inline_url]}),
            ],
            vec![],
        );

        // Choose conflicting, matching, or force/check envelope pins
        let pin_mode = iter % 4;
        let pin_sct_conflict = format!("{SCT}|{SCT_INTL_2026}");
        let pin_sct_ed_conflict = format!("{SCT}|{SCT_INTL_ED}");
        let pin_sct_match = format!("{SCT}|{nat_ed_only}");
        let pin_multi_v1 = format!("{url_multi}|1.0.0");
        let pin_loinc_283 = format!("{LOINC}|2.83");

        let pins: Vec<(&str, &str)> = match pin_mode {
            0 => vec![
                ("system-version", pin_sct_conflict.as_str()),
                ("system-version", pin_multi_v1.as_str()),
            ],
            1 => vec![
                ("force-system-version", pin_sct_ed_conflict.as_str()),
                ("check-system-version", pin_multi_v1.as_str()),
            ],
            2 => vec![
                ("check-system-version", pin_sct_match.as_str()),
                ("system-version", pin_loinc_283.as_str()),
            ],
            _ => vec![
                ("system-version", pin_sct_ed_conflict.as_str()),
                ("force-system-version", pin_multi_v1.as_str()),
            ],
        };

        // Pick what coding/CC to validate against the 3-level root grouping VS
        let target_kind = iter % 5;
        let mut ps = vec![
            p_res("valueSet", root_vs.clone()),
            p_res("tx-resource", mid_clinical.clone()),
            p_res("tx-resource", mid_inline.clone()),
            p_res("tx-resource", leaf_nat.clone()),
            p_res("tx-resource", leaf_inline_v2.clone()),
            p_res("tx-resource", leaf_loinc.clone()),
            p_res("tx-resource", leaf_excl.clone()),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
            p_res("tx-resource", cs_other.clone()),
        ];

        let target_label = match target_kind {
            0 => {
                // National SNOMED code in leaf_nat (coding states nat_ver, conflicting with system-version=Intl)
                ps.push(p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [{
                            "system": SCT,
                            "version": nat_ver,
                            "code": nat_code,
                            "display": nat_disp
                        }]
                    }),
                ));
                format!("nat-{nat_tag}")
            }
            1 => {
                // Inline v2-only code through 3-level grouping under conflicting system-version=1.0.0
                ps.push(p_coding(
                    "coding",
                    json!({
                        "system": url_multi,
                        "version": "2.0.0",
                        "code": "only-v2",
                        "display": "Only Version Two"
                    }),
                ));
                "inline-v2".to_string()
            }
            2 => {
                // Excluded code (shared-b or shared_sct_code) through 3-level exclude
                ps.push(p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [{
                            "system": url_multi,
                            "version": "2.0.0",
                            "code": "shared-b",
                            "display": "Shared Beta"
                        }]
                    }),
                ));
                "excluded".to_string()
            }
            3 => {
                // LOINC 2.82 leaf code under conflicting system-version=2.83
                ps.push(p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [{
                            "system": LOINC,
                            "version": "2.82",
                            "code": loinc_code,
                            "display": loinc_disp
                        }]
                    }),
                ));
                "loinc282".to_string()
            }
            _ => {
                // Multi-coding CC combining valid inline v2 + excluded/inactive coding
                ps.push(p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [
                            {
                                "system": url_multi,
                                "version": "2.0.0",
                                "code": "retired-v2",
                                "display": "Retired In V2"
                            },
                            {
                                "system": url_other,
                                "code": "HOSP",
                                "display": "Hospital"
                            }
                        ],
                        "text": "Hospital care"
                    }),
                ));
                "multi-cc".to_string()
            }
        };

        let hdrs = inject_global_envelope(rel, rng, &mut ps, &pins, None, true);
        cases.push(emit_case(
            next_id(),
            format!("grouping-3lvl-val-p{pin_mode}-{target_label}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps),
            as_xml,
            &hdrs,
        ));

        // Also run ValueSet/$expand on the exact same 3-level grouping ValueSet (every 2nd iter)
        if iter % 2 == 0 {
            let mut eps = vec![
                p_res("valueSet", root_vs),
                p_res("tx-resource", mid_clinical),
                p_res("tx-resource", mid_inline),
                p_res("tx-resource", leaf_nat),
                p_res("tx-resource", leaf_inline_v2),
                p_res("tx-resource", leaf_loinc),
                p_res("tx-resource", leaf_excl),
                p_res("tx-resource", cs_v1),
                p_res("tx-resource", cs_v2),
                p_res("tx-resource", cs_other),
                p_int("count", 25),
                p_int("offset", 0),
                p_bool("includeDesignations", rng.gen_bool(1, 2)),
            ];
            let ehdrs = inject_global_envelope(rel, rng, &mut eps, &pins, None, false);
            cases.push(emit_case(
                next_id(),
                format!("grouping-3lvl-expand-p{pin_mode}-{nat_tag}"),
                rel,
                "/ValueSet/$expand",
                params(eps),
                (iter % 4) == 2,
                &ehdrs,
            ));
        }
    }

    // Also test 2-level intersection (multiple valueSet entries in ONE compose.include) + url ref
    for iter in 0..scale {
        let tok = rand_tok(rng);
        let as_xml = (iter % 2) == 1;
        let (url_multi, cs_v1, cs_v2, _, _) = make_inline_cs_suite(rel, &tok);
        let base = format!("http://example.org/fhir/{rel}/ValueSet/venv-isect-{tok}");
        let vs_a_url = format!("{base}-a");
        let vs_b_url = format!("{base}-b");
        let vs_root_url = format!("{base}-root");

        let vs_a = make_vs(
            &vs_a_url,
            Some("1.0.0"),
            vec![json!({
                "system": url_multi,
                "version": "2.0.0",
                "concept": [{"code": "shared-a"}, {"code": "only-v2"}]
            })],
            vec![],
        );
        let vs_b = make_vs(
            &vs_b_url,
            Some("1.0.0"),
            vec![json!({
                "system": url_multi,
                "version": "2.0.0",
                "concept": [{"code": "shared-a"}, {"code": "shared-b"}]
            })],
            vec![],
        );
        // Intersection: only "shared-a" is in BOTH vs_a AND vs_b
        let vs_root = make_vs(
            &vs_root_url,
            Some("1.0.0"),
            vec![json!({"valueSet": [vs_a_url, vs_b_url]})],
            vec![],
        );

        let test_code = if iter % 2 == 0 { "shared-a" } else { "only-v2" };
        let test_disp = if test_code == "shared-a" {
            "Shared Alpha"
        } else {
            "Only Version Two"
        };
        let pin_v1 = format!("{url_multi}|1.0.0");
        let mut ps = vec![
            p_uri("url", &vs_root_url),
            p_res("tx-resource", vs_root),
            p_res("tx-resource", vs_a),
            p_res("tx-resource", vs_b),
            p_res("tx-resource", cs_v1),
            p_res("tx-resource", cs_v2),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [{
                        "system": url_multi,
                        "version": "2.0.0",
                        "code": test_code,
                        "display": test_disp
                    }]
                }),
            ),
        ];
        let hdrs = inject_global_envelope(
            rel,
            rng,
            &mut ps,
            &[("system-version", pin_v1.as_str())],
            None,
            true,
        );
        cases.push(emit_case(
            next_id(),
            format!("grouping-2lvl-isect-{test_code}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps),
            as_xml,
            &hdrs,
        ));
    }
}

// ---------------------------------------------------------------------------
// 2. Axis 3: Multi-Coding CodeableConcept Cross-Products
// ---------------------------------------------------------------------------

fn gen_multi_coding_cc_cases(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let fault_kinds = [
        "unrelated-sys-with-pin",
        "diff-ver-same-sys",
        "unknown-sys-no-code",
        "unknown-sys-with-code",
        "known-sys-no-code",
        "inactive-code",
        "wrong-display",
        "retired-synonym",
    ];

    for iter in 0..(scale * 4) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 4) == 3;
        let (url_multi, cs_v1, cs_v2, url_other, cs_other) = make_inline_cs_suite(rel, &tok);
        let (loinc_code, loinc_disp) = pick_loinc(corpus, rng);
        let &(us_code, us_disp) = pick(rng, SCT_US_ONLY);
        let &(inact_sct, inact_sct_disp) = pick(rng, SCT_INACTIVE_CODES);

        let vs_url = format!("http://example.org/fhir/{rel}/ValueSet/venv-mcc-{tok}");
        let use_sct_vs = (iter % 3) == 1;
        let (vs, valid_coding) = if use_sct_vs {
            let &(sc, spt, _, _) = pick(rng, SCT_SHARED);
            (
                make_vs(
                    &vs_url,
                    Some("1.0.0"),
                    vec![json!({
                        "system": SCT,
                        "concept": [{"code": sc}, {"code": "73211009"}]
                    })],
                    vec![],
                ),
                json!({
                    "system": SCT,
                    "version": SCT_INTL_2026,
                    "code": sc,
                    "display": spt
                }),
            )
        } else {
            (
                make_vs(
                    &vs_url,
                    Some("1.0.0"),
                    vec![json!({
                        "system": url_other,
                        "concept": [{"code": "HOSP"}, {"code": "CLIN"}]
                    })],
                    vec![],
                ),
                json!({
                    "system": url_other,
                    "version": "1.0.0",
                    "code": "HOSP",
                    "display": "Hospital"
                }),
            )
        };

        let fault_kind = fault_kinds[iter % fault_kinds.len()];
        let fault_coding = match fault_kind {
            "unrelated-sys-with-pin" => json!({
                "system": SCT,
                "version": SCT_US_2025,
                "code": us_code,
                "display": us_disp
            }),
            "diff-ver-same-sys" => {
                if use_sct_vs {
                    json!({
                        "system": SCT,
                        "version": SCT_US_2025,
                        "code": us_code,
                        "display": us_disp
                    })
                } else {
                    json!({
                        "system": url_multi,
                        "version": "2.0.0",
                        "code": "only-v2",
                        "display": "Only Version Two"
                    })
                }
            }
            "unknown-sys-no-code" => json!({
                "system": *pick(rng, UNKNOWN_SYSTEMS),
                "version": "3.23",
                "display": "Unresolved external symbol"
            }),
            "unknown-sys-with-code" => json!({
                "system": *pick(rng, UNKNOWN_SYSTEMS),
                "code": "X99.9",
                "display": "External code"
            }),
            "known-sys-no-code" => json!({
                "system": LOINC,
                "display": loinc_disp
            }),
            "inactive-code" => {
                if use_sct_vs {
                    json!({
                        "system": SCT,
                        "code": inact_sct,
                        "display": inact_sct_disp
                    })
                } else {
                    json!({
                        "system": url_multi,
                        "version": "1.0.0",
                        "code": "retired-v1",
                        "display": "Retired In V1"
                    })
                }
            }
            "wrong-display" => json!({
                "system": url_other,
                "code": "CLIN",
                "display": "Completely Wrong Clinic Label"
            }),
            _ => json!({
                "system": url_multi,
                "version": "1.0.0",
                "code": "shared-a",
                "display": "Retired Shared Alpha"
            }),
        };

        // Optionally add a 3rd coding (LOINC or another fault) and permute order!
        let mut codings = if rng.gen_bool(1, 2) {
            vec![valid_coding, fault_coding]
        } else {
            vec![fault_coding, valid_coding]
        };
        if rng.gen_bool(1, 3) {
            codings.push(json!({
                "system": LOINC,
                "version": "2.83",
                "code": loinc_code,
                "display": loinc_disp
            }));
        }

        let cc = json!({
            "coding": codings,
            "text": format!("Multi-coding CC {tok}")
        });

        let pin_sct_intl = format!("{SCT}|{SCT_INTL_ED}");
        let pin_multi_v1 = format!("{url_multi}|1.0.0");
        let pin_loinc_282 = format!("{LOINC}|2.82");

        let mut ps = vec![
            p_res("valueSet", vs),
            p_res("tx-resource", cs_v1),
            p_res("tx-resource", cs_v2),
            p_res("tx-resource", cs_other),
            p_cc("codeableConcept", cc),
        ];
        let hdrs = inject_global_envelope(
            rel,
            rng,
            &mut ps,
            &[
                ("system-version", pin_sct_intl.as_str()),
                ("system-version", pin_multi_v1.as_str()),
                ("system-version", pin_loinc_282.as_str()),
            ],
            None,
            false,
        );
        cases.push(emit_case(
            next_id(),
            format!("mcc-{fault_kind}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps),
            as_xml,
            &hdrs,
        ));
    }
}

// ---------------------------------------------------------------------------
// 3. Axis 4A: Double/Triple-Fault — Unknown CS & Unknown Version x Missing/Valid/Inactive Code
// ---------------------------------------------------------------------------

fn gen_unknown_sys_ver_faults(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..(scale * 3) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 3) == 2;
        let unk_sys = UNKNOWN_SYSTEMS[iter % UNKNOWN_SYSTEMS.len()];
        let with_ver = rng.gen_bool(1, 2);
        let with_disp = rng.gen_bool(1, 2);
        let mut coding_obj = serde_json::Map::new();
        coding_obj.insert("system".into(), json!(unk_sys));
        if with_ver {
            coding_obj.insert("version".into(), json!("3.23"));
        }
        if with_disp {
            coding_obj.insert("display".into(), json!("Missing code display"));
        }
        let coding = Value::Object(coding_obj);

        // 4A.1: CodeSystem/$validate-code with Unknown CS x Missing code
        let mut cs_ps = vec![p_coding("coding", coding.clone())];
        let hdrs = inject_global_envelope(rel, rng, &mut cs_ps, &[], None, true);
        cases.push(emit_case(
            next_id(),
            format!("df-cs-unk-sys-nocode-v{}", usize::from(with_ver)),
            rel,
            "/CodeSystem/$validate-code",
            params(cs_ps),
            as_xml,
            &hdrs,
        ));

        // 4A.2: ValueSet/$validate-code with Unknown CS x Missing code
        let vs_unk = make_vs(
            &format!("http://example.org/fhir/{rel}/ValueSet/venv-unk-{tok}"),
            Some("1.0.0"),
            vec![json!({"system": unk_sys})],
            vec![],
        );
        let mut vs_ps = vec![
            p_res("valueSet", vs_unk),
            if rng.gen_bool(1, 2) {
                p_coding("coding", coding)
            } else {
                p_cc(
                    "codeableConcept",
                    json!({"coding": [coding], "text": "No code text"}),
                )
            },
        ];
        let vhdrs = inject_global_envelope(rel, rng, &mut vs_ps, &[], None, false);
        cases.push(emit_case(
            next_id(),
            format!("df-vs-unk-sys-nocode-v{}", usize::from(with_ver)),
            rel,
            "/ValueSet/$validate-code",
            params(vs_ps),
            (iter % 3) == 1,
            &vhdrs,
        ));

        // 4A.3: Known CodeSystem with UNKNOWN VERSION x (missing code | valid code | inactive code)
        let (url_multi, cs_v1, _, _, _) = make_inline_cs_suite(rel, &tok);
        let (rx_code, rx_disp) = pick_rxnorm(corpus, rng);
        let (loinc_code, loinc_disp) = pick_loinc(corpus, rng);

        let sys_choice = iter % 4;
        let code_mode = (iter / 2) % 3; // 0=missing, 1=valid, 2=inactive
        let (sys_uri, bad_ver, code_opt, disp_str, extra_tx): (
            String,
            &str,
            Option<String>,
            String,
            Option<Value>,
        ) = match sys_choice {
            0 => (
                RXNORM.to_string(),
                "05052025",
                match code_mode {
                    0 => None,
                    1 => Some(rx_code),
                    _ => Some("999999999".to_string()),
                },
                rx_disp,
                None,
            ),
            1 => (
                LOINC.to_string(),
                "9.99",
                match code_mode {
                    0 => None,
                    1 => Some(loinc_code),
                    _ => Some("10000-8".to_string()),
                },
                loinc_disp,
                None,
            ),
            2 => (
                SCT.to_string(),
                "http://snomed.info/sct/731000124108/version/20990101",
                match code_mode {
                    0 => None,
                    1 => Some("73211009".to_string()),
                    _ => Some("21000000".to_string()),
                },
                "Diabetes mellitus".to_string(),
                None,
            ),
            _ => (
                url_multi.clone(),
                "9.9.9",
                match code_mode {
                    0 => None,
                    1 => Some("shared-a".to_string()),
                    _ => Some("retired-v1".to_string()),
                },
                "Shared Alpha".to_string(),
                Some(cs_v1),
            ),
        };

        let mut uv_coding = serde_json::Map::new();
        uv_coding.insert("system".into(), json!(sys_uri));
        uv_coding.insert("version".into(), json!(bad_ver));
        if let Some(ref c) = code_opt {
            uv_coding.insert("code".into(), json!(c));
        }
        uv_coding.insert("display".into(), json!(disp_str));

        let on_vs = (iter % 2) == 0;
        let mut uv_ps = Vec::new();
        if let Some(tx_cs) = extra_tx {
            uv_ps.push(p_res("tx-resource", tx_cs));
        }
        let path = if on_vs {
            let vs_uv = make_vs(
                &format!("http://example.org/fhir/{rel}/ValueSet/venv-uv-{tok}"),
                Some("1.0.0"),
                vec![json!({"system": sys_uri})],
                vec![],
            );
            uv_ps.push(p_res("valueSet", vs_uv));
            uv_ps.push(p_cc(
                "codeableConcept",
                json!({"coding": [Value::Object(uv_coding)]}),
            ));
            "/ValueSet/$validate-code"
        } else {
            uv_ps.push(p_coding("coding", Value::Object(uv_coding)));
            "/CodeSystem/$validate-code"
        };
        let uvhdrs = inject_global_envelope(rel, rng, &mut uv_ps, &[], None, false);
        let op_tag = if on_vs { "vs" } else { "cs" };
        let cm_tag = ["nocode", "valid", "inactive"][code_mode];
        cases.push(emit_case(
            next_id(),
            format!("df-{op_tag}-unk-ver-s{sys_choice}-{cm_tag}"),
            rel,
            path,
            params(uv_ps),
            as_xml,
            &uvhdrs,
        ));
    }
}

// ---------------------------------------------------------------------------
// 4. Axis 4B: Non-Member Code x Inactive Synonym / Wrong Display / Non-English displayLanguage
// ---------------------------------------------------------------------------

fn gen_non_member_display_lang_cases(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..(scale * 3) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 3) == 2;
        let (url_multi, cs_v1, _, _, _) = make_inline_cs_suite(rel, &tok);
        let lang = DISPLAY_LANGS[iter % DISPLAY_LANGS.len()];

        // Variant A: Inline CS non-member ("shared-b" not in VS containing only "only-v1")
        // with retired synonym / wrong display / non-English displayLanguage
        let vs_inline = make_vs(
            &format!("http://example.org/fhir/{rel}/ValueSet/venv-nm-inline-{tok}"),
            Some("1.0.0"),
            vec![json!({
                "system": url_multi,
                "concept": [{"code": "only-v1"}]
            })],
            vec![],
        );
        let (disp_label, disp_val) = match iter % 4 {
            0 => ("retired-syn", "Legacy Beta Term"),
            1 => ("wrong-disp", "Totally Incorrect Beta Display"),
            2 => ("nl-disp", "Gedeelde Beta"),
            _ => ("en-pt", "Shared Beta"),
        };
        let mut ps1 = vec![
            p_res("valueSet", vs_inline),
            p_res("tx-resource", cs_v1),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [{
                        "system": url_multi,
                        "version": "1.0.0",
                        "code": "shared-b",
                        "display": disp_val
                    }]
                }),
            ),
        ];
        let hdrs1 = inject_global_envelope(rel, rng, &mut ps1, &[], Some(lang), false);
        cases.push(emit_case(
            next_id(),
            format!("nm-inline-{disp_label}-{lang}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps1),
            as_xml,
            &hdrs1,
        ));

        // Variant B: Real SNOMED non-member (`138875005` not in VS containing only `73211009`)
        // with SNOMED inactive description vs wrong display vs non-English displayLanguage
        let vs_sct = make_vs(
            &format!("http://example.org/fhir/{rel}/ValueSet/venv-nm-sct-{tok}"),
            Some("1.0.0"),
            vec![json!({
                "system": SCT,
                "concept": [{"code": "73211009"}]
            })],
            vec![],
        );
        let (sct_code, sct_disp, sct_tag) = if iter % 2 == 0 {
            (
                SCT_INACTIVE_SYNONYM.0,
                SCT_INACTIVE_SYNONYM.2,
                "sct-inact-syn",
            )
        } else {
            ("195967001", "Not Asthma Display", "sct-wrong-disp")
        };
        let mut ps2 = vec![
            p_res("valueSet", vs_sct),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [{
                        "system": SCT,
                        "code": sct_code,
                        "display": sct_disp
                    }]
                }),
            ),
        ];
        let hdrs2 = inject_global_envelope(rel, rng, &mut ps2, &[], Some(lang), false);
        cases.push(emit_case(
            next_id(),
            format!("nm-{sct_tag}-{lang}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps2),
            (iter % 3) == 1,
            &hdrs2,
        ));
    }
}

// ---------------------------------------------------------------------------
// 5. Axis 4C: Version-Mismatched Edition-Specific Codes x 4 ValueSet Shapes
//    (whole-system vs enumerated vs filtered vs grouping VS)
// ---------------------------------------------------------------------------

fn gen_edition_mismatch_vs_shapes(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let shapes = ["whole", "enum", "filter", "group"];
    let editions = [
        ("us", SCT_US_2025, SCT_US_ONLY),
        ("uk", SCT_UK_2026, SCT_UK_ONLY),
        ("nl", SCT_NL_2026, SCT_NL_ONLY),
    ];

    for iter in 0..(scale * 4) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 4) == 3;
        let shape = shapes[iter % shapes.len()];
        let (ed_tag, nat_ver, nat_pool) = editions[(iter / 4) % editions.len()];
        let &(nat_code, nat_disp) = pick(rng, nat_pool);

        let vs_url = format!("http://example.org/fhir/{rel}/ValueSet/venv-edmm-{shape}-{tok}");
        let mut tx_resources: Vec<Value> = Vec::new();
        let vs = match shape {
            "whole" => make_vs(&vs_url, Some("1.0.0"), vec![json!({"system": SCT})], vec![]),
            "enum" => make_vs(
                &vs_url,
                Some("1.0.0"),
                vec![json!({
                    "system": SCT,
                    "concept": [
                        {"code": nat_code},
                        {"code": "73211009"}
                    ]
                })],
                vec![],
            ),
            "filter" => make_vs(
                &vs_url,
                Some("1.0.0"),
                vec![json!({
                    "system": SCT,
                    "filter": [{
                        "property": "concept",
                        "op": "is-a",
                        "value": "223366009"
                    }]
                })],
                vec![],
            ),
            _ => {
                // Grouping VS importing unversioned child VS containing the national code
                let child_url = format!("{vs_url}-child");
                let child = make_vs(
                    &child_url,
                    Some("1.0.0"),
                    vec![json!({
                        "system": SCT,
                        "concept": [{"code": nat_code}, {"code": "73211009"}]
                    })],
                    vec![],
                );
                tx_resources.push(child);
                make_vs(
                    &vs_url,
                    Some("1.0.0"),
                    vec![json!({"valueSet": [child_url]})],
                    vec![],
                )
            }
        };

        // Coding states its own national edition version (or omits version on alternate iters)
        let coding_has_ver = (iter % 2) == 0;
        let coding = if coding_has_ver {
            json!({
                "system": SCT,
                "version": nat_ver,
                "code": nat_code,
                "display": nat_disp
            })
        } else {
            json!({
                "system": SCT,
                "code": nat_code,
                "display": nat_disp
            })
        };

        // Conflicting global system-version pinning SNOMED to Intl (full or edition-only)
        let intl_pin = if rng.gen_bool(1, 2) {
            format!("{SCT}|{SCT_INTL_2026}")
        } else {
            format!("{SCT}|{SCT_INTL_ED}")
        };
        let pin_param = *pick(
            rng,
            &[
                "system-version",
                "check-system-version",
                "force-system-version",
            ],
        );

        let mut ps = vec![p_res("valueSet", vs)];
        for tx in tx_resources {
            ps.push(p_res("tx-resource", tx));
        }
        ps.push(if rng.gen_bool(2, 3) {
            p_cc("codeableConcept", json!({"coding": [coding]}))
        } else {
            p_coding("coding", coding)
        });
        let hdrs = inject_global_envelope(
            rel,
            rng,
            &mut ps,
            &[(pin_param, intl_pin.as_str())],
            None,
            false,
        );
        cases.push(emit_case(
            next_id(),
            format!("edmm-{ed_tag}-{shape}-cv{}", usize::from(coding_has_ver)),
            rel,
            "/ValueSet/$validate-code",
            params(ps),
            as_xml,
            &hdrs,
        ));
    }
}

// ---------------------------------------------------------------------------
// 6. Axis 4D: Untagged VS compose.include.concept.display x Non-English displayLanguage
// ---------------------------------------------------------------------------

fn gen_untagged_vs_display_lang_cases(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..(scale * 3) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 3) == 2;
        let lang = DISPLAY_LANGS[iter % DISPLAY_LANGS.len()];
        let &(sct_code, sct_pt, sct_fsn, sct_nl) = pick(rng, SCT_SHARED);

        // Case A: SNOMED ValueSet with untagged FSN display in compose.include.concept
        let vs_sct = make_vs(
            &format!("http://example.org/fhir/{rel}/ValueSet/venv-untagged-sct-{tok}"),
            Some("1.0.0"),
            vec![json!({
                "system": SCT,
                "concept": [{
                    "code": sct_code,
                    "display": sct_fsn
                }]
            })],
            vec![],
        );
        let (disp_choice, coding_disp) = match iter % 4 {
            0 => ("pt", sct_pt),
            1 => ("fsn", sct_fsn),
            2 => ("nl", sct_nl),
            _ => ("wrong", "Unrelated Disease Label"),
        };
        let use_nl_ed = lang == "nl-NL" || disp_choice == "nl";
        let sct_pin = if use_nl_ed {
            format!("{SCT}|{SCT_NL_2026}")
        } else {
            format!("{SCT}|{SCT_INTL_2025}")
        };

        let mut ps1 = vec![
            p_res("valueSet", vs_sct),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [{
                        "system": SCT,
                        "code": sct_code,
                        "display": coding_disp
                    }]
                }),
            ),
        ];
        let hdrs1 = inject_global_envelope(
            rel,
            rng,
            &mut ps1,
            &[("system-version", sct_pin.as_str())],
            Some(lang),
            false,
        );
        cases.push(emit_case(
            next_id(),
            format!("untagged-sct-{disp_choice}-{lang}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps1),
            as_xml,
            &hdrs1,
        ));

        // Case B: Inline multilingual CS with untagged VS display under non-English displayLanguage
        let (url_multi, cs_v1, _, _, _) = make_inline_cs_suite(rel, &tok);
        let vs_inline = make_vs(
            &format!("http://example.org/fhir/{rel}/ValueSet/venv-untagged-inline-{tok}"),
            Some("1.0.0"),
            vec![json!({
                "system": url_multi,
                "concept": [{
                    "code": "shared-a",
                    "display": "Untagged ValueSet Override Label"
                }]
            })],
            vec![],
        );
        let (in_tag, in_disp) = match iter % 4 {
            0 => ("cs-pt", "Shared Alpha"),
            1 => ("vs-untagged", "Untagged ValueSet Override Label"),
            2 => ("fr-desig", "Alpha Partage"),
            _ => ("nl-desig", "Gedeelde Alfa"),
        };
        let mut ps2 = vec![
            p_res("valueSet", vs_inline),
            p_res("tx-resource", cs_v1),
            p_coding(
                "coding",
                json!({
                    "system": url_multi,
                    "version": "1.0.0",
                    "code": "shared-a",
                    "display": in_disp
                }),
            ),
        ];
        let hdrs2 = inject_global_envelope(rel, rng, &mut ps2, &[], Some(lang), false);
        cases.push(emit_case(
            next_id(),
            format!("untagged-inline-{in_tag}-{lang}"),
            rel,
            "/ValueSet/$validate-code",
            params(ps2),
            (iter % 3) == 1,
            &hdrs2,
        ));

        // Case C: BCP-47 ValueSet with untagged concept display vs internal lang provider
        if iter % 2 == 0 {
            let &(bcp_code, bcp_vs_disp, bcp_cs_disp) = pick(
                rng,
                &[
                    ("es", "Spanish; Castilian", "Spanish"),
                    (
                        "en-GB",
                        "English (Great Britain)",
                        "English (United Kingdom)",
                    ),
                    ("nl-NL", "Dutch (Netherlands)", "Dutch (Region=Netherlands)"),
                ],
            );
            let vs_bcp = make_vs(
                &format!("http://example.org/fhir/{rel}/ValueSet/venv-bcp-{tok}"),
                Some("1.0.0"),
                vec![json!({
                    "system": BCP47,
                    "concept": [{"code": bcp_code, "display": bcp_vs_disp}]
                })],
                vec![],
            );
            let sent_disp = if rng.gen_bool(1, 2) {
                bcp_cs_disp
            } else {
                bcp_vs_disp
            };
            let mut ps3 = vec![
                p_res("valueSet", vs_bcp),
                p_coding(
                    "coding",
                    json!({
                        "system": BCP47,
                        "code": bcp_code,
                        "display": sent_disp
                    }),
                ),
            ];
            let hdrs3 = inject_global_envelope(rel, rng, &mut ps3, &[], Some(lang), false);
            cases.push(emit_case(
                next_id(),
                format!("untagged-bcp47-{bcp_code}-{lang}"),
                rel,
                "/ValueSet/$validate-code",
                params(ps3),
                false,
                &hdrs3,
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// 7. Axis 4E: Cross-Coding ConceptMap Checks + Mixed $batch-validate-code
// ---------------------------------------------------------------------------

fn gen_conceptmap_and_batch_cases(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..(scale * 2) {
        let tok = rand_tok(rng);
        let as_xml = (iter % 2) == 1;
        let (url_multi, cs_v1, cs_v2, url_other, cs_other) = make_inline_cs_suite(rel, &tok);

        // 7A. Cross-coding ConceptMap check on multi-coding CodeableConcept with versioned system|version
        let cm_url = format!("http://example.org/fhir/{rel}/ConceptMap/venv-cm-{tok}");
        let cm = make_concept_map(
            rel,
            &cm_url,
            &url_other,
            &url_multi,
            &[
                ("HOSP", Some(("shared-a", "equivalent", "equivalent"))),
                (
                    "CLIN",
                    Some(("shared-b", "narrower", "source-is-broader-than-target")),
                ),
                ("HOME", None),
            ],
        );
        let vs_cm = make_vs(
            &format!("http://example.org/fhir/{rel}/ValueSet/venv-cm-vs-{tok}"),
            Some("1.0.0"),
            vec![json!({"system": url_other}), json!({"system": url_multi})],
            vec![],
        );

        let (src_code, src_disp, dst_code, dst_disp, pair_tag) = match iter % 3 {
            0 => ("HOSP", "Hospital", "shared-a", "Shared Alpha", "equiv"),
            1 => (
                "HOSP",
                "Hospital",
                "shared-b",
                "Shared Beta",
                "mismatch-target",
            ),
            _ => (
                "HOME",
                "Home Care",
                "only-v2",
                "Only Version Two",
                "unmapped",
            ),
        };

        let mut cm_ps = vec![
            p_res("valueSet", vs_cm),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
            p_res("tx-resource", cs_other.clone()),
            p_res("tx-resource", cm),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [
                        {
                            "system": url_other,
                            "version": "1.0.0",
                            "code": src_code,
                            "display": src_disp
                        },
                        {
                            "system": url_multi,
                            "version": "2.0.0",
                            "code": dst_code,
                            "display": dst_disp
                        }
                    ],
                    "text": "Cross-coding CM validation"
                }),
            ),
        ];
        let pin_v2 = format!("{url_multi}|2.0.0");
        let hdrs = inject_global_envelope(
            rel,
            rng,
            &mut cm_ps,
            &[("system-version", pin_v2.as_str())],
            None,
            false,
        );
        cases.push(emit_case(
            next_id(),
            format!("cm-xcoding-inline-{pair_tag}"),
            rel,
            "/ValueSet/$validate-code",
            params(cm_ps),
            as_xml,
            &hdrs,
        ));

        // 7B. Built-in ConceptMap/102 cross-coding check on R4/R5 (v2-0487 + versioned SNOMED)
        if !is_r3(rel) {
            let v2_0487 = "http://terminology.hl7.org/CodeSystem/v2-0487";
            let (v2_code, sct_code, sct_disp, tag) = if iter % 2 == 0 {
                ("ACNE", "309068002", "Specimen from skin", "match")
            } else {
                ("WB", "73211009", "Diabetes mellitus", "unmatched")
            };
            let vs_spec = make_vs(
                &format!("http://example.org/fhir/{rel}/ValueSet/venv-cm102-{tok}"),
                Some("1.0.0"),
                vec![json!({"system": v2_0487}), json!({"system": SCT})],
                vec![],
            );
            let mut cm102_ps = vec![
                p_res("valueSet", vs_spec),
                p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [
                            {
                                "system": v2_0487,
                                "code": v2_code
                            },
                            {
                                "system": SCT,
                                "version": SCT_US_2025,
                                "code": sct_code,
                                "display": sct_disp
                            }
                        ]
                    }),
                ),
            ];
            let intl_pin = format!("{SCT}|{SCT_INTL_2026}");
            let h102 = inject_global_envelope(
                rel,
                rng,
                &mut cm102_ps,
                &[("system-version", intl_pin.as_str())],
                None,
                false,
            );
            cases.push(emit_case(
                next_id(),
                format!("cm-xcoding-cm102-{tag}"),
                rel,
                "/ValueSet/$validate-code",
                params(cm102_ps),
                as_xml,
                &h102,
            ));
        }

        // 7C. $batch-validate-code mixing 4 heterogeneous nasty envelopes in one batch!
        let (loinc_code, loinc_disp) = pick_loinc(corpus, rng);
        let &(us_code, us_disp) = pick(rng, SCT_US_ONLY);
        let leaf_url = format!("http://example.org/fhir/{rel}/ValueSet/venv-batch-leaf-{tok}");
        let grp_url = format!("http://example.org/fhir/{rel}/ValueSet/venv-batch-grp-{tok}");
        let leaf_vs = make_vs(
            &leaf_url,
            Some("1.0.0"),
            vec![json!({
                "system": url_multi,
                "version": "2.0.0",
                "concept": [{"code": "only-v2"}, {"code": "shared-a"}]
            })],
            vec![],
        );
        let grp_vs = make_vs(
            &grp_url,
            Some("1.0.0"),
            vec![json!({"valueSet": [leaf_url]})],
            vec![],
        );

        let sub1 = params(vec![
            p_res("valueSet", grp_vs),
            p_res("tx-resource", leaf_vs),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
            p_canon_rel(rel, "system-version", format!("{url_multi}|1.0.0")),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [{
                        "system": url_multi,
                        "version": "2.0.0",
                        "code": "only-v2",
                        "display": "Only Version Two"
                    }]
                }),
            ),
        ]);

        let sub2 = params(vec![
            p_res(
                "valueSet",
                make_vs(
                    &format!("http://example.org/fhir/{rel}/ValueSet/venv-batch-mcc-{tok}"),
                    Some("1.0.0"),
                    vec![json!({"system": url_other})],
                    vec![],
                ),
            ),
            p_res("tx-resource", cs_other.clone()),
            p_canon_rel(rel, "system-version", format!("{SCT}|{SCT_INTL_ED}")),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [
                        {"system": url_other, "code": "HOSP", "display": "Hospital"},
                        {"system": SCT, "version": SCT_US_2025, "code": us_code, "display": us_disp}
                    ]
                }),
            ),
        ]);

        let sub3 = params(vec![
            p_res(
                "valueSet",
                make_vs(
                    &format!("http://example.org/fhir/{rel}/ValueSet/venv-batch-nm-{tok}"),
                    Some("1.0.0"),
                    vec![json!({
                        "system": url_multi,
                        "concept": [{"code": "only-v1"}]
                    })],
                    vec![],
                ),
            ),
            p_res("tx-resource", cs_v1.clone()),
            p_code("displayLanguage", "fr-LU"),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [{
                        "system": url_multi,
                        "version": "1.0.0",
                        "code": "shared-b",
                        "display": "Legacy Beta Term"
                    }]
                }),
            ),
        ]);

        let sub4 = params(vec![
            p_res(
                "valueSet",
                make_vs(
                    &format!("http://example.org/fhir/{rel}/ValueSet/venv-batch-unk-{tok}"),
                    Some("1.0.0"),
                    vec![json!({"system": LOINC}), json!({"system": ADMIN_GENDER})],
                    vec![],
                ),
            ),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [
                        {"system": UNKNOWN_SYSTEMS[0], "version": "1.0", "display": "Missing code"},
                        {"system": LOINC, "code": loinc_code, "display": loinc_disp}
                    ]
                }),
            ),
        ]);

        let batch_body = params(vec![
            p_res("validation", sub1),
            p_res("validation", sub2),
            p_res("validation", sub3),
            p_res("validation", sub4),
        ]);
        cases.push(emit_case(
            next_id(),
            "batch-validate-mixed-envelopes",
            rel,
            "/ValueSet/$batch-validate-code",
            batch_body,
            as_xml,
            &[],
        ));

        // 7D. CodeSystem/$batch-validate-code mixing unknown CS missing code + unknown version + valid
        let cs_sub1 = params(vec![p_coding(
            "coding",
            json!({"system": UNKNOWN_SYSTEMS[1], "version": "3.23"}),
        )]);
        let cs_sub2 = params(vec![
            p_res("tx-resource", cs_v1),
            p_coding(
                "coding",
                json!({
                    "system": url_multi,
                    "version": "9.9.9",
                    "code": "shared-a",
                    "display": "Shared Alpha"
                }),
            ),
            p_bool("default-to-latest-version", rng.gen_bool(1, 2)),
        ]);
        let cs_sub3 = params(vec![
            p_res("tx-resource", cs_v2),
            p_coding(
                "coding",
                json!({
                    "system": url_multi,
                    "version": "2.0.0",
                    "code": "only-v2",
                    "display": "Only Version Two"
                }),
            ),
            p_code("displayLanguage", *pick(rng, DISPLAY_LANGS)),
        ]);
        cases.push(emit_case(
            next_id(),
            "batch-cs-validate-faults",
            rel,
            "/CodeSystem/$batch-validate-code",
            params(vec![
                p_res("validation", cs_sub1),
                p_res("validation", cs_sub2),
                p_res("validation", cs_sub3),
            ]),
            !as_xml,
            &[],
        ));
    }
}

/// Generate all `validator_envelope_deep` (`venv`) differential fuzz cases for one FHIR release.
pub fn gen_validator_envelope_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let eff_scale = scale.max(1);
    let mut seq = 0usize;
    let mut next_id = || {
        seq += 1;
        format!("{FAM}-{rel}-{seq:04}")
    };

    let mut cases = Vec::new();
    gen_grouping_tree_cases(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_multi_coding_cc_cases(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_unknown_sys_ver_faults(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_non_member_display_lang_cases(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_edition_mismatch_vs_shapes(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_untagged_vs_display_lang_cases(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_conceptmap_and_batch_cases(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{generate_all, resolve_family_alias};
    use fhirsmith_next::xml::from_xml;
    use std::collections::HashSet;

    #[test]
    fn alias_and_registration_work_across_r3_r4_r5() {
        assert_eq!(resolve_family_alias("venv"), FAM);
        assert_eq!(resolve_family_alias(FAM), FAM);

        let corpus = FuzzCorpus::default();
        let releases = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let cases = generate_all(&corpus, 20270301, 2, &releases, Some(&["venv".into()]));
        assert!(
            cases.len() >= 120,
            "expected rich cross-product volume across R3/R4/R5, got {}",
            cases.len()
        );

        for rel in ["r3", "r4", "r5"] {
            let rel_cases: Vec<&FuzzCase> = cases.iter().filter(|c| c.release == rel).collect();
            assert!(
                !rel_cases.is_empty(),
                "expected generated cases for release {rel}"
            );
            let json_count = rel_cases.iter().filter(|c| c.body.is_some()).count();
            let xml_count = rel_cases.iter().filter(|c| c.raw_body.is_some()).count();
            assert!(json_count > 0, "expected JSON cases for {rel}");
            assert!(xml_count > 0, "expected XML cases for {rel}");
        }
    }

    #[test]
    fn deterministic_for_same_seed_and_distinct_for_different_seeds() {
        let corpus = FuzzCorpus::default();
        let releases = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];

        let a = generate_all(&corpus, 20270301, 2, &releases, Some(&["venv".into()]));
        let b = generate_all(&corpus, 20270301, 2, &releases, Some(&["venv".into()]));
        let c = generate_all(&corpus, 20270302, 2, &releases, Some(&["venv".into()]));

        assert_eq!(a.len(), b.len());
        for (ca, cb) in a.iter().zip(&b) {
            assert_eq!(ca.case_id, cb.case_id);
            assert_eq!(ca.subkind, cb.subkind);
            assert_eq!(ca.path, cb.path);
            assert_eq!(ca.body, cb.body);
            assert_eq!(ca.raw_body, cb.raw_body);
            assert_eq!(ca.headers, cb.headers);
        }

        let diffs = a
            .iter()
            .zip(&c)
            .filter(|(ca, cc)| ca.body != cc.body || ca.raw_body != cc.raw_body)
            .count();
        assert!(
            diffs > a.len() / 2,
            "different seeds must produce distinct envelopes ({diffs}/{})",
            a.len()
        );
    }

    #[test]
    fn all_four_axes_and_operations_are_covered_and_xml_roundtrips() {
        let corpus = FuzzCorpus::default();
        let releases = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let cases = generate_all(&corpus, 20270301, 3, &releases, Some(&["venv".into()]));

        let mut ids = HashSet::new();
        let mut subkinds = HashSet::new();
        let mut paths = HashSet::new();

        for case in &cases {
            assert!(
                ids.insert(case.case_id.clone()),
                "duplicate case_id {}",
                case.case_id
            );
            assert_eq!(case.family, FAM);
            subkinds.insert(case.subkind.as_str());
            paths.insert(case.path.as_str());

            if let Some(ref xml) = case.raw_body {
                assert_eq!(
                    case.headers.get("Content-Type").map(String::as_str),
                    Some(FHIR_XML)
                );
                assert_eq!(
                    case.headers.get("Accept").map(String::as_str),
                    Some(FHIR_XML)
                );
                let parsed = from_xml(xml, release_from_str(&case.release)).unwrap_or_else(|e| {
                    panic!(
                        "XML case {} ({}) failed to parse back: {e}\n{xml}",
                        case.case_id, case.release
                    )
                });
                assert_eq!(parsed["resourceType"], "Parameters");
                if is_r3(&case.release) {
                    assert!(
                        !xml.contains("valueCanonical"),
                        "R3 XML case {} must not use valueCanonical",
                        case.case_id
                    );
                }
            } else {
                let body = case
                    .body
                    .as_ref()
                    .expect("JSON case must carry body payload");
                assert_eq!(body["resourceType"], "Parameters");
            }
        }

        // Verify all target operations are hit
        for req_path in [
            "/ValueSet/$validate-code",
            "/CodeSystem/$validate-code",
            "/ValueSet/$expand",
            "/ValueSet/$batch-validate-code",
            "/CodeSystem/$batch-validate-code",
        ] {
            assert!(
                paths.contains(req_path),
                "missing operation path {req_path}"
            );
        }

        // Verify all 4 axes / subkind prefixes are present
        for prefix in [
            "grouping-3lvl-val-",
            "grouping-3lvl-expand-",
            "grouping-2lvl-isect-",
            "mcc-",
            "df-cs-unk-sys-nocode-",
            "df-vs-unk-sys-nocode-",
            "df-vs-unk-ver-",
            "df-cs-unk-ver-",
            "nm-inline-",
            "nm-sct-",
            "edmm-us-",
            "edmm-uk-",
            "edmm-nl-",
            "untagged-sct-",
            "untagged-inline-",
            "untagged-bcp47-",
            "cm-xcoding-inline-",
            "cm-xcoding-cm102-",
            "batch-validate-mixed-envelopes",
            "batch-cs-validate-faults",
        ] {
            assert!(
                subkinds.iter().any(|s| s.starts_with(prefix)),
                "missing axis subkind prefix `{prefix}`"
            );
        }
    }
}
