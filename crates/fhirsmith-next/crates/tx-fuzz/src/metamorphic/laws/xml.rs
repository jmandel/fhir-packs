//! Invariant 4: JSON <-> XML Semantic Equivalence runner.

use std::sync::Arc;

use fhirsmith_next::xml::to_xml;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::{find_diffs, strict_json_equal, truncate_chars};
use crate::fhir_params::{p_bool, p_code, p_int, p_res, p_str, p_uri};
use crate::types::FuzzCase;
use crate::xml_cmp::{ContentTypeFamily, content_type_family, release_from_str};

use super::super::client::{MetaClient, parse_json_body};
use super::super::fixtures::{
    ACT_CODE, ADMIN_GENDER, ADMIN_GENDER_VS, CPT, ICD11_MMS, LOINC, RXNORM, SCT, UCUM, UNII,
    fixture_concept_map, fixture_flat_cs, fixture_hierarchical_cs, fixture_inactive_cs,
    fixture_multilang_cs, inline_vs_include,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{normalize_for_xml_json_cmp, validate_and_convert_fhir_xml};

#[derive(Clone, Debug)]
struct XmlEquivCase {
    id: String,
    subkind: String,
    release: String,
    method: String,
    path: String,
    body: Option<Value>,
    /// If set, replace `closure_name_placeholder` with distinct names for JSON vs XML calls
    /// and normalize both names back before comparing.
    closure_name_prefix: Option<String>,
}

fn build_xml_equiv_cases(releases: &[String], seed: u64) -> Vec<XmlEquivCase> {
    let mut cases = Vec::new();
    let flat_cs = fixture_flat_cs();
    let hier_cs = fixture_hierarchical_cs();
    let inact_cs = fixture_inactive_cs();
    let ml_cs = fixture_multilang_cs();
    let run_tag = seed % 100_000;

    for rel in releases {
        let cm = fixture_concept_map(rel);

        // 1. GET /metadata
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-metadata"),
            subkind: "get_metadata".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: "/metadata".to_string(),
            body: None,
            closure_name_prefix: None,
        });

        // 2. GET /ValueSet/$expand
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-get-expand-gender"),
            subkind: "get_expand_core".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: format!("/ValueSet/$expand?url={ADMIN_GENDER_VS}"),
            body: None,
            closure_name_prefix: None,
        });

        // 3. POST /ValueSet/$expand — inline flat, hierarchical, inactive, multi-lang, SNOMED, LOINC, RxNorm, error
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-inline-flat"),
            subkind: "post_expand_inline_flat".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", flat_cs.clone()),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-flat",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None, vec![], vec![]
                    )),
                    p_int("offset", 2),
                    p_int("count", 5)
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-inline-hier"),
            subkind: "post_expand_inline_hier".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", hier_cs.clone()),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-hier",
                        "http://example.org/fhir/CodeSystem/meta-hier",
                        None, vec![], vec![]
                    )),
                    p_bool("excludeNested", false),
                    p_bool("includeDesignations", true)
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-inline-ml"),
            subkind: "post_expand_multilang".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", ml_cs.clone()),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-ml",
                        "http://example.org/fhir/CodeSystem/meta-multilang",
                        None, vec![], vec![]
                    )),
                    p_code("displayLanguage", "de"),
                    p_bool("includeDesignations", true)
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-sct"),
            subkind: "post_expand_snomed".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-sct",
                        SCT, None,
                        vec![json!({ "property": "concept", "op": "is-a", "value": "73211009" })],
                        vec![]
                    )),
                    p_int("count", 8)
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-loinc"),
            subkind: "post_expand_loinc".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-loinc",
                        LOINC, None,
                        vec![json!({ "property": "CLASS", "op": "=", "value": "CHEM" })],
                        vec![]
                    )),
                    p_int("count", 8)
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-notfound"),
            subkind: "post_expand_error_404".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [p_uri("url", "http://example.org/fhir/ValueSet/does-not-exist-xml")]
            })),
            closure_name_prefix: None,
        });

        // 4. ValueSet/$validate-code (GET + POST valid, invalid, display mismatch, coding, codeableConcept, inactive)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-get-vs-vc"),
            subkind: "get_vs_validate_code".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: format!(
                "/ValueSet/$validate-code?url={ADMIN_GENDER_VS}&system={ADMIN_GENDER}&code=female"
            ),
            body: None,
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-vs-vc-valid"),
            subkind: "post_vs_validate_code_valid".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("url", ADMIN_GENDER_VS),
                    { "name": "coding", "valueCoding": { "system": ADMIN_GENDER, "code": "male", "display": "Male" } }
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-vs-vc-bad-disp"),
            subkind: "post_vs_validate_code_display_mismatch".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("url", ADMIN_GENDER_VS),
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "female"),
                    p_str("display", "WRONG DISPLAY")
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-vs-vc-cc"),
            subkind: "post_vs_validate_code_codeableconcept".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", inact_cs.clone()),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-inact",
                        "http://example.org/fhir/CodeSystem/meta-inactive",
                        None, vec![], vec![]
                    )),
                    {
                        "name": "codeableConcept",
                        "valueCodeableConcept": {
                            "coding": [{ "system": "http://example.org/fhir/CodeSystem/meta-inactive", "code": "IN03" }],
                            "text": "Retired item"
                        }
                    },
                    p_bool("activeOnly", true)
                ]
            })),
            closure_name_prefix: None,
        });

        // 5. CodeSystem/$validate-code
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-cs-vc-ucum"),
            subkind: "post_cs_validate_code_ucum".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("url", UCUM),
                    p_code("code", "mg/dL")
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-cs-vc-sct-invalid"),
            subkind: "post_cs_validate_code_invalid".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("url", SCT),
                    p_code("code", "999999999999")
                ]
            })),
            closure_name_prefix: None,
        });

        // 6. CodeSystem/$lookup (GET + POST across Core, SNOMED, LOINC, UCUM, error)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-get-lookup-gender"),
            subkind: "get_lookup_core".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: format!("/CodeSystem/$lookup?system={ADMIN_GENDER}&code=female"),
            body: None,
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-lookup-sct"),
            subkind: "post_lookup_snomed".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$lookup".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("system", SCT),
                    p_code("code", "73211009"),
                    p_code("property", "parent"),
                    p_code("property", "designation")
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-lookup-ucum"),
            subkind: "post_lookup_ucum".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$lookup".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("system", UCUM),
                    p_code("code", "kg/m2")
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-lookup-unknown"),
            subkind: "post_lookup_error_unknown".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$lookup".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "nonexistent-code")
                ]
            })),
            closure_name_prefix: None,
        });

        // 7. ConceptMap/$translate (matched & unmatched via inline ConceptMap)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-translate-hit"),
            subkind: "post_translate_match".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ConceptMap/$translate".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", cm.clone()),
                    p_uri("url", "http://example.org/fhir/ConceptMap/meta-cm"),
                    p_uri("system", "http://example.org/fhir/CodeSystem/meta-flat"),
                    p_code("code", "F01")
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-translate-miss"),
            subkind: "post_translate_unmatched".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ConceptMap/$translate".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", cm),
                    p_uri("url", "http://example.org/fhir/ConceptMap/meta-cm"),
                    p_uri("system", "http://example.org/fhir/CodeSystem/meta-flat"),
                    p_code("code", "F17")
                ]
            })),
            closure_name_prefix: None,
        });

        // 8. CodeSystem/$subsumes (GET + POST)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-get-subsumes-sct"),
            subkind: "get_subsumes_snomed".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: format!("/CodeSystem/$subsumes?system={SCT}&codeA=73211009&codeB=44054006"),
            body: None,
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-subsumes-coding"),
            subkind: "post_subsumes_coding".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$subsumes".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "codingA", "valueCoding": { "system": ACT_CODE, "code": "IMP" } },
                    { "name": "codingB", "valueCoding": { "system": ACT_CODE, "code": "ACUTE" } }
                ]
            })),
            closure_name_prefix: None,
        });

        // 9. ValueSet/$compare
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-compare-subset"),
            subkind: "post_compare_subset".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$compare".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", flat_cs.clone()),
                    p_res("thisValueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-cmp-a",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![json!({ "property": "group", "op": "=", "value": "odd" })],
                        vec![]
                    )),
                    p_res("otherValueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-cmp-b",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![],
                        vec![]
                    ))
                ]
            })),
            closure_name_prefix: None,
        });

        // 10. $batch-validate-code (ValueSet & CodeSystem)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-vs-batch-vc"),
            subkind: "post_vs_batch_validate_code".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$batch-validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    {
                        "name": "validation",
                        "resource": {
                            "resourceType": "Parameters",
                            "parameter": [
                                p_uri("url", ADMIN_GENDER_VS),
                                p_uri("system", ADMIN_GENDER),
                                p_code("code", "male")
                            ]
                        }
                    },
                    {
                        "name": "validation",
                        "resource": {
                            "resourceType": "Parameters",
                            "parameter": [
                                p_uri("url", ADMIN_GENDER_VS),
                                p_uri("system", ADMIN_GENDER),
                                p_code("code", "invalid-gender")
                            ]
                        }
                    }
                ]
            })),
            closure_name_prefix: None,
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-cs-batch-vc"),
            subkind: "post_cs_batch_validate_code".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$batch-validate-code".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    {
                        "name": "validation",
                        "resource": {
                            "resourceType": "Parameters",
                            "parameter": [
                                p_uri("url", UCUM),
                                p_code("code", "mg/dL")
                            ]
                        }
                    },
                    {
                        "name": "validation",
                        "resource": {
                            "resourceType": "Parameters",
                            "parameter": [
                                p_uri("url", UCUM),
                                p_code("code", "NOT_A_UCUM_UNIT!!!")
                            ]
                        }
                    }
                ]
            })),
            closure_name_prefix: None,
        });

        // 11. POST /$closure (init + add concepts on separate tables for JSON vs XML)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-closure-init"),
            subkind: "post_closure_init".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/$closure".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_str("name", "__CLOSURE_NAME__"),
                    p_bool("reset", true)
                ]
            })),
            closure_name_prefix: Some(format!("meta-xml-{rel}-{run_tag}-init")),
        });

        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-closure-add"),
            subkind: "post_closure_add".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/$closure".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_str("name", "__CLOSURE_NAME__"),
                    { "name": "concept", "valueCoding": { "system": SCT, "code": "73211009" } },
                    { "name": "concept", "valueCoding": { "system": SCT, "code": "44054006" } }
                ]
            })),
            closure_name_prefix: Some(format!("meta-xml-{rel}-{run_tag}-add")),
        });

        // 12. GET /CodeSystem?... and GET /ValueSet?...
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-search-cs-url"),
            subkind: "get_search_cs_url".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: format!("/CodeSystem?url={ADMIN_GENDER}"),
            body: None,
            closure_name_prefix: None,
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-search-cs-count"),
            subkind: "get_search_cs_count".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: "/CodeSystem?_count=5".to_string(),
            body: None,
            closure_name_prefix: None,
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-search-vs-url"),
            subkind: "get_search_vs_url".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: format!("/ValueSet?url={ADMIN_GENDER_VS}"),
            body: None,
            closure_name_prefix: None,
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-search-vs-count"),
            subkind: "get_search_vs_count".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: "/ValueSet?_count=5".to_string(),
            body: None,
            closure_name_prefix: None,
        });

        // 13. XML special chars (< > & " ' + Unicode) in inline CS & $expand + $lookup
        // Note: `valueDecimal` on CodeSystem.concept.property was added in FHIR R4 (not valid in STU3/R3 XML).
        let mut special_props = vec![
            json!({ "code": "p_code", "type": "code" }),
            json!({ "code": "p_str", "type": "string" }),
            json!({ "code": "p_int", "type": "integer" }),
            json!({ "code": "p_bool", "type": "boolean" }),
            json!({ "code": "p_dt", "type": "dateTime" }),
            json!({ "code": "p_coding", "type": "Coding" }),
        ];
        let mut special_vals = vec![
            json!({ "code": "p_code", "valueCode": "abc" }),
            json!({ "code": "p_str", "valueString": "x < y & z > 0" }),
            json!({ "code": "p_int", "valueInteger": 42 }),
            json!({ "code": "p_bool", "valueBoolean": true }),
            json!({ "code": "p_dt", "valueDateTime": "2026-01-15" }),
            json!({ "code": "p_coding", "valueCoding": { "system": ADMIN_GENDER, "code": "female", "display": "Female" } }),
        ];
        if rel != "r3" {
            special_props.push(json!({ "code": "p_dec", "type": "decimal" }));
            special_vals.push(json!({ "code": "p_dec", "valueDecimal": 12.75 }));
        }
        let special_cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/fhir/CodeSystem/meta-xml-special",
            "version": "1.0.0",
            "status": "active",
            "content": "complete",
            "property": special_props,
            "concept": [{
                "code": "SP1",
                "display": "A < B & C > \"D\" 'E' — café µg/dL",
                "property": special_vals
            }]
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-special-chars"),
            subkind: "post_expand_xml_special_chars".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", special_cs.clone()),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-special",
                        "http://example.org/fhir/CodeSystem/meta-xml-special",
                        None, vec![], vec![]
                    )),
                    p_code("property", "*")
                ]
            })),
            closure_name_prefix: None,
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-lookup-all-prop-types"),
            subkind: "post_lookup_all_prop_types".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$lookup".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", special_cs),
                    p_uri("system", "http://example.org/fhir/CodeSystem/meta-xml-special"),
                    p_code("code", "SP1"),
                    p_code("property", "*")
                ]
            })),
            closure_name_prefix: None,
        });

        // 14. $translate with reverse=true and inline conceptMap parameter
        let cm_rev = fixture_concept_map(rel);
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-translate-reverse"),
            subkind: "post_translate_reverse".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ConceptMap/$translate".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", cm_rev),
                    p_uri("url", "http://example.org/fhir/ConceptMap/meta-cm"),
                    p_uri("system", "http://example.org/fhir/CodeSystem/meta-hier"),
                    p_code("code", "A1a"),
                    p_bool("reverse", true)
                ]
            })),
            closure_name_prefix: None,
        });

        // 15. $compare disjoint ValueSets
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-compare-disjoint"),
            subkind: "post_compare_disjoint".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$compare".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", flat_cs.clone()),
                    p_res("thisValueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-cmp-odd",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![json!({ "property": "group", "op": "=", "value": "odd" })],
                        vec![]
                    )),
                    p_res("otherValueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-cmp-even",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![json!({ "property": "group", "op": "=", "value": "even" })],
                        vec![]
                    ))
                ]
            })),
            closure_name_prefix: None,
        });

        // 16. $lookup with property=* across SNOMED, LOINC, RxNorm, ICD-11, CPT, UNII
        for (tag, sys, code) in [
            ("loinc", LOINC, "2339-0"),
            ("rxnorm", RXNORM, "161"),
            ("icd11_mms", ICD11_MMS, "1A00"),
            ("cpt", CPT, "99213"),
            ("unii", UNII, "R16CO5Y76E"),
            ("snomed_allprops", SCT, "73211009"),
        ] {
            cases.push(XmlEquivCase {
                id: format!("xml-{rel}-post-lookup-{tag}"),
                subkind: format!("post_lookup_{tag}_allprops"),
                release: rel.clone(),
                method: "POST".to_string(),
                path: "/CodeSystem/$lookup".to_string(),
                body: Some(json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_uri("system", sys),
                        p_code("code", code),
                        p_code("property", "*")
                    ]
                })),
                closure_name_prefix: None,
            });
        }

        // 16b. $expand with includeDesignations=true & property=* on SNOMED, LOINC, RxNorm
        for (tag, sys, filters) in [
            (
                "sct_desig_props",
                SCT,
                vec![json!({ "property": "concept", "op": "is-a", "value": "73211009" })],
            ),
            (
                "loinc_desig_props",
                LOINC,
                vec![json!({ "property": "CLASS", "op": "=", "value": "CHEM" })],
            ),
            (
                "rxnorm_desig_props",
                RXNORM,
                vec![json!({ "property": "TTY", "op": "=", "value": "IN" })],
            ),
        ] {
            cases.push(XmlEquivCase {
                id: format!("xml-{rel}-post-expand-{tag}"),
                subkind: format!("post_expand_{tag}"),
                release: rel.clone(),
                method: "POST".to_string(),
                path: "/ValueSet/$expand".to_string(),
                body: Some(json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("valueSet", inline_vs_include(
                            &format!("http://example.org/fhir/ValueSet/meta-xml-{tag}"),
                            sys,
                            None,
                            filters,
                            vec![]
                        )),
                        p_bool("includeDesignations", true),
                        p_code("property", "*"),
                        p_int("count", 5)
                    ]
                })),
                closure_name_prefix: None,
            });
        }

        // 17. GET /ConceptMap?_count=5
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-search-cm-count"),
            subkind: "get_search_cm_count".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: "/ConceptMap?_count=5".to_string(),
            body: None,
            closure_name_prefix: None,
        });

        // 18. Raw ValueSet directly POSTed to /ValueSet/$expand (not wrapped in Parameters!)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-raw-vs-expand"),
            subkind: "post_raw_valueset_expand".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/fhir/ValueSet/meta-xml-raw",
                "version": "1.0.0",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": ADMIN_GENDER,
                        "concept": [{ "code": "male" }, { "code": "female" }]
                    }]
                }
            })),
            closure_name_prefix: None,
        });

        // 19. tx-resource with XHTML narrative `<text><div xmlns="http://www.w3.org/1999/xhtml">...</div></text>`
        let mut flat_with_xhtml = flat_cs.clone();
        flat_with_xhtml["text"] = json!({
            "status": "generated",
            "div": "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Hello &amp; world</p></div>"
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-post-expand-xhtml"),
            subkind: "post_expand_xhtml_narrative".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", flat_with_xhtml),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-xhtml",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None, vec![], vec![]
                    )),
                    p_int("count", 5)
                ]
            })),
            closure_name_prefix: None,
        });

        // 20. Error responses (400 missing param, 422 invalid regex/filter)
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-error-400-missing-params"),
            subkind: "error_400_missing_params".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/CodeSystem/$lookup".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": []
            })),
            closure_name_prefix: None,
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-error-422-bad-filter"),
            subkind: "error_422_bad_filter".to_string(),
            release: rel.clone(),
            method: "POST".to_string(),
            path: "/ValueSet/$expand".to_string(),
            body: Some(json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_res("tx-resource", flat_cs.clone()),
                    p_res("valueSet", inline_vs_include(
                        "http://example.org/fhir/ValueSet/meta-xml-badfilt",
                        "http://example.org/fhir/CodeSystem/meta-flat",
                        None,
                        vec![json!({ "property": "no_such_prop", "op": "=", "value": "x" })],
                        vec![]
                    ))
                ]
            })),
            closure_name_prefix: None,
        });

        // 21. Instance-level GET /CodeSystem/administrative-gender & GET /ValueSet/administrative-gender
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-get-cs-instance"),
            subkind: "get_cs_instance".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: "/CodeSystem/administrative-gender".to_string(),
            body: None,
            closure_name_prefix: None,
        });
        cases.push(XmlEquivCase {
            id: format!("xml-{rel}-get-vs-instance"),
            subkind: "get_vs_instance".to_string(),
            release: rel.clone(),
            method: "GET".to_string(),
            path: "/ValueSet/administrative-gender".to_string(),
            body: None,
            closure_name_prefix: None,
        });
    }

    cases
}

fn substitute_closure_name(v: &Value, actual_name: &str) -> Value {
    match v {
        Value::String(s) if s == "__CLOSURE_NAME__" => Value::String(actual_name.to_string()),
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|x| substitute_closure_name(x, actual_name))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, val)| (k.clone(), substitute_closure_name(val, actual_name)))
                .collect(),
        ),
        other => other.clone(),
    }
}

async fn run_one_xml_equiv_on_server(
    client: &MetaClient,
    base_url: &str,
    case: &XmlEquivCase,
    suffix_tag: &str,
) -> Result<(), (String, Value)> {
    let fhir_rel = release_from_str(&case.release);

    let (json_name, xml_name) = if let Some(ref pfx) = case.closure_name_prefix {
        (
            format!("{pfx}-{suffix_tag}-j"),
            format!("{pfx}-{suffix_tag}-x"),
        )
    } else {
        (String::new(), String::new())
    };

    // If this is a `$closure` add test, initialize both tables first so both start cleanly.
    if case.closure_name_prefix.is_some() && case.subkind == "post_closure_add" {
        for (nm, is_xml) in [(&json_name, false), (&xml_name, true)] {
            let init_json = json!({
                "resourceType": "Parameters",
                "parameter": [p_str("name", nm), p_bool("reset", true)]
            });
            let mut init_case = FuzzCase::post(
                &case.id,
                "metamorphic",
                "closure_init",
                &case.release,
                "/$closure",
                init_json.clone(),
            );
            if is_xml {
                let xml_body = to_xml(&init_json, fhir_rel)
                    .map_err(|e| (format!("to_xml init failed: {e}"), json!({})))?;
                init_case.body = None;
                init_case.raw_body = Some(xml_body);
                init_case = init_case
                    .with_header("Content-Type", "application/fhir+xml")
                    .with_header("Accept", "application/fhir+xml");
            } else {
                init_case = init_case
                    .with_header("Content-Type", "application/fhir+json")
                    .with_header("Accept", "application/fhir+json");
            }
            let _ = client.send(base_url, &init_case).await;
        }
    }

    // Build JSON request
    let req_json_body = case.body.as_ref().map(|b| {
        if case.closure_name_prefix.is_some() {
            substitute_closure_name(b, &json_name)
        } else {
            b.clone()
        }
    });
    let mut json_req = if case.method == "POST" {
        FuzzCase::post(
            &case.id,
            "metamorphic",
            &case.subkind,
            &case.release,
            &case.path,
            req_json_body.clone().unwrap_or(Value::Null),
        )
        .with_header("Content-Type", "application/fhir+json")
        .with_header("Accept", "application/fhir+json")
    } else {
        FuzzCase::get(
            &case.id,
            "metamorphic",
            &case.subkind,
            &case.release,
            &case.path,
        )
        .with_header("Accept", "application/fhir+json")
    };
    if case.method == "POST" && req_json_body.is_none() {
        json_req.body = None;
    }

    // Build equivalent XML request
    let mut xml_req = if case.method == "POST" {
        let xml_src = case.body.as_ref().map(|b| {
            if case.closure_name_prefix.is_some() {
                substitute_closure_name(b, &xml_name)
            } else {
                b.clone()
            }
        });
        let xml_body = match xml_src {
            Some(ref val) => to_xml(val, fhir_rel).map_err(|e| {
                (
                    format!("request to_xml failed: {e}"),
                    json!({ "body": val }),
                )
            })?,
            None => String::new(),
        };
        let mut c = FuzzCase::get(
            &case.id,
            "metamorphic",
            &case.subkind,
            &case.release,
            &case.path,
        );
        c.method = "POST".to_string();
        c.raw_body = Some(xml_body);
        c.with_header("Content-Type", "application/fhir+xml")
            .with_header("Accept", "application/fhir+xml")
    } else {
        FuzzCase::get(
            &case.id,
            "metamorphic",
            &case.subkind,
            &case.release,
            &case.path,
        )
        .with_header("Accept", "application/fhir+xml")
    };
    let _ = &mut xml_req;

    let resp_json = client.send(base_url, &json_req).await;
    let resp_xml = client.send(base_url, &xml_req).await;

    if let Some(ref e) = resp_json.transport_error {
        return Err((format!("JSON transport error: {e}"), json!({})));
    }
    if let Some(ref e) = resp_xml.transport_error {
        return Err((format!("XML transport error: {e}"), json!({})));
    }
    if resp_json.status != resp_xml.status {
        return Err((
            format!(
                "HTTP status mismatch: JSON={} vs XML={}",
                resp_json.status, resp_xml.status
            ),
            json!({
                "json_status": resp_json.status,
                "xml_status": resp_xml.status,
                "json_body": truncate_chars(&resp_json.raw_body, 300),
                "xml_body": truncate_chars(&resp_xml.raw_body, 300),
            }),
        ));
    }

    // Verify Content-Type families
    let j_ct = resp_json
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    let x_ct = resp_xml
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    if content_type_family(j_ct) != ContentTypeFamily::Json {
        return Err((
            format!("JSON request returned non-JSON Content-Type '{j_ct}'"),
            json!({ "status": resp_json.status, "ct": j_ct }),
        ));
    }
    if content_type_family(x_ct) != ContentTypeFamily::Xml {
        return Err((
            format!("XML request returned non-XML Content-Type '{x_ct}'"),
            json!({ "status": resp_xml.status, "ct": x_ct, "body": truncate_chars(&resp_xml.raw_body, 300) }),
        ));
    }

    let j_val =
        parse_json_body(&resp_json).map_err(|e| (e, json!({ "status": resp_json.status })))?;
    let x_as_json = validate_and_convert_fhir_xml(&resp_xml.raw_body, fhir_rel).map_err(|e| {
        (
            e,
            json!({
                "status": resp_xml.status,
                "xml_snippet": truncate_chars(&resp_xml.raw_body, 500)
            }),
        )
    })?;

    let norm_pats: Vec<&str> = if case.closure_name_prefix.is_some() {
        vec![json_name.as_str(), xml_name.as_str()]
    } else {
        vec![]
    };
    let j_norm = normalize_for_xml_json_cmp(&j_val, &norm_pats);
    let x_norm = normalize_for_xml_json_cmp(&x_as_json, &norm_pats);

    if !strict_json_equal(&j_norm, &x_norm) {
        let diffs = find_diffs(&j_norm, &x_norm, "$", 8);
        let summary = diffs
            .first()
            .map(|d| {
                format!(
                    "{} ({}): json={:?} vs xml={:?}",
                    d.path, d.kind, d.rust, d.js
                )
            })
            .unwrap_or_else(|| "canonicalized JSON != XML-converted JSON".to_string());
        return Err((
            format!(
                "JSON vs XML semantic diff: {}",
                truncate_chars(&summary, 240)
            ),
            json!({ "status": resp_json.status, "diffs": diffs }),
        ));
    }

    Ok(())
}

pub(in crate::metamorphic) async fn run_json_xml_equivalence(
    client: &MetaClient,
    releases: &[String],
    seed: u64,
) -> Vec<MetaCheckResult> {
    let cases = build_xml_equiv_cases(releases, seed);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for case in cases {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&case.release);
            let js_url = client.cfg.js_release_url(&case.release);
            match run_one_xml_equiv_on_server(&client, &rust_url, &case, "r").await {
                Ok(()) => Some(MetaCheckResult::pass(
                    case.id,
                    InvariantKind::JsonXmlEquivalence,
                    case.subkind,
                    case.release,
                )),
                Err((msg, details)) => {
                    let js_res = if let Some(ref ju) = js_url {
                        Some(run_one_xml_equiv_on_server(&client, ju, &case, "j").await)
                    } else {
                        None
                    };
                    let mut r = MetaCheckResult::fail(
                        case.id,
                        InvariantKind::JsonXmlEquivalence,
                        case.subkind,
                        case.release,
                        msg.clone(),
                        details,
                    );
                    r.js_cross_check =
                        classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                    Some(r)
                }
            }
        });
    }

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            results.push(item);
        }
    }
    results
}
