use std::collections::BTreeSet;

use fhirsmith_next::release::Release;
use fhirsmith_next::xml::to_xml;
use serde_json::json;

use crate::comparator::strict_json_equal;
use crate::fhir_params::{p_bool, p_code, p_res, p_uri};
use crate::types::{HttpResponse, Rng};

use super::*;

fn mk_concept(code: &str, disp: Option<&str>) -> ExpandedConcept {
    ExpandedConcept {
        system: "http://example.org/cs".to_string(),
        version: "1.0".to_string(),
        code: code.to_string(),
        display: disp.map(str::to_string),
        inactive: false,
        is_abstract: false,
        depth: 0,
    }
}

#[test]
fn test_flatten_contains_nested() {
    let vs = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "total": 4,
            "contains": [
                {
                    "system": "http://example.org/cs",
                    "code": "A",
                    "display": "Alpha",
                    "abstract": true,
                    "contains": [
                        { "system": "http://example.org/cs", "code": "A1", "display": "Alpha 1" },
                        { "system": "http://example.org/cs", "code": "A2", "inactive": true }
                    ]
                },
                { "system": "http://example.org/cs", "code": "B", "display": "Beta" }
            ]
        }
    });
    let flat = flatten_contains(&vs);
    assert_eq!(flat.len(), 4);
    assert_eq!(flat[0].code, "A");
    assert!(flat[0].is_abstract);
    assert_eq!(flat[0].depth, 0);
    assert_eq!(flat[1].code, "A1");
    assert_eq!(flat[1].depth, 1);
    assert_eq!(flat[2].code, "A2");
    assert!(flat[2].inactive);
    assert_eq!(flat[3].code, "B");
}

#[test]
fn test_verify_paging_stitch_exact_and_errors() {
    let base = vec![
        mk_concept("C1", Some("One")),
        mk_concept("C2", Some("Two")),
        mk_concept("C3", Some("Three")),
        mk_concept("C4", Some("Four")),
        mk_concept("C5", Some("Five")),
    ];
    // Valid stitch k=2
    let ok_pages = vec![
        (0, 2, Some(5), vec![base[0].clone(), base[1].clone()]),
        (2, 2, Some(5), vec![base[2].clone(), base[3].clone()]),
        (4, 2, Some(5), vec![base[4].clone()]),
    ];
    assert!(verify_paging_stitch(&base, Some(5), &ok_pages, false, false).is_ok());

    // Duplicate across pages
    let dup_pages = vec![
        (0, 2, Some(5), vec![base[0].clone(), base[1].clone()]),
        (2, 2, Some(5), vec![base[1].clone(), base[3].clone()]),
        (4, 2, Some(5), vec![base[4].clone()]),
    ];
    let err = verify_paging_stitch(&base, Some(5), &dup_pages, false, false).unwrap_err();
    assert!(err.contains("duplicate concept"));

    // Total mismatch
    let bad_total = vec![
        (0, 2, Some(5), vec![base[0].clone(), base[1].clone()]),
        (2, 2, Some(4), vec![base[2].clone(), base[3].clone()]),
        (4, 2, Some(5), vec![base[4].clone()]),
    ];
    let err = verify_paging_stitch(&base, Some(5), &bad_total, false, false).unwrap_err();
    assert!(err.contains("total mismatch"));

    // Order swap
    let swapped = vec![
        (0, 2, Some(5), vec![base[1].clone(), base[0].clone()]),
        (2, 2, Some(5), vec![base[2].clone(), base[3].clone()]),
        (4, 2, Some(5), vec![base[4].clone()]),
    ];
    let err = verify_paging_stitch(&base, Some(5), &swapped, false, false).unwrap_err();
    assert!(err.contains("order diverges"));

    // Bounded prefix window [0..5) of a larger total=12 ValueSet: last page returns [4..6)
    let extra = mk_concept("C6", Some("Six"));
    let bounded_pages = vec![
        (0, 2, Some(12), vec![base[0].clone(), base[1].clone()]),
        (2, 2, Some(12), vec![base[2].clone(), base[3].clone()]),
        (4, 2, Some(12), vec![base[4].clone(), extra]),
    ];
    assert!(verify_paging_stitch(&base, Some(12), &bounded_pages, false, true).is_ok());
}

#[test]
fn test_subsumes_dual_and_transitivity() {
    assert_eq!(subsumes_dual("equivalent"), Some("equivalent"));
    assert_eq!(subsumes_dual("subsumes"), Some("subsumed-by"));
    assert_eq!(subsumes_dual("subsumed-by"), Some("subsumes"));
    assert_eq!(subsumes_dual("not-subsumed"), Some("not-subsumed"));
    assert_eq!(subsumes_dual("bogus"), None);

    assert!(check_subsumes_transitivity("A", "B", "C", "subsumes", "subsumes", "subsumes").is_ok());
    assert!(
        check_subsumes_transitivity("A", "B", "C", "subsumes", "subsumes", "not-subsumed").is_err()
    );
    assert!(
        check_subsumes_transitivity("A", "B", "A", "subsumes", "subsumes", "equivalent").is_ok()
    );
}

#[test]
fn test_release_url_and_invariant_parse() {
    assert_eq!(
        release_url("http://127.0.0.1:18511", "r4"),
        "http://127.0.0.1:18511/r4"
    );
    assert_eq!(
        release_url("http://127.0.0.1:18511/", "r5"),
        "http://127.0.0.1:18511/r5"
    );
    assert_eq!(
        release_url("http://127.0.0.1:18511/r4", "r4"),
        "http://127.0.0.1:18511/r4"
    );

    assert_eq!(
        InvariantKind::parse("paging"),
        Some(InvariantKind::PagingStitch)
    );
    assert_eq!(
        InvariantKind::parse("roundtrip"),
        Some(InvariantKind::ExpandValidateRoundTrip)
    );
    assert_eq!(
        InvariantKind::parse("subsumes"),
        Some(InvariantKind::SubsumesLaws)
    );
    assert_eq!(
        InvariantKind::parse("xml"),
        Some(InvariantKind::JsonXmlEquivalence)
    );
    assert_eq!(
        InvariantKind::parse("determinism"),
        Some(InvariantKind::DeterminismIsolation)
    );
    assert_eq!(
        InvariantKind::parse("batch"),
        Some(InvariantKind::BatchSingleEquivalence)
    );
    assert_eq!(
        InvariantKind::parse("encoding"),
        Some(InvariantKind::EncodingEquivalence)
    );
    assert_eq!(
        InvariantKind::parse("algebra"),
        Some(InvariantKind::ComposeSetAlgebra)
    );
    assert_eq!(
        InvariantKind::parse("closure_order"),
        Some(InvariantKind::ClosureOrderInvariance)
    );
    assert_eq!(InvariantKind::parse("nope"), None);
}

#[test]
fn test_batch_entry_extraction_merge_and_compare() {
    let batch_resp = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "validation",
                "resource": {
                    "resourceType": "Parameters",
                    "parameter": [
                        { "name": "result", "valueBoolean": true },
                        { "name": "code", "valueCode": "male" }
                    ]
                }
            },
            {
                "name": "validation",
                "resource": {
                    "resourceType": "OperationOutcome",
                    "issue": [{ "severity": "error", "code": "not-found", "diagnostics": "missing" }]
                }
            }
        ]
    });
    let entries = extract_batch_validation_entries(&batch_resp).expect("extract");
    assert_eq!(entries.len(), 2);

    // Global inheritance + local override
    let globals = vec![
        p_res(
            "tx-resource",
            json!({"resourceType": "CodeSystem", "url": "urn:cs"}),
        ),
        p_uri("url", "urn:vs:global"),
        p_bool("lenient-display-validation", true),
    ];
    let local = vec![p_uri("url", "urn:vs:local"), p_code("code", "a")];
    let merged = merge_batch_entry_params("ValueSet", &globals, &local);
    assert!(merged.iter().any(|p| p["name"] == "tx-resource"));
    assert!(
        merged
            .iter()
            .any(|p| p["name"] == "lenient-display-validation")
    );
    // Global url should NOT be duplicated when local overrides url
    assert_eq!(merged.iter().filter(|p| p["name"] == "url").count(), 1);
    assert_eq!(
        merged.iter().find(|p| p["name"] == "url").unwrap()["valueUri"],
        "urn:vs:local"
    );

    // Matching single response
    let ok_single = HttpResponse {
        status: 200,
        raw_body: serde_json::to_string(&entries[0]).unwrap(),
        ..Default::default()
    };
    assert!(compare_batch_entry_to_single(0, &entries[0], &ok_single).is_ok());

    // Matching error OperationOutcome entry
    let err_single = HttpResponse {
        status: 404,
        raw_body: serde_json::to_string(&entries[1]).unwrap(),
        ..Default::default()
    };
    assert!(compare_batch_entry_to_single(1, &entries[1], &err_single).is_ok());

    // Divergent single response must fail
    let bad_single = HttpResponse {
        status: 200,
        raw_body: serde_json::to_string(&json!({
            "resourceType": "Parameters",
            "parameter": [{ "name": "result", "valueBoolean": false }]
        }))
        .unwrap(),
        ..Default::default()
    };
    let (msg, _) = compare_batch_entry_to_single(0, &entries[0], &bad_single).unwrap_err();
    assert!(msg.contains("batch vs single semantic diff"));
}

#[test]
fn test_encoding_query_params_and_four_way_compare() {
    let params = vec![
        EncParam::uri("system", "http://unitsofmeasure.org"),
        EncParam::code("code", "10*3/uL"),
        EncParam::bool_("activeOnly", true),
        EncParam::int_("count", 5),
    ];
    let qs = encode_form_query(&params);
    assert!(qs.contains("system=http%3A%2F%2Funitsofmeasure.org"));
    assert!(qs.contains("code=10*3%2FuL") || qs.contains("code=10%2A3%2FuL"));
    assert!(qs.contains("activeOnly=true"));
    assert!(qs.contains("count=5"));

    let fhir_p = enc_params_to_fhir_parameters(&params);
    assert_eq!(fhir_p["resourceType"], "Parameters");
    assert_eq!(
        fhir_p["parameter"][0]["valueUri"],
        "http://unitsofmeasure.org"
    );
    assert_eq!(fhir_p["parameter"][2]["valueBoolean"], true);
    assert_eq!(fhir_p["parameter"][3]["valueInteger"], 5);

    let doc_a = json!({
        "resourceType": "Parameters",
        "parameter": [{ "name": "result", "valueBoolean": true }]
    });
    let doc_b = json!({
        "resourceType": "Parameters",
        "parameter": [{ "name": "result", "valueBoolean": false }]
    });
    assert!(compare_four_encodings([200, 200, 200, 200], [&doc_a, &doc_a, &doc_a, &doc_a]).is_ok());
    let (e_status, _) =
        compare_four_encodings([200, 200, 400, 200], [&doc_a, &doc_a, &doc_a, &doc_a]).unwrap_err();
    assert!(e_status.contains("status mismatch"));
    let (e_diff, _) =
        compare_four_encodings([200, 200, 200, 200], [&doc_a, &doc_a, &doc_b, &doc_a]).unwrap_err();
    assert!(e_diff.contains("POST_FORM"));
}

#[test]
fn test_compose_set_algebra_laws() {
    let mk = |codes: &[&str]| -> BTreeSet<(String, String)> {
        codes
            .iter()
            .map(|c| ("urn:cs".to_string(), (*c).to_string()))
            .collect()
    };
    let a = mk(&["A", "B", "C"]);
    let b = mk(&["B", "C", "D"]);
    assert!(check_set_union_law(&a, &b, &mk(&["A", "B", "C", "D"])).is_ok());
    assert!(check_set_union_law(&a, &b, &mk(&["A", "B", "C"])).is_err());

    assert!(check_set_difference_law(&a, &b, &mk(&["A"])).is_ok());
    assert!(check_set_difference_law(&a, &b, &mk(&["A", "B"])).is_err());

    assert!(check_set_intersection_expand_law(&a, &b, &mk(&["B", "C"])).is_ok());
    assert!(check_set_intersection_expand_law(&a, &b, &mk(&["B"])).is_err());

    assert!(check_set_intersection_validate_law("urn:cs", "B", true, true, true).is_ok());
    assert!(check_set_intersection_validate_law("urn:cs", "A", true, false, false).is_ok());
    assert!(check_set_intersection_validate_law("urn:cs", "B", true, true, false).is_err());
}

#[test]
fn test_closure_edges_normalization_and_order_invariance() {
    let cm_r4 = json!({
        "resourceType": "ConceptMap",
        "group": [{
            "source": "http://snomed.info/sct",
            "target": "http://snomed.info/sct",
            "element": [
                {
                    "code": "44054006",
                    "target": [{ "code": "73211009", "equivalence": "subsumes" }]
                },
                {
                    "code": "X2",
                    "target": [{ "code": "X1", "equivalence": "equal" }]
                }
            ]
        }]
    });
    let cm_r5 = json!({
        "resourceType": "ConceptMap",
        "group": [{
            "source": "http://snomed.info/sct",
            "target": "http://snomed.info/sct",
            "element": [
                {
                    "code": "44054006",
                    "target": [{ "code": "73211009", "relationship": "source-is-narrower-than-target" }]
                },
                {
                    "code": "X1",
                    "target": [{ "code": "X2", "relationship": "equivalent" }]
                }
            ]
        }]
    });
    let e4 = extract_closure_edges(&cm_r4).expect("r4 edges");
    let e5 = extract_closure_edges(&cm_r5).expect("r5 edges");
    assert_eq!(e4, e5);
    assert_eq!(e4.len(), 2);

    // Shuffled batches preserve exact multiset of concepts
    let items = vec!["A", "B", "C", "D", "E", "F", "G"];
    let mut rng = Rng::seed(42);
    let batches = make_shuffled_batches(&items, &mut rng);
    let mut flat: Vec<&str> = batches.into_iter().flatten().collect();
    flat.sort_unstable();
    assert_eq!(flat, items);

    // Order invariance check passes when equal and fails on missing edge
    assert!(verify_closure_order_invariance(&e4, &e4, &e4, &e4, &e4, &e4).is_ok());
    let mut missing_one = e4.clone();
    missing_one.pop_last();
    assert!(
        verify_closure_order_invariance(&e4, &e4, &missing_one, &e4, &e4, &e4)
            .unwrap_err()
            .contains("single-batch")
    );
    assert!(
        verify_closure_order_invariance(&e4, &missing_one, &e4, &e4, &e4, &e4)
            .unwrap_err()
            .contains("delta union")
    );
}

#[test]
fn test_xml_validation_and_normalization() {
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "result", "valueBoolean": true },
            { "name": "display", "valueString": "Male" }
        ]
    });
    let xml = to_xml(&params, Release::R4).expect("to_xml");
    let back = validate_and_convert_fhir_xml(&xml, Release::R4).expect("valid xml");
    let n1 = normalize_for_xml_json_cmp(&params, &[]);
    let n2 = normalize_for_xml_json_cmp(&back, &[]);
    assert!(strict_json_equal(&n1, &n2));
}

#[test]
fn test_summary_markdown_render() {
    let cfg = MetamorphicConfig {
        rust_url: "http://127.0.0.1:18511".to_string(),
        ..Default::default()
    };
    let mut f = MetaCheckResult::fail(
        "pg-r4-test",
        InvariantKind::PagingStitch,
        "inline_flat",
        "r4",
        "total mismatch",
        json!({}),
    );
    f.js_cross_check = JsCrossCheck::RustOnly;
    let summary = MetamorphicSummary::from_results(
        &cfg,
        &["r4".to_string()],
        vec![
            MetaCheckResult::pass("pg-r4-ok", InvariantKind::PagingStitch, "inline_flat", "r4"),
            f,
        ],
        1234.5,
    );
    let md = summary.render_markdown();
    assert!(md.contains("1/2 passed"));
    assert!(md.contains("RUST-ONLY"));
}
