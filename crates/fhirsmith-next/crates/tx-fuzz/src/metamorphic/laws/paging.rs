//! Invariant 1: Paging Stitch Invariant runner.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::truncate_chars;
use crate::fhir_params::{p_bool, p_code, p_int, p_res, p_str, p_uri};
use crate::types::{FuzzCorpus, Rng};

use super::super::client::{
    MetaClient, expansion_offset, expansion_total, flatten_contains, parse_json_body,
};
use super::super::fixtures::{
    ACT_CODE_VS, CPT, ICD11_MMS, LOINC, LOINC_SUPP_UZ, NDC, OBS_STATUS_VS, OMOP, PAGE_SIZES,
    RXNORM, SCT, UCUM_COMMON_VS, UNII, fixture_abstract_cs, fixture_dag_cs, fixture_flat_cs,
    fixture_hierarchical_cs, fixture_inactive_cs, fixture_multilang_cs, fixture_supplement_cs,
    inline_vs_include,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::verify_paging_stitch;

#[derive(Clone, Debug)]
struct PagingTarget {
    id: String,
    subkind: String,
    release: String,
    /// Base `Parameters.parameter` entries (excluding `offset` / `count`).
    base_params: Vec<Value>,
    /// True if ValueSet is potentially huge (start with bounded window `offset=0, count=window`).
    huge: bool,
    /// Window size when `huge == true`.
    window: usize,
    /// Whether `excludeNested=false` is in effect (baseline may be hierarchical tree while pages are flat).
    nested_mode: bool,
    /// Page sizes to test against this target.
    page_sizes: Vec<usize>,
}

fn build_paging_targets(
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    rng: &mut Rng,
) -> Vec<PagingTarget> {
    let mut targets = Vec::new();
    let flat_cs = fixture_flat_cs();
    let hier_cs = fixture_hierarchical_cs();
    let dag_cs = fixture_dag_cs();
    let inact_cs = fixture_inactive_cs();
    let abs_cs = fixture_abstract_cs();
    let ml_cs = fixture_multilang_cs();
    let supp_cs = fixture_supplement_cs();

    let pick_ks = |full: bool| -> Vec<usize> {
        if full {
            PAGE_SIZES.to_vec()
        } else {
            vec![1, 3, 7, 13]
        }
    };

    for rel in releases {
        // 1. Inline flat CS
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-flat"),
            subkind: "inline_flat".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-flat",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: pick_ks(rel == "r4"),
        });

        // 2. Inline hierarchical CS — both excludeNested=true and excludeNested=false
        for exclude_nested in [true, false] {
            targets.push(PagingTarget {
                id: format!(
                    "pg-{rel}-inline-hier-{}",
                    if exclude_nested { "flat" } else { "nested" }
                ),
                subkind: if exclude_nested {
                    "inline_hier_excludeNested_true"
                } else {
                    "inline_hier_excludeNested_false"
                }
                .to_string(),
                release: rel.clone(),
                base_params: vec![
                    p_res("tx-resource", hier_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-hier",
                            "http://example.org/fhir/CodeSystem/meta-hier",
                            None,
                            vec![],
                            vec![],
                        ),
                    ),
                    p_bool("excludeNested", exclude_nested),
                ],
                huge: false,
                window: 30,
                nested_mode: !exclude_nested,
                page_sizes: pick_ks(rel == "r4"),
            });
        }

        // 3. Inline DAG with `is-a` and `descendent-of` filters
        for (op, val) in [("is-a", "LEFT"), ("descendent-of", "TOP")] {
            targets.push(PagingTarget {
                id: format!("pg-{rel}-inline-dag-{op}"),
                subkind: format!("inline_dag_{op}"),
                release: rel.clone(),
                base_params: vec![
                    p_res("tx-resource", dag_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            &format!("http://example.org/fhir/ValueSet/meta-dag-{op}"),
                            "http://example.org/fhir/CodeSystem/meta-dag",
                            None,
                            vec![json!({ "property": "concept", "op": op, "value": val })],
                            vec![],
                        ),
                    ),
                    p_bool("excludeNested", true),
                ],
                huge: false,
                window: 30,
                nested_mode: false,
                page_sizes: vec![1, 2, 3, 5],
            });
        }

        // 4. Inline inactive CS with activeOnly=true and activeOnly=false
        for active_only in [true, false] {
            targets.push(PagingTarget {
                id: format!("pg-{rel}-inline-inactive-ao-{active_only}"),
                subkind: format!("inline_inactive_activeOnly_{active_only}"),
                release: rel.clone(),
                base_params: vec![
                    p_res("tx-resource", inact_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-inactive",
                            "http://example.org/fhir/CodeSystem/meta-inactive",
                            None,
                            vec![],
                            vec![],
                        ),
                    ),
                    p_bool("activeOnly", active_only),
                ],
                huge: false,
                window: 30,
                nested_mode: false,
                page_sizes: vec![1, 2, 5, 7],
            });
        }

        // 5. Inline abstract CS with excludeNotForUI=true/false
        for exclude_nfu in [true, false] {
            targets.push(PagingTarget {
                id: format!("pg-{rel}-inline-abstract-nfu-{exclude_nfu}"),
                subkind: format!("inline_abstract_excludeNotForUI_{exclude_nfu}"),
                release: rel.clone(),
                base_params: vec![
                    p_res("tx-resource", abs_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-abstract",
                            "http://example.org/fhir/CodeSystem/meta-abstract",
                            None,
                            vec![],
                            vec![],
                        ),
                    ),
                    p_bool("excludeNested", true),
                    p_bool("excludeNotForUI", exclude_nfu),
                ],
                huge: false,
                window: 30,
                nested_mode: false,
                page_sizes: vec![1, 2, 3, 5],
            });
        }

        // 6. Inline multi-language designations
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-multilang-de"),
            subkind: "inline_multilang_de".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", ml_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-multilang",
                        "http://example.org/fhir/CodeSystem/meta-multilang",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_code("displayLanguage", "de"),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 3, 5],
        });

        // 7. Inline supplement + displayLanguage
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-supplement-nl"),
            subkind: "inline_supplement_nl".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", supp_cs.clone()),
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-flat-supp",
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
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![2, 5, 7],
        });

        // 8. Inline filters: `=`, `in`, `regex`, and `compose.exclude`
        for (tag, filters, excludes) in [
            (
                "eq",
                vec![json!({ "property": "group", "op": "=", "value": "odd" })],
                vec![],
            ),
            (
                "in",
                vec![json!({ "property": "group", "op": "in", "value": "even,tri" })],
                vec![],
            ),
            (
                "regex",
                vec![json!({ "property": "code", "op": "regex", "value": "^F0[1-9]$" })],
                vec![],
            ),
            (
                "exclude",
                vec![],
                vec![json!({
                    "system": "http://example.org/fhir/CodeSystem/meta-flat",
                    "concept": [
                        { "code": "F02" },
                        { "code": "F05" },
                        { "code": "F10" },
                        { "code": "F15" }
                    ]
                })],
            ),
        ] {
            targets.push(PagingTarget {
                id: format!("pg-{rel}-inline-filter-{tag}"),
                subkind: format!("inline_filter_{tag}"),
                release: rel.clone(),
                base_params: vec![
                    p_res("tx-resource", flat_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            &format!("http://example.org/fhir/ValueSet/meta-flat-{tag}"),
                            "http://example.org/fhir/CodeSystem/meta-flat",
                            None,
                            filters,
                            excludes,
                        ),
                    ),
                ],
                huge: false,
                window: 30,
                nested_mode: false,
                page_sizes: vec![1, 2, 3, 5],
            });
        }

        // 9. Inline text filter
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-text-filter"),
            subkind: "inline_text_filter".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-flat-txt",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_str("filter", "even"),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 2, 3],
        });

        // 10. Core / THO ValueSets
        targets.push(PagingTarget {
            id: format!("pg-{rel}-core-obs-status"),
            subkind: "core_observation_status".to_string(),
            release: rel.clone(),
            base_params: vec![p_uri("url", OBS_STATUS_VS)],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 2, 3, 5],
        });
        targets.push(PagingTarget {
            id: format!("pg-{rel}-core-ucum-common"),
            subkind: "core_ucum_common".to_string(),
            release: rel.clone(),
            base_params: vec![p_uri("url", UCUM_COMMON_VS)],
            huge: true,
            window: 30,
            nested_mode: false,
            page_sizes: vec![2, 5, 7, 13],
        });
        for exclude_nested in [true, false] {
            targets.push(PagingTarget {
                id: format!(
                    "pg-{rel}-tho-actcode-{}",
                    if exclude_nested { "flat" } else { "nested" }
                ),
                subkind: if exclude_nested {
                    "tho_actcode_excludeNested_true"
                } else {
                    "tho_actcode_excludeNested_false"
                }
                .to_string(),
                release: rel.clone(),
                base_params: vec![
                    p_uri("url", ACT_CODE_VS),
                    p_bool("excludeNested", exclude_nested),
                ],
                huge: true,
                window: 28,
                nested_mode: !exclude_nested,
                page_sizes: vec![2, 5, 7, 13],
            });
        }
    }

    // 11. Edition-backed ValueSets (run primarily on R4, plus R5/R3 subset scaled by `scale`)
    let edition_releases: Vec<String> = if releases.iter().any(|r| r == "r4") {
        let mut er = vec!["r4".to_string()];
        if scale >= 2 && releases.iter().any(|r| r == "r5") {
            er.push("r5".to_string());
        }
        er
    } else {
        releases.iter().take(1).cloned().collect()
    };

    for rel in &edition_releases {
        // SNOMED CT: is-a, descendent-of, activeOnly, excludeNested, refset `in`, displayLanguage
        let sct_roots = [
            ("73211009", "diabetes"),
            ("22298006", "mi"),
            ("44054006", "t2dm"),
        ];
        for (code, tag) in sct_roots {
            targets.push(PagingTarget {
                id: format!("pg-{rel}-sct-isa-{tag}"),
                subkind: format!("snomed_is_a_{tag}"),
                release: rel.clone(),
                base_params: vec![
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            &format!("http://example.org/fhir/ValueSet/meta-sct-isa-{tag}"),
                            SCT,
                            None,
                            vec![json!({ "property": "concept", "op": "is-a", "value": code })],
                            vec![],
                        ),
                    ),
                    p_bool("excludeNested", true),
                ],
                huge: true,
                window: 25,
                nested_mode: false,
                page_sizes: vec![2, 5, 7, 13],
            });
        }
        targets.push(PagingTarget {
            id: format!("pg-{rel}-sct-desc-of-dm"),
            subkind: "snomed_descendent_of".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-sct-desc-dm",
                        SCT,
                        None,
                        vec![json!({ "property": "concept", "op": "descendent-of", "value": "73211009" })],
                        vec![],
                    ),
                ),
                p_bool("excludeNested", true),
                p_bool("activeOnly", true),
            ],
            huge: true,
            window: 24,
            nested_mode: false,
            page_sizes: vec![3, 7, 13],
        });
        targets.push(PagingTarget {
            id: format!("pg-{rel}-sct-ecl"),
            subkind: "snomed_ecl_constraint".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-sct-ecl",
                        SCT,
                        None,
                        vec![
                            json!({ "property": "constraint", "op": "=", "value": "<< 44054006" }),
                        ],
                        vec![],
                    ),
                ),
                p_bool("excludeNested", true),
            ],
            huge: true,
            window: 24,
            nested_mode: false,
            page_sizes: vec![2, 5, 13],
        });
        // Sampled SNOMED refset
        if let Some(sct_ed) = corpus.by_system.get(SCT).and_then(|v| v.first()) {
            if let Some(refset) = rng.choose(&sct_ed.refsets) {
                targets.push(PagingTarget {
                    id: format!("pg-{rel}-sct-refset"),
                    subkind: "snomed_refset_in".to_string(),
                    release: rel.clone(),
                    base_params: vec![
                        p_res(
                            "valueSet",
                            inline_vs_include(
                                "http://example.org/fhir/ValueSet/meta-sct-refset",
                                SCT,
                                None,
                                vec![json!({ "property": "concept", "op": "in", "value": refset })],
                                vec![],
                            ),
                        ),
                        p_bool("excludeNested", true),
                    ],
                    huge: true,
                    window: 24,
                    nested_mode: false,
                    page_sizes: vec![3, 7, 13],
                });
            }
            if let Some(word) = rng.choose(&sct_ed.words) {
                targets.push(PagingTarget {
                    id: format!("pg-{rel}-sct-text-filter"),
                    subkind: "snomed_text_filter".to_string(),
                    release: rel.clone(),
                    base_params: vec![
                        p_res(
                            "valueSet",
                            inline_vs_include(
                                "http://example.org/fhir/ValueSet/meta-sct-txt",
                                SCT,
                                None,
                                vec![json!({ "property": "concept", "op": "is-a", "value": "404684003" })],
                                vec![],
                            ),
                        ),
                        p_str("filter", word),
                        p_bool("excludeNested", true),
                    ],
                    huge: true,
                    window: 20,
                    nested_mode: false,
                    page_sizes: vec![2, 5, 7],
                });
            }
        }

        // LOINC: `=`, `regex`, `in` answer list, `is-a` Part, supplement `uz`
        targets.push(PagingTarget {
            id: format!("pg-{rel}-loinc-eq-class"),
            subkind: "loinc_eq_class".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-loinc-chem",
                        LOINC,
                        None,
                        vec![json!({ "property": "CLASS", "op": "=", "value": "CHEM" })],
                        vec![],
                    ),
                ),
                p_bool("excludeNested", true),
            ],
            huge: true,
            window: 25,
            nested_mode: false,
            page_sizes: vec![2, 5, 7, 13],
        });
        targets.push(PagingTarget {
            id: format!("pg-{rel}-loinc-regex"),
            subkind: "loinc_regex".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-loinc-regex",
                        LOINC,
                        None,
                        vec![json!({ "property": "SCALE_TYP", "op": "regex", "value": "^(Qn|Ord)$" })],
                        vec![],
                    ),
                ),
                p_bool("excludeNested", true),
            ],
            huge: true,
            window: 24,
            nested_mode: false,
            page_sizes: vec![3, 7, 13],
        });
        if let Some(loinc_ed) = corpus.by_system.get(LOINC).and_then(|v| v.first()) {
            if let Some(ll) = rng.choose(&loinc_ed.answer_lists) {
                targets.push(PagingTarget {
                    id: format!("pg-{rel}-loinc-ll-in"),
                    subkind: "loinc_answer_list_in".to_string(),
                    release: rel.clone(),
                    base_params: vec![
                        p_res(
                            "valueSet",
                            inline_vs_include(
                                "http://example.org/fhir/ValueSet/meta-loinc-ll",
                                LOINC,
                                None,
                                vec![json!({ "property": "LIST", "op": "=", "value": ll })],
                                vec![],
                            ),
                        ),
                        p_bool("excludeNested", true),
                    ],
                    huge: false,
                    window: 25,
                    nested_mode: false,
                    page_sizes: vec![1, 2, 5],
                });
            }
            if let Some(lp) = rng.choose(&loinc_ed.loinc_parts) {
                targets.push(PagingTarget {
                    id: format!("pg-{rel}-loinc-part-isa"),
                    subkind: "loinc_part_is_a".to_string(),
                    release: rel.clone(),
                    base_params: vec![
                        p_res(
                            "valueSet",
                            inline_vs_include(
                                "http://example.org/fhir/ValueSet/meta-loinc-lp",
                                LOINC,
                                None,
                                vec![json!({ "property": "ancestor", "op": "=", "value": lp })],
                                vec![],
                            ),
                        ),
                        p_bool("excludeNested", true),
                    ],
                    huge: true,
                    window: 20,
                    nested_mode: false,
                    page_sizes: vec![2, 5, 7],
                });
            }
        }
        // LOINC Uzbek global supplement + displayLanguage=uz
        targets.push(PagingTarget {
            id: format!("pg-{rel}-loinc-supp-uz"),
            subkind: "loinc_supplement_uz".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-loinc-uz",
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
                p_bool("excludeNested", true),
            ],
            huge: true,
            window: 20,
            nested_mode: false,
            page_sizes: vec![3, 7],
        });

        // RxNorm
        targets.push(PagingTarget {
            id: format!("pg-{rel}-rxnorm-tty-in"),
            subkind: "rxnorm_tty_in".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-rxnorm-in",
                        RXNORM,
                        None,
                        vec![json!({ "property": "TTY", "op": "=", "value": "IN" })],
                        vec![],
                    ),
                ),
                p_bool("excludeNested", true),
            ],
            huge: true,
            window: 25,
            nested_mode: false,
            page_sizes: vec![2, 5, 7, 13],
        });

        // ICD-11 MMS (flat + nested)
        if let Some(icd_ed) = corpus.by_system.get(ICD11_MMS).and_then(|v| v.first())
            && let Some((parent, _)) = rng.choose(&icd_ed.parent_child)
        {
            for exclude_nested in [true, false] {
                targets.push(PagingTarget {
                    id: format!(
                        "pg-{rel}-icd11-mms-isa-{}",
                        if exclude_nested { "flat" } else { "nested" }
                    ),
                    subkind: format!("icd11_mms_is_a_excludeNested_{exclude_nested}"),
                    release: rel.clone(),
                    base_params: vec![
                        p_res(
                            "valueSet",
                            inline_vs_include(
                                "http://example.org/fhir/ValueSet/meta-icd11-mms",
                                ICD11_MMS,
                                None,
                                vec![
                                    json!({ "property": "concept", "op": "is-a", "value": parent }),
                                ],
                                vec![],
                            ),
                        ),
                        p_bool("excludeNested", exclude_nested),
                    ],
                    huge: true,
                    window: 24,
                    nested_mode: !exclude_nested,
                    page_sizes: vec![2, 5, 7],
                });
            }
        }

        // NDC
        targets.push(PagingTarget {
            id: format!("pg-{rel}-ndc-filter"),
            subkind: "ndc_text_filter".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-ndc",
                        NDC,
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_str("filter", "tablet"),
            ],
            huge: true,
            window: 24,
            nested_mode: false,
            page_sizes: vec![3, 7, 13],
        });

        // UNII
        targets.push(PagingTarget {
            id: format!("pg-{rel}-unii-filter"),
            subkind: "unii_text_filter".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-unii",
                        UNII,
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_str("filter", "sodium"),
            ],
            huge: true,
            window: 24,
            nested_mode: false,
            page_sizes: vec![3, 7, 13],
        });

        // CPT (activeOnly true/false)
        for active_only in [true, false] {
            targets.push(PagingTarget {
                id: format!("pg-{rel}-cpt-ao-{active_only}"),
                subkind: format!("cpt_activeOnly_{active_only}"),
                release: rel.clone(),
                base_params: vec![
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-cpt",
                            CPT,
                            None,
                            vec![json!({ "property": "modifier", "op": "=", "value": "false" })],
                            vec![],
                        ),
                    ),
                    p_bool("activeOnly", active_only),
                ],
                huge: true,
                window: 25,
                nested_mode: false,
                page_sizes: vec![2, 5, 7, 13],
            });
        }

        // OMOP: filtered by domain (whole-system OMOP refuses with HTTP 500 in both Rust & JS)
        targets.push(PagingTarget {
            id: format!("pg-{rel}-omop-domain-cond"),
            subkind: "omop_domain_condition".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-omop-cond",
                        OMOP,
                        None,
                        vec![json!({ "property": "domain", "op": "=", "value": "Condition" })],
                        vec![],
                    ),
                ),
                p_bool("activeOnly", true),
            ],
            huge: true,
            window: 24,
            nested_mode: false,
            page_sizes: vec![2, 5, 7, 13],
        });

        // Multi-include union with overlapping codes & explicit concept list + filter
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-multi-include-overlap"),
            subkind: "inline_multi_include_overlap".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", ml_cs.clone()),
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-multi-inc",
                        "version": "1.0.0",
                        "status": "active",
                        "compose": {
                            "include": [
                                {
                                    "system": "http://example.org/fhir/CodeSystem/meta-flat",
                                    "filter": [{ "property": "group", "op": "=", "value": "odd" }]
                                },
                                {
                                    "system": "http://example.org/fhir/CodeSystem/meta-flat",
                                    "concept": [
                                        { "code": "F01" },
                                        { "code": "F02" },
                                        { "code": "F04" },
                                        { "code": "F06" }
                                    ]
                                },
                                {
                                    "system": "http://example.org/fhir/CodeSystem/meta-multilang",
                                    "concept": [
                                        { "code": "ML01" },
                                        { "code": "ML02" },
                                        { "code": "ML03" }
                                    ]
                                }
                            ]
                        }
                    }),
                ),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 2, 3, 5, 7],
        });

        // Imported ValueSet + Excluded ValueSet
        let imported_vs = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-imported-sub",
            "http://example.org/fhir/CodeSystem/meta-flat",
            None,
            vec![json!({ "property": "group", "op": "in", "value": "odd,even" })],
            vec![],
        );
        let excluded_vs = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-excluded-sub",
            "http://example.org/fhir/CodeSystem/meta-flat",
            None,
            vec![json!({ "property": "group", "op": "=", "value": "even" })],
            vec![],
        );
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-import-exclude-vs"),
            subkind: "inline_import_exclude_vs".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", imported_vs),
                p_res("tx-resource", excluded_vs),
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-import-excl",
                        "version": "1.0.0",
                        "status": "active",
                        "compose": {
                            "include": [{ "valueSet": ["http://example.org/fhir/ValueSet/meta-imported-sub"] }],
                            "exclude": [{ "valueSet": ["http://example.org/fhir/ValueSet/meta-excluded-sub"] }]
                        }
                    }),
                ),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 2, 3, 5],
        });

        // Pre-expanded stored ValueSet (both flat & hierarchical!)
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-stored-expansion"),
            subkind: "inline_stored_expansion".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-stored-exp",
                        "version": "1.0.0",
                        "status": "active",
                        "expansion": {
                            "timestamp": "2026-01-01T00:00:00Z",
                            "total": 9,
                            "contains": [
                                { "system": "http://example.org/cs", "code": "S1", "display": "Stored 1" },
                                { "system": "http://example.org/cs", "code": "S2", "display": "Stored 2" },
                                { "system": "http://example.org/cs", "code": "S3", "display": "Stored 3" },
                                { "system": "http://example.org/cs", "code": "S4", "display": "Stored 4" },
                                { "system": "http://example.org/cs", "code": "S5", "display": "Stored 5" },
                                { "system": "http://example.org/cs", "code": "S6", "display": "Stored 6" },
                                { "system": "http://example.org/cs", "code": "S7", "display": "Stored 7" },
                                { "system": "http://example.org/cs", "code": "S8", "display": "Stored 8" },
                                { "system": "http://example.org/cs", "code": "S9", "display": "Stored 9" }
                            ]
                        }
                    }),
                ),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 2, 3, 5, 7],
        });

        // includeDesignations=true + property=* paging
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-desig-props"),
            subkind: "inline_designations_and_props".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-flat-props",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_bool("includeDesignations", true),
                p_code("property", "*"),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![2, 5, 7],
        });

        // Multi-parent DAG with excludeNested=false (nested baseline vs flat paged!)
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-dag-nested"),
            subkind: "inline_dag_excludeNested_false".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", dag_cs.clone()),
                p_res(
                    "valueSet",
                    inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-dag-all",
                        "http://example.org/fhir/CodeSystem/meta-dag",
                        None,
                        vec![],
                        vec![],
                    ),
                ),
                p_bool("excludeNested", false),
            ],
            huge: false,
            window: 30,
            nested_mode: true,
            page_sizes: vec![1, 2, 3, 5],
        });

        // Hierarchical CS with compose.exclude removing parent node `A` while keeping children!
        for exclude_nested in [true, false] {
            targets.push(PagingTarget {
                id: format!(
                    "pg-{rel}-inline-hier-excl-parent-{}",
                    if exclude_nested { "flat" } else { "nested" }
                ),
                subkind: format!("inline_hier_exclude_parent_en_{exclude_nested}"),
                release: rel.clone(),
                base_params: vec![
                    p_res("tx-resource", hier_cs.clone()),
                    p_res(
                        "valueSet",
                        inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-hier-excl-p",
                            "http://example.org/fhir/CodeSystem/meta-hier",
                            None,
                            vec![],
                            vec![json!({
                                "system": "http://example.org/fhir/CodeSystem/meta-hier",
                                "concept": [{ "code": "A" }, { "code": "B1" }]
                            })],
                        ),
                    ),
                    p_bool("excludeNested", exclude_nested),
                ],
                huge: false,
                window: 30,
                nested_mode: !exclude_nested,
                page_sizes: vec![1, 2, 3, 5, 7],
            });
        }

        // Pre-expanded HIERARCHICAL stored ValueSet (3 levels deep + abstract grouping node)
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-stored-hier-expansion"),
            subkind: "inline_stored_hier_expansion".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-stored-hier",
                        "version": "1.0.0",
                        "status": "active",
                        "expansion": {
                            "timestamp": "2026-01-01T00:00:00Z",
                            "total": 9,
                            "contains": [
                                {
                                    "system": "http://example.org/cs",
                                    "code": "G1",
                                    "abstract": true,
                                    "display": "Group 1",
                                    "contains": [
                                        {
                                            "system": "http://example.org/cs",
                                            "code": "G1A",
                                            "display": "G1A",
                                            "contains": [
                                                { "system": "http://example.org/cs", "code": "G1A1", "display": "G1A1" },
                                                { "system": "http://example.org/cs", "code": "G1A2", "display": "G1A2" }
                                            ]
                                        },
                                        { "system": "http://example.org/cs", "code": "G1B", "display": "G1B" }
                                    ]
                                },
                                {
                                    "system": "http://example.org/cs",
                                    "code": "G2",
                                    "display": "Group 2",
                                    "contains": [
                                        { "system": "http://example.org/cs", "code": "G2A", "display": "G2A" },
                                        { "system": "http://example.org/cs", "code": "G2B", "display": "G2B" }
                                    ]
                                },
                                { "system": "http://example.org/cs", "code": "G3", "display": "Group 3" }
                            ]
                        }
                    }),
                ),
                p_bool("excludeNested", false),
            ],
            huge: false,
            window: 30,
            nested_mode: true,
            page_sizes: vec![1, 2, 3, 5],
        });

        // Multi-version ValueSet: same CodeSystem URL in v1.0.0 and v2.0.0 with overlapping code names!
        let mut flat_v2 = flat_cs.clone();
        flat_v2["version"] = json!("2.0.0");
        targets.push(PagingTarget {
            id: format!("pg-{rel}-inline-multiversion"),
            subkind: "inline_multiversion_union".to_string(),
            release: rel.clone(),
            base_params: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", flat_v2),
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "http://example.org/fhir/ValueSet/meta-multiver",
                        "version": "1.0.0",
                        "status": "active",
                        "compose": {
                            "include": [
                                {
                                    "system": "http://example.org/fhir/CodeSystem/meta-flat",
                                    "version": "1.0.0",
                                    "concept": [{ "code": "F01" }, { "code": "F02" }, { "code": "F03" }, { "code": "F04" }]
                                },
                                {
                                    "system": "http://example.org/fhir/CodeSystem/meta-flat",
                                    "version": "2.0.0",
                                    "concept": [{ "code": "F03" }, { "code": "F04" }, { "code": "F05" }, { "code": "F06" }]
                                }
                            ]
                        }
                    }),
                ),
            ],
            huge: false,
            window: 30,
            nested_mode: false,
            page_sizes: vec![1, 2, 3, 5],
        });
    }

    targets
}

async fn execute_paging_target_on_server(
    client: &MetaClient,
    base_url: &str,
    target: &PagingTarget,
) -> Vec<(String, Result<(), (String, Value)>)> {
    let mut outcomes = Vec::new();

    // Step 1: Fetch baseline (unpaged for finite targets, or bounded window for huge targets).
    let mut base_req = target.base_params.clone();
    if target.huge {
        base_req.push(p_int("offset", 0));
        base_req.push(p_int("count", target.window as i64));
    }
    let resp = client
        .post_params(
            base_url,
            &target.release,
            "/ValueSet/$expand",
            base_req,
            BTreeMap::new(),
        )
        .await;

    let base_json = match parse_json_body(&resp) {
        Ok(v)
            if resp.status == 200
                && v.get("resourceType").and_then(Value::as_str) == Some("ValueSet") =>
        {
            v
        }
        Ok(v) if resp.status == 422 => {
            // If unpaged returned 422 (e.g. too-costly / edition not loaded), try bounded window once.
            if !target.huge {
                let mut win_req = target.base_params.clone();
                win_req.push(p_int("offset", 0));
                win_req.push(p_int("count", target.window as i64));
                let r2 = client
                    .post_params(
                        base_url,
                        &target.release,
                        "/ValueSet/$expand",
                        win_req,
                        BTreeMap::new(),
                    )
                    .await;
                match parse_json_body(&r2) {
                    Ok(v2)
                        if r2.status == 200
                            && v2.get("resourceType").and_then(Value::as_str)
                                == Some("ValueSet") =>
                    {
                        v2
                    }
                    _ => {
                        // Edition / ValueSet unavailable on this server — skip gracefully.
                        return outcomes;
                    }
                }
            } else {
                let text = v.to_string();
                if text.contains("not found")
                    || text.contains("not-found")
                    || text.contains("unknown")
                    || text.contains("not supported")
                    || text.contains("Unable to provide support")
                {
                    return outcomes;
                }
                outcomes.push((
                    format!("{}-baseline", target.id),
                    Err((
                        format!(
                            "baseline $expand returned HTTP 422: {}",
                            truncate_chars(&text, 240)
                        ),
                        json!({ "status": resp.status, "body": v }),
                    )),
                ));
                return outcomes;
            }
        }
        Ok(v) => {
            outcomes.push((
                format!("{}-baseline", target.id),
                Err((
                    format!("baseline $expand failed with HTTP {}", resp.status),
                    json!({ "status": resp.status, "body": v }),
                )),
            ));
            return outcomes;
        }
        Err(e) => {
            outcomes.push((
                format!("{}-baseline", target.id),
                Err((
                    format!("baseline $expand error: {e}"),
                    json!({ "status": resp.status }),
                )),
            ));
            return outcomes;
        }
    };

    let baseline_items = flatten_contains(&base_json);
    let baseline_total = expansion_total(&base_json);

    // Check baseline itself has no duplicate (system, version, code) keys.
    {
        let mut seen = HashSet::new();
        let mut dup = None;
        for c in &baseline_items {
            if !seen.insert(c.key()) {
                dup = Some(c.key());
                break;
            }
        }
        if let Some(d) = dup {
            outcomes.push((
                format!("{}-baseline-nodup", target.id),
                Err((
                    format!("baseline expansion itself contains duplicate tuple {d:?}"),
                    json!({ "total": baseline_total, "len": baseline_items.len() }),
                )),
            ));
        }
    }

    let n = baseline_items.len();
    if n == 0 {
        return outcomes;
    }

    // Step 2: Stitch across each configured page size k
    for &k in &target.page_sizes {
        let mut pages = Vec::new();
        let mut page_err: Option<(String, Value)> = None;
        let mut off = 0usize;
        while off < n {
            let mut req = target.base_params.clone();
            req.push(p_int("offset", off as i64));
            req.push(p_int("count", k as i64));
            let pr = client
                .post_params(
                    base_url,
                    &target.release,
                    "/ValueSet/$expand",
                    req,
                    BTreeMap::new(),
                )
                .await;
            match parse_json_body(&pr) {
                Ok(pj)
                    if pr.status == 200
                        && pj.get("resourceType").and_then(Value::as_str) == Some("ValueSet") =>
                {
                    let pt = expansion_total(&pj);
                    let p_off = expansion_offset(&pj);
                    if off > 0 && p_off != Some(off) {
                        page_err = Some((
                            format!(
                                "expansion.offset mismatch: requested offset={off}, count={k}, got offset={p_off:?}"
                            ),
                            json!({ "requested_offset": off, "count": k, "got_offset": p_off }),
                        ));
                        break;
                    }
                    let items = flatten_contains(&pj);
                    pages.push((off, k, pt, items));
                }
                Ok(pj) => {
                    page_err = Some((
                        format!("page offset={off}, count={k} returned HTTP {}", pr.status),
                        json!({ "offset": off, "count": k, "status": pr.status, "body": pj }),
                    ));
                    break;
                }
                Err(e) => {
                    page_err = Some((
                        format!("page offset={off}, count={k} failed: {e}"),
                        json!({ "offset": off, "count": k, "status": pr.status }),
                    ));
                    break;
                }
            }
            off += k;
        }

        let check_id = format!("{}-k{k}", target.id);
        if let Some(err) = page_err {
            outcomes.push((check_id, Err(err)));
        } else {
            match verify_paging_stitch(
                &baseline_items,
                baseline_total,
                &pages,
                target.nested_mode,
                target.huge,
            ) {
                Ok(()) => outcomes.push((check_id, Ok(()))),
                Err(msg) => outcomes.push((
                    check_id,
                    Err((
                        msg,
                        json!({
                            "k": k,
                            "baseline_len": baseline_items.len(),
                            "baseline_total": baseline_total,
                            "nested_mode": target.nested_mode,
                        }),
                    )),
                )),
            }
        }
    }

    // Step 3: Boundary cases (`count=0`, `offset=total`, `offset=total+5`)
    // 3a: count=0
    {
        let mut req = target.base_params.clone();
        req.push(p_int("count", 0));
        let r = client
            .post_params(
                base_url,
                &target.release,
                "/ValueSet/$expand",
                req,
                BTreeMap::new(),
            )
            .await;
        let check_id = format!("{}-count0", target.id);
        match parse_json_body(&r) {
            Ok(v)
                if r.status == 200
                    && v.get("resourceType").and_then(Value::as_str) == Some("ValueSet") =>
            {
                let items = flatten_contains(&v);
                let ct = expansion_total(&v);
                if !items.is_empty() {
                    outcomes.push((
                        check_id,
                        Err((
                            format!("count=0 returned {} concepts (expected 0)", items.len()),
                            json!({ "returned": items.len(), "total": ct }),
                        )),
                    ));
                } else if let Some(bt) = baseline_total
                    && ct != Some(bt)
                {
                    outcomes.push((
                        check_id,
                        Err((
                            format!("count=0 total mismatch: expected {bt}, got {ct:?}"),
                            json!({ "expected_total": bt, "got_total": ct }),
                        )),
                    ));
                } else {
                    outcomes.push((check_id, Ok(())));
                }
            }
            Ok(v) => outcomes.push((
                check_id,
                Err((
                    format!("count=0 returned HTTP {}", r.status),
                    json!({ "status": r.status, "body": v }),
                )),
            )),
            Err(e) => outcomes.push((
                check_id,
                Err((format!("count=0 error: {e}"), json!({ "status": r.status }))),
            )),
        }
    }

    // 3b & 3c: offset=total and offset=total+5 (when total is known)
    if let Some(bt) = baseline_total {
        for (label, off) in [("offset_total", bt), ("offset_total_plus5", bt + 5)] {
            let mut req = target.base_params.clone();
            req.push(p_int("offset", off as i64));
            req.push(p_int("count", 10));
            let r = client
                .post_params(
                    base_url,
                    &target.release,
                    "/ValueSet/$expand",
                    req,
                    BTreeMap::new(),
                )
                .await;
            let check_id = format!("{}-{label}", target.id);
            match parse_json_body(&r) {
                Ok(v)
                    if r.status == 200
                        && v.get("resourceType").and_then(Value::as_str) == Some("ValueSet") =>
                {
                    let items = flatten_contains(&v);
                    let ct = expansion_total(&v);
                    if !items.is_empty() {
                        outcomes.push((
                            check_id,
                            Err((
                                format!(
                                    "{label} (offset={off}, total={bt}) returned {} concepts (expected 0)",
                                    items.len()
                                ),
                                json!({ "offset": off, "total": ct, "returned": items.len() }),
                            )),
                        ));
                    } else if ct != Some(bt) {
                        outcomes.push((
                            check_id,
                            Err((
                                format!("{label} total mismatch: expected {bt}, got {ct:?}"),
                                json!({ "offset": off, "expected_total": bt, "got_total": ct }),
                            )),
                        ));
                    } else {
                        outcomes.push((check_id, Ok(())));
                    }
                }
                Ok(v) => outcomes.push((
                    check_id,
                    Err((
                        format!("{label} returned HTTP {}", r.status),
                        json!({ "offset": off, "status": r.status, "body": v }),
                    )),
                )),
                Err(e) => outcomes.push((
                    check_id,
                    Err((format!("{label} error: {e}"), json!({ "offset": off }))),
                )),
            }
        }
    }

    outcomes
}

pub(in crate::metamorphic) async fn run_paging_stitch(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    seed: u64,
) -> Vec<MetaCheckResult> {
    let mut rng = Rng::seed(seed ^ 0x1111_2222);
    let targets = build_paging_targets(releases, corpus, scale, &mut rng);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for target in targets {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&target.release);
            let rust_outcomes = execute_paging_target_on_server(&client, &rust_url, &target).await;
            let any_fail = rust_outcomes.iter().any(|(_, r)| r.is_err());

            let js_map: HashMap<String, Result<(), (String, Value)>> =
                if any_fail && let Some(js_url) = client.cfg.js_release_url(&target.release) {
                    execute_paging_target_on_server(&client, &js_url, &target)
                        .await
                        .into_iter()
                        .collect()
                } else {
                    HashMap::new()
                };

            let mut out = Vec::with_capacity(rust_outcomes.len());
            for (cid, res) in rust_outcomes {
                match res {
                    Ok(()) => out.push(MetaCheckResult::pass(
                        cid,
                        InvariantKind::PagingStitch,
                        &target.subkind,
                        &target.release,
                    )),
                    Err((msg, details)) => {
                        let js_cc = classify_js_cross_check(
                            client.cfg.js_release_url(&target.release).is_some(),
                            js_map.get(&cid),
                            &msg,
                        );
                        let mut r = MetaCheckResult::fail(
                            cid,
                            InvariantKind::PagingStitch,
                            &target.subkind,
                            &target.release,
                            msg,
                            details,
                        );
                        r.js_cross_check = js_cc;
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
    results
}
