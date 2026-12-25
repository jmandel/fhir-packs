//! Invariant 2: `$expand` <-> `$validate-code` Round-Trip Consistency runner.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::fhir_params::{p_bool, p_code, p_int, p_res, p_str, p_uri, param_bool, param_str};
use crate::types::{FuzzCorpus, Rng};

use super::super::client::{
    ExpandedConcept, MetaClient, flatten_contains, has_error_issue_in_params, parse_json_body,
};
use super::super::fixtures::{
    ACT_CODE_VS, ADMIN_GENDER, ADMIN_GENDER_VS, CPT, ICD11_FOUNDATION, ICD11_MMS, LOINC,
    LOINC_SUPP_UZ, NDC, OBS_STATUS_VS, OMOP, ROLE_CODE_VS, RXNORM, SCT, UCUM_COMMON_VS, UNII,
    fixture_abstract_cs, fixture_flat_cs, fixture_hierarchical_cs, fixture_inactive_cs,
    fixture_multilang_cs, fixture_supplement_cs, inline_vs_include, spread_sample,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};

#[derive(Clone, Debug)]
struct RoundTripTarget {
    id: String,
    subkind: String,
    release: String,
    /// Parameters shared by `$expand` and `$validate-code` (`url` or `valueSet`, `tx-resource`,
    /// `activeOnly`, `displayLanguage`, etc.).
    shared_params: Vec<Value>,
    /// Extra parameters only sent to `$expand` (e.g. `count`, `excludeNested`).
    expand_only_params: Vec<Value>,
    /// Codes that MUST validate `result=false` against this ValueSet (excluded or inactive).
    negative_codes: Vec<(String, String, &'static str)>, // (system, code, reason)
    /// Max expanded concepts to sample and round-trip.
    sample_limit: usize,
}

fn build_roundtrip_targets(
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    rng: &mut Rng,
) -> Vec<RoundTripTarget> {
    let mut targets = Vec::new();
    let flat_cs = fixture_flat_cs();
    let hier_cs = fixture_hierarchical_cs();
    let inact_cs = fixture_inactive_cs();
    let abs_cs = fixture_abstract_cs();
    let ml_cs = fixture_multilang_cs();
    let supp_cs = fixture_supplement_cs();
    let sample_limit = (4 + scale * 2).min(10);

    for rel in releases {
        // 1. Inline flat with exclude
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-inline-flat-excl"),
            subkind: "inline_flat_exclude".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-flat",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![],
                        vec![json!({
                            "system": "http://example.org/fhir/CodeSystem/meta-flat",
                            "concept": [{ "code": "F03" }, { "code": "F09" }, { "code": "F12" }]
                        })],
                    ),
                ),
            ],
            expand_only_params: vec![],
            negative_codes: vec![
                (
                    "http://example.org/fhir/CodeSystem/meta-flat".into(),
                    "F03".into(),
                    "excluded",
                ),
                (
                    "http://example.org/fhir/CodeSystem/meta-flat".into(),
                    "F09".into(),
                    "excluded",
                ),
                (
                    "http://example.org/fhir/CodeSystem/meta-flat".into(),
                    "NO_SUCH_CODE".into(),
                    "unknown",
                ),
            ],
            sample_limit,
        });

        // 2. Inline hierarchical (nested expansion — tests nested children!)
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-inline-hier-nested"),
            subkind: "inline_hier_nested".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res("tx-resource", hier_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-hier",
                        "http://example.org/fhir/CodeSystem/meta-hier",
                        None,
                        vec![json!({ "property": "concept", "op": "is-a", "value": "A" })],
                        vec![],
                    ),
                ),
            ],
            expand_only_params: vec![p_bool("excludeNested", false)],
            negative_codes: vec![
                (
                    "http://example.org/fhir/CodeSystem/meta-hier".into(),
                    "B1a".into(),
                    "outside_is_a",
                ),
                (
                    "http://example.org/fhir/CodeSystem/meta-hier".into(),
                    "ROOT".into(),
                    "ancestor_outside_is_a",
                ),
            ],
            sample_limit,
        });

        // 3. Inline inactive with activeOnly=true and activeOnly=false
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-inline-inactive-ao-true"),
            subkind: "inline_inactive_activeOnly_true".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res("tx-resource", inact_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-inactive",
                        "http://example.org/fhir/CodeSystem/meta-inactive",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_bool("activeOnly", true),
            ],
            expand_only_params: vec![],
            negative_codes: vec![
                (
                    "http://example.org/fhir/CodeSystem/meta-inactive".into(),
                    "IN03".into(),
                    "inactive_with_activeOnly",
                ),
                (
                    "http://example.org/fhir/CodeSystem/meta-inactive".into(),
                    "IN06".into(),
                    "inactive_with_activeOnly",
                ),
                (
                    "http://example.org/fhir/CodeSystem/meta-inactive".into(),
                    "IN12".into(),
                    "inactive_with_activeOnly",
                ),
            ],
            sample_limit,
        });

        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-inline-inactive-ao-false"),
            subkind: "inline_inactive_activeOnly_false".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res("tx-resource", inact_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-inactive-all",
                        "http://example.org/fhir/CodeSystem/meta-inactive",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_bool("activeOnly", false),
            ],
            expand_only_params: vec![],
            negative_codes: vec![],
            sample_limit,
        });

        // 4. Inline abstract CS (abstract nodes skipped for default validate, concrete nodes pass)
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-inline-abstract"),
            subkind: "inline_abstract".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res("tx-resource", abs_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-abstract",
                        "http://example.org/fhir/CodeSystem/meta-abstract",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
            ],
            expand_only_params: vec![p_bool("excludeNested", false)],
            negative_codes: vec![],
            sample_limit,
        });

        // 5. Inline multi-language displayLanguage=de & fr
        for lang in ["de", "fr"] {
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-inline-multilang-{lang}"),
                subkind: format!("inline_multilang_{lang}"),
                release: rel.clone(),
                shared_params: vec![
                    p_res("tx-resource", ml_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-rt-ml",
                            "http://example.org/fhir/CodeSystem/meta-multilang",
                            None,
                            vec![],
                            vec![],
                        ),
                    ),
                    p_code("displayLanguage", lang),
                ],
                expand_only_params: vec![],
                negative_codes: vec![],
                sample_limit: 4,
            });
        }

        // 6. Inline supplement + displayLanguage=nl
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-inline-supplement-nl"),
            subkind: "inline_supplement_nl".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", supp_cs.clone()),
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-rt-supp",
                        "version": "1.0.0",
                        "status": "active",
                        "extension": [{
                            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                            "valueCanonical": "http://example.org/fhir/CodeSystem/meta-flat-supp-nl|1.0.0"
                        }],
                        "compose": {
                            "include": [{ "system": "http://example.org/fhir/CodeSystem/meta-flat" }]
                        }
                    }),
                ),
                p_code("displayLanguage", "nl"),
            ],
            expand_only_params: vec![],
            negative_codes: vec![],
            sample_limit: 4,
        });

        // 7. Core & THO ValueSets
        for (tag, url) in [
            ("admin_gender", ADMIN_GENDER_VS),
            ("obs_status", OBS_STATUS_VS),
            ("ucum_common", UCUM_COMMON_VS),
            ("v3_actcode", ACT_CODE_VS),
            ("v3_rolecode", ROLE_CODE_VS),
        ] {
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-core-{tag}"),
                subkind: format!("core_{tag}"),
                release: rel.clone(),
                shared_params: vec![p_uri("url", url)],
                expand_only_params: vec![p_int("count", 25)],
                negative_codes: vec![(
                    ADMIN_GENDER.into(),
                    "__BOGUS_META_CODE__".into(),
                    "unknown",
                )],
                sample_limit,
            });
        }

        // 8. Edition-backed ValueSets
        // SNOMED is-a + activeOnly + exclude
        let mut sct_neg = vec![];
        if let Some(sct_ed) = corpus.by_system.get(SCT).and_then(|v| v.first()) {
            for (c, _) in rng.sample(&sct_ed.inactive_codes, 2) {
                sct_neg.push((SCT.to_string(), c.clone(), "snomed_inactive_activeOnly"));
            }
        }
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-sct-isa-dm"),
            subkind: "snomed_is_a_activeOnly".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-sct-dm",
                        SCT,
                        None,
                        vec![json!({ "property": "concept", "op": "is-a", "value": "73211009" })],
                        vec![json!({
                            "system": SCT,
                            "concept": [{ "code": "44054006" }]
                        })],
                    ),
                ),
                p_bool("activeOnly", true),
            ],
            expand_only_params: vec![p_int("count", 20)],
            negative_codes: {
                let mut v = vec![(SCT.to_string(), "44054006".to_string(), "snomed_excluded")];
                v.extend(sct_neg);
                v
            },
            sample_limit,
        });

        // LOINC CHEM + supplement uz
        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-loinc-chem"),
            subkind: "loinc_class_chem".to_string(),
            release: rel.clone(),
            shared_params: vec![p_res(
                "valueSet",
                inline_vs_include(
                    "http://example.org/fhir/ValueSet/meta-rt-loinc",
                    LOINC,
                    None,
                    vec![json!({ "property": "CLASS", "op": "=", "value": "CHEM" })],
                    vec![],
                ),
            )],
            expand_only_params: vec![p_int("count", 20)],
            negative_codes: vec![],
            sample_limit,
        });

        targets.push(RoundTripTarget {
            id: format!("rt-{rel}-loinc-supp-uz"),
            subkind: "loinc_supplement_uz".to_string(),
            release: rel.clone(),
            shared_params: vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-rt-loinc-uz",
                        "version": "1.0.0",
                        "status": "active",
                        "extension": [{
                            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                            "valueCanonical": LOINC_SUPP_UZ
                        }],
                        "compose": {
                            "include": [{
                                "system": LOINC,
                                "version": "2.82",
                                "filter": [{ "property": "CLASS", "op": "=", "value": "CHEM" }]
                            }]
                        }
                    }),
                ),
                p_code("displayLanguage", "uz"),
            ],
            expand_only_params: vec![p_int("count", 15)],
            negative_codes: vec![],
            sample_limit: 4,
        });

        // RxNorm, ICD-11, NDC, UNII, CPT, OMOP (on R4/R5)
        if rel != "r3" || scale >= 2 {
            for (tag, sys, filters, active_only) in [
                (
                    "rxnorm_in",
                    RXNORM,
                    vec![json!({ "property": "TTY", "op": "=", "value": "IN" })],
                    false,
                ),
                ("icd11_mms", ICD11_MMS, vec![], false),
                ("icd11_foundation", ICD11_FOUNDATION, vec![], false),
                ("ndc", NDC, vec![], false),
                ("unii", UNII, vec![], false),
                (
                    "cpt",
                    CPT,
                    vec![json!({ "property": "modifier", "op": "=", "value": "false" })],
                    true,
                ),
                (
                    "omop_cond",
                    OMOP,
                    vec![json!({ "property": "domain", "op": "=", "value": "Condition" })],
                    true,
                ),
            ] {
                let mut sp = vec![p_res(
                    "valueSet",
                    inline_vs_include(
                        &format!("http://example.org/fhir/ValueSet/meta-rt-{tag}"),
                        sys,
                        None,
                        filters,
                        vec![],
                    ),
                )];
                if active_only {
                    sp.push(p_bool("activeOnly", true));
                }
                targets.push(RoundTripTarget {
                    id: format!("rt-{rel}-{tag}"),
                    subkind: tag.to_string(),
                    release: rel.clone(),
                    shared_params: sp,
                    expand_only_params: vec![p_int("count", 18)],
                    negative_codes: vec![],
                    sample_limit: 5,
                });
            }

            // Explicit compose.include.concept with override display (does $validate-code accept expanded override display?)
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-inline-override-display"),
                subkind: "inline_override_display".to_string(),
                release: rel.clone(),
                shared_params: vec![
                    p_res("tx-resource", flat_cs.clone()),
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": "http://example.org/fhir/ValueSet/meta-rt-override",
                            "version": "1.0.0",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": "http://example.org/fhir/CodeSystem/meta-flat",
                                    "concept": [
                                        { "code": "F01", "display": "Custom Override One" },
                                        { "code": "F02", "display": "Custom Override Two" },
                                        { "code": "F03" }
                                    ]
                                }]
                            }
                        }),
                    ),
                ],
                expand_only_params: vec![],
                negative_codes: vec![(
                    "http://example.org/fhir/CodeSystem/meta-flat".into(),
                    "F04".into(),
                    "not_in_listed_concepts",
                )],
                sample_limit: 5,
            });

            // Case-insensitive CodeSystem round-trip
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-inline-case-insensitive"),
                subkind: "inline_case_insensitive".to_string(),
                release: rel.clone(),
                shared_params: vec![
                    p_res(
                        "tx-resource",
                        json!({
                            "resourceType": "CodeSystem",
                            "url": "http://example.org/fhir/CodeSystem/meta-ci",
                            "version": "1.0.0",
                            "status": "active",
                            "caseSensitive": false,
                            "content": "complete",
                            "concept": [
                                { "code": "AlphaOne", "display": "Alpha One" },
                                { "code": "BetaTwo", "display": "Beta Two" },
                                { "code": "GammaThree", "display": "Gamma Three" }
                            ]
                        }),
                    ),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-rt-ci",
                            "http://example.org/fhir/CodeSystem/meta-ci",
                            None,
                            vec![],
                            vec![],
                        ),
                    ),
                ],
                expand_only_params: vec![],
                negative_codes: vec![],
                sample_limit: 5,
            });

            // All FHIR hierarchy & property filter operators:
            // is-not-a, descendent-of, descendent-leaf, generalizes, child-of, parent-of, exists, not-in
            for (tag, cs_ref, sys_url, filters, neg_code) in [
                (
                    "op_is_not_a",
                    hier_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-hier",
                    vec![json!({ "property": "concept", "op": "is-not-a", "value": "A" })],
                    "A1a",
                ),
                (
                    "op_descendent_of",
                    hier_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-hier",
                    vec![json!({ "property": "concept", "op": "descendent-of", "value": "A" })],
                    "A",
                ),
                (
                    "op_descendent_leaf",
                    hier_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-hier",
                    vec![json!({ "property": "concept", "op": "descendent-leaf", "value": "A" })],
                    "A1",
                ),
                (
                    "op_generalizes",
                    hier_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-hier",
                    vec![json!({ "property": "concept", "op": "generalizes", "value": "A1a" })],
                    "B",
                ),
                (
                    "op_child_of",
                    hier_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-hier",
                    vec![json!({ "property": "concept", "op": "child-of", "value": "A" })],
                    "A1a",
                ),
                (
                    "op_not_in",
                    flat_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-flat",
                    vec![json!({ "property": "group", "op": "not-in", "value": "odd,tri" })],
                    "F01",
                ),
                (
                    "op_multi_and",
                    flat_cs.clone(),
                    "http://example.org/fhir/CodeSystem/meta-flat",
                    vec![
                        json!({ "property": "group", "op": "=", "value": "odd" }),
                        json!({ "property": "code", "op": "regex", "value": "^F0[1-9]$" }),
                    ],
                    "F11",
                ),
            ] {
                targets.push(RoundTripTarget {
                    id: format!("rt-{rel}-{tag}"),
                    subkind: tag.to_string(),
                    release: rel.clone(),
                    shared_params: vec![
                        p_res("tx-resource", cs_ref),
                        p_res(
                            "valueSet",
                            inline_vs_include(
                                &format!("http://example.org/fhir/ValueSet/meta-rt-{tag}"),
                                sys_url,
                                None,
                                filters,
                                vec![],
                            ),
                        ),
                    ],
                    expand_only_params: vec![p_bool("excludeNested", true)],
                    negative_codes: vec![(
                        sys_url.to_string(),
                        neg_code.to_string(),
                        "filter_excluded",
                    )],
                    sample_limit: 5,
                });
            }

            // compose.inactive = false (ValueSet-level inactive exclusion without activeOnly param!)
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-compose-inactive-false"),
                subkind: "compose_inactive_false".to_string(),
                release: rel.clone(),
                shared_params: vec![
                    p_res("tx-resource", inact_cs.clone()),
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": "http://example.org/fhir/ValueSet/meta-rt-compose-inact",
                            "version": "1.0.0",
                            "status": "active",
                            "compose": {
                                "inactive": false,
                                "include": [{ "system": "http://example.org/fhir/CodeSystem/meta-inactive" }]
                            }
                        }),
                    ),
                ],
                expand_only_params: vec![],
                negative_codes: vec![
                    ("http://example.org/fhir/CodeSystem/meta-inactive".into(), "IN03".into(), "compose_inactive_false"),
                    ("http://example.org/fhir/CodeSystem/meta-inactive".into(), "IN09".into(), "compose_inactive_false"),
                ],
                sample_limit: 5,
            });

            // ValueSet intersection: include { valueSet: [VS_A, VS_B] }
            let vs_int_a = inline_vs_include(
                "http://example.org/fhir/ValueSet/meta-int-a",
                "http://example.org/fhir/CodeSystem/meta-flat",
                None,
                vec![json!({ "property": "code", "op": "regex", "value": "^F0[1-9]$" })],
                vec![],
            );
            let vs_int_b = inline_vs_include(
                "http://example.org/fhir/ValueSet/meta-int-b",
                "http://example.org/fhir/CodeSystem/meta-flat",
                None,
                vec![json!({ "property": "group", "op": "=", "value": "odd" })],
                vec![],
            );
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-vs-intersection"),
                subkind: "vs_intersection".to_string(),
                release: rel.clone(),
                shared_params: vec![
                    p_res("tx-resource", flat_cs.clone()),
                    p_res("tx-resource", vs_int_a),
                    p_res("tx-resource", vs_int_b),
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": "http://example.org/fhir/ValueSet/meta-rt-intersect",
                            "version": "1.0.0",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "valueSet": [
                                        "http://example.org/fhir/ValueSet/meta-int-a",
                                        "http://example.org/fhir/ValueSet/meta-int-b"
                                    ]
                                }]
                            }
                        }),
                    ),
                ],
                expand_only_params: vec![],
                negative_codes: vec![
                    (
                        "http://example.org/fhir/CodeSystem/meta-flat".into(),
                        "F02".into(),
                        "only_in_vs_a",
                    ),
                    (
                        "http://example.org/fhir/CodeSystem/meta-flat".into(),
                        "F11".into(),
                        "only_in_vs_b",
                    ),
                ],
                sample_limit: 5,
            });

            // compose.exclude by filter (concept is-a A1)
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-exclude-by-filter"),
                subkind: "exclude_by_filter".to_string(),
                release: rel.clone(),
                shared_params: vec![
                    p_res("tx-resource", hier_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-rt-excl-filt",
                            "http://example.org/fhir/CodeSystem/meta-hier",
                            None,
                            vec![],
                            vec![json!({
                                "system": "http://example.org/fhir/CodeSystem/meta-hier",
                                "filter": [{ "property": "concept", "op": "is-a", "value": "A1" }]
                            })],
                        ),
                    ),
                ],
                expand_only_params: vec![p_bool("excludeNested", true)],
                negative_codes: vec![
                    (
                        "http://example.org/fhir/CodeSystem/meta-hier".into(),
                        "A1".into(),
                        "excluded_by_filter",
                    ),
                    (
                        "http://example.org/fhir/CodeSystem/meta-hier".into(),
                        "A1a".into(),
                        "excluded_by_filter",
                    ),
                ],
                sample_limit: 5,
            });

            // SNOMED ECL with attribute refinement (< 404684003 : 363698007 = 80891009, heart findings)
            targets.push(RoundTripTarget {
                id: format!("rt-{rel}-sct-ecl-refinement"),
                subkind: "snomed_ecl_refinement".to_string(),
                release: rel.clone(),
                shared_params: vec![p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rt-sct-ecl",
                        SCT,
                        None,
                        vec![json!({
                            "property": "constraint",
                            "op": "=",
                            "value": "< 404684003 : 363698007 = 80891009"
                        })],
                        vec![],
                    ),
                )],
                expand_only_params: vec![p_int("count", 15)],
                negative_codes: vec![],
                sample_limit: 5,
            });
        }
    }

    targets
}

async fn validate_one_roundtrip(
    client: &MetaClient,
    base_url: &str,
    target: &RoundTripTarget,
    concept: &ExpandedConcept,
    with_display: bool,
) -> Result<(), (String, Value)> {
    let mut params = target.shared_params.clone();
    params.push(p_uri("system", &concept.system));
    params.push(p_code("code", &concept.code));
    if !concept.version.is_empty() {
        params.push(p_str("systemVersion", &concept.version));
    }
    if with_display && let Some(ref d) = concept.display {
        params.push(p_str("display", d));
    }
    let resp = client
        .post_params(
            base_url,
            &target.release,
            "/ValueSet/$validate-code",
            params.clone(),
            BTreeMap::new(),
        )
        .await;
    let body = parse_json_body(&resp).map_err(|e| (e, json!({ "status": resp.status })))?;
    if resp.status != 200 {
        return Err((
            format!(
                "$validate-code returned HTTP {} for expanded concept ({}|{})",
                resp.status, concept.system, concept.code
            ),
            json!({ "status": resp.status, "concept": concept, "body": body }),
        ));
    }
    let ok = param_bool(&body, "result");
    if ok != Some(true) {
        let msg = param_str(&body, "message").unwrap_or("");
        return Err((
            format!(
                "round-trip failed (with_display={with_display}): expanded concept {}|{} (display={:?}) validated result={ok:?}, msg={:?}",
                concept.system, concept.code, concept.display, msg
            ),
            json!({ "concept": concept, "with_display": with_display, "response": body }),
        ));
    }
    if with_display && let Some(err_issue) = has_error_issue_in_params(&body) {
        return Err((
            format!(
                "display round-trip returned result=true but error issue for {}|{} ({:?}): {err_issue}",
                concept.system, concept.code, concept.display
            ),
            json!({ "concept": concept, "response": body }),
        ));
    }
    Ok(())
}

async fn validate_one_negative(
    client: &MetaClient,
    base_url: &str,
    target: &RoundTripTarget,
    system: &str,
    code: &str,
    reason: &str,
) -> Result<(), (String, Value)> {
    let mut params = target.shared_params.clone();
    params.push(p_uri("system", system));
    params.push(p_code("code", code));
    let resp = client
        .post_params(
            base_url,
            &target.release,
            "/ValueSet/$validate-code",
            params,
            BTreeMap::new(),
        )
        .await;
    let body = parse_json_body(&resp).map_err(|e| (e, json!({ "status": resp.status })))?;
    if resp.status != 200 {
        return Err((
            format!(
                "negative $validate-code ({reason}) returned HTTP {}",
                resp.status
            ),
            json!({ "status": resp.status, "system": system, "code": code, "body": body }),
        ));
    }
    let ok = param_bool(&body, "result");
    if ok != Some(false) {
        return Err((
            format!(
                "negative check failed ({reason}): {system}|{code} expected result=false, got {ok:?}"
            ),
            json!({ "system": system, "code": code, "reason": reason, "response": body }),
        ));
    }
    Ok(())
}

pub(in crate::metamorphic) async fn run_expand_validate_roundtrip(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    seed: u64,
) -> Vec<MetaCheckResult> {
    let mut rng = Rng::seed(seed ^ 0x2222_3333);
    let targets = build_roundtrip_targets(releases, corpus, scale, &mut rng);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for target in targets {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&target.release);
            let js_url = client.cfg.js_release_url(&target.release);

            let mut exp_params = target.shared_params.clone();
            exp_params.extend(target.expand_only_params.clone());
            let exp_resp = client
                .post_params(
                    &rust_url,
                    &target.release,
                    "/ValueSet/$expand",
                    exp_params,
                    BTreeMap::new(),
                )
                .await;
            let exp_json = match parse_json_body(&exp_resp) {
                Ok(v)
                    if exp_resp.status == 200
                        && v.get("resourceType").and_then(Value::as_str) == Some("ValueSet") =>
                {
                    v
                }
                _ => return Some(Vec::new()), // edition/vs not loaded on this server
            };

            let all_concepts = flatten_contains(&exp_json);
            let non_abstract: Vec<ExpandedConcept> = all_concepts
                .iter()
                .filter(|c| !c.is_abstract && !c.code.is_empty() && !c.system.is_empty())
                .cloned()
                .collect();
            let sampled = spread_sample(&non_abstract, target.sample_limit);
            let mut out = Vec::new();

            for (idx, concept) in sampled.iter().enumerate() {
                // Check without display
                let cid_code = format!("{}-c{idx}-code", target.id);
                match validate_one_roundtrip(&client, &rust_url, &target, concept, false).await {
                    Ok(()) => out.push(MetaCheckResult::pass(
                        cid_code,
                        InvariantKind::ExpandValidateRoundTrip,
                        &target.subkind,
                        &target.release,
                    )),
                    Err((msg, details)) => {
                        let js_res = if let Some(ref ju) = js_url {
                            Some(validate_one_roundtrip(&client, ju, &target, concept, false).await)
                        } else {
                            None
                        };
                        let mut r = MetaCheckResult::fail(
                            cid_code,
                            InvariantKind::ExpandValidateRoundTrip,
                            &target.subkind,
                            &target.release,
                            msg.clone(),
                            details,
                        );
                        r.js_cross_check =
                            classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                        out.push(r);
                    }
                }

                // Check with returned display (when non-empty)
                if concept.display.as_deref().is_some_and(|d| !d.is_empty()) {
                    let cid_disp = format!("{}-c{idx}-disp", target.id);
                    match validate_one_roundtrip(&client, &rust_url, &target, concept, true).await {
                        Ok(()) => out.push(MetaCheckResult::pass(
                            cid_disp,
                            InvariantKind::ExpandValidateRoundTrip,
                            format!("{}_display", target.subkind),
                            &target.release,
                        )),
                        Err((msg, details)) => {
                            let js_res = if let Some(ref ju) = js_url {
                                Some(
                                    validate_one_roundtrip(&client, ju, &target, concept, true)
                                        .await,
                                )
                            } else {
                                None
                            };
                            let mut r = MetaCheckResult::fail(
                                cid_disp,
                                InvariantKind::ExpandValidateRoundTrip,
                                format!("{}_display", target.subkind),
                                &target.release,
                                msg.clone(),
                                details,
                            );
                            r.js_cross_check =
                                classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                            out.push(r);
                        }
                    }
                }
            }

            // Also verify abstract concepts reject when abstract=false
            for (idx, abs_c) in all_concepts
                .iter()
                .filter(|c| c.is_abstract && !c.code.is_empty() && !c.system.is_empty())
                .take(2)
                .enumerate()
            {
                let mut neg_target = target.clone();
                neg_target.shared_params.push(p_bool("abstract", false));
                let cid = format!("{}-abs{idx}", target.id);
                match validate_one_negative(
                    &client,
                    &rust_url,
                    &neg_target,
                    &abs_c.system,
                    &abs_c.code,
                    "abstract_disallowed",
                )
                .await
                {
                    Ok(()) => out.push(MetaCheckResult::pass(
                        cid,
                        InvariantKind::ExpandValidateRoundTrip,
                        format!("{}_abstract_reject", target.subkind),
                        &target.release,
                    )),
                    Err((msg, details)) => {
                        let js_res = if let Some(ref ju) = js_url {
                            Some(
                                validate_one_negative(
                                    &client,
                                    ju,
                                    &neg_target,
                                    &abs_c.system,
                                    &abs_c.code,
                                    "abstract_disallowed",
                                )
                                .await,
                            )
                        } else {
                            None
                        };
                        let mut r = MetaCheckResult::fail(
                            cid,
                            InvariantKind::ExpandValidateRoundTrip,
                            format!("{}_abstract_reject", target.subkind),
                            &target.release,
                            msg.clone(),
                            details,
                        );
                        r.js_cross_check =
                            classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                        out.push(r);
                    }
                }
            }

            // Negative checks (excluded / inactive / unknown)
            for (idx, (sys, code, reason)) in target.negative_codes.iter().enumerate() {
                let cid = format!("{}-neg{idx}", target.id);
                match validate_one_negative(&client, &rust_url, &target, sys, code, reason).await {
                    Ok(()) => out.push(MetaCheckResult::pass(
                        cid,
                        InvariantKind::ExpandValidateRoundTrip,
                        format!("{}_{reason}", target.subkind),
                        &target.release,
                    )),
                    Err((msg, details)) => {
                        let js_res = if let Some(ref ju) = js_url {
                            Some(
                                validate_one_negative(&client, ju, &target, sys, code, reason)
                                    .await,
                            )
                        } else {
                            None
                        };
                        let mut r = MetaCheckResult::fail(
                            cid,
                            InvariantKind::ExpandValidateRoundTrip,
                            format!("{}_{reason}", target.subkind),
                            &target.release,
                            msg.clone(),
                            details,
                        );
                        r.js_cross_check =
                            classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                        out.push(r);
                    }
                }
            }

            Some(out)
        });
    }

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(batch)) = res {
            results.extend(batch);
        }
    }
    results.extend(super::versioned::run(client, releases).await);
    results
}
