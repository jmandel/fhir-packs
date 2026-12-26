use super::canon::{CONTAINS_PROP_EXT_URL, EXP_PROP_EXT_URL};
use super::upstream_bugs::{OO_MSG_ID_EXT_URL, TX_ISSUE_TYPE_SYSTEM};
use super::*;
use serde_json::json;

const FHIR_CT: &str = "application/fhir+json; charset=utf-8";

fn resp(status: u16, raw_body: impl Into<String>, ct: &str) -> HttpResponse {
    let mut headers = BTreeMap::new();
    if !ct.is_empty() {
        headers.insert("content-type".to_string(), ct.to_string());
    }
    HttpResponse {
        status,
        headers,
        raw_body: raw_body.into(),
        elapsed_ms: 1.0,
        non_utf8: None,
        transport_error: None,
    }
}

fn resp_json(status: u16, val: &Value, ct: &str) -> HttpResponse {
    resp(status, serde_json::to_string(val).unwrap(), ct)
}

fn resp_with_headers(
    status: u16,
    raw_body: impl Into<String>,
    ct: &str,
    extra: &[(&str, &str)],
) -> HttpResponse {
    let mut r = resp(status, raw_body, ct);
    for (k, v) in extra {
        r.headers.insert((*k).to_string(), (*v).to_string());
    }
    r
}

fn default_case() -> FuzzCase {
    FuzzCase::get("c1", "test", "sub", "r4", "/ValueSet/$expand")
}

fn opts_strict() -> CompareOptions {
    CompareOptions::strict()
}

fn opts_extra() -> CompareOptions {
    CompareOptions::with_extra_properties()
}

// -----------------------------------------------------------------------
// 1-2. StrictEqualityTests
// -----------------------------------------------------------------------

#[test]
fn test_bool_int_float_distinguished() {
    assert!(!strict_json_equal(&json!(1), &json!(true)));
    assert!(!strict_json_equal(&json!(0), &json!(false)));
    assert!(!strict_json_equal(&json!(1), &json!(1.0)));
    assert!(!strict_json_equal(&json!([1]), &json!([true])));
    assert!(!strict_json_equal(&json!({"v": 0}), &json!({"v": false})));
    assert!(strict_json_equal(
        &json!({"a": [1, true, 1.0, "x"]}),
        &json!({"a": [1, true, 1.0, "x"]})
    ));
}

#[test]
fn test_compare_1_vs_true_0_vs_false_1_vs_1_0() {
    let pairs = [
        (json!(1), json!(true)),
        (json!(0), json!(false)),
        (json!(1), json!(1.0)),
        (json!([1]), json!([true])),
        (json!([0]), json!([false])),
        (json!([1]), json!([1.0])),
    ];
    let case = default_case();
    for (r_val, j_val) in pairs {
        let r_doc =
            json!({"resourceType": "Parameters", "parameter": [{"name": "x", "val": r_val}]});
        let j_doc =
            json!({"resourceType": "Parameters", "parameter": [{"name": "x", "val": j_val}]});
        let res = compare_responses(
            &case,
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        );
        assert_ne!(res.tier, Tier::ByteExact);
        assert_ne!(res.tier, Tier::CanonicalExact);
        assert_eq!(res.tier, Tier::SemanticDiff);
        assert!(
            res.diffs.iter().any(|d| d.kind == "type"),
            "Expected type diff for {r_val} vs {j_val}: {:?}",
            res.diffs
        );
    }
}

// -----------------------------------------------------------------------
// 3-5. DuplicateJsonKeyTests
// -----------------------------------------------------------------------

#[test]
fn test_duplicate_key_in_rust_is_semantic_diff() {
    let rust_raw = r#"{"resourceType":"ValueSet","status":"draft","status":"active"}"#;
    let js_raw = r#"{"resourceType":"ValueSet","status":"active"}"#;
    let dups = detect_duplicate_json_keys(rust_raw);
    assert_eq!(dups, vec!["$.status"]);

    let res = compare_responses(
        &default_case(),
        &resp(200, rust_raw, FHIR_CT),
        &resp(200, js_raw, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
    assert!(!res.key_order_exact);
    assert!(
        res.diffs
            .iter()
            .any(|d| d.kind == "duplicate_json_key" && d.path == "$.status")
    );
}

#[test]
fn test_nested_duplicate_key_in_rust_never_byte_exact() {
    let rust_raw = r#"{"resourceType":"ValueSet","expansion":{"contains":[{"code":"a","display":"X","display":"Y"}]}}"#;
    let js_raw =
        r#"{"resourceType":"ValueSet","expansion":{"contains":[{"code":"a","display":"Y"}]}}"#;
    let res = compare_responses(
        &default_case(),
        &resp(200, rust_raw, FHIR_CT),
        &resp(200, js_raw, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
    assert!(res.diffs.iter().any(|d| {
        d.kind == "duplicate_json_key" && d.path == "$.expansion.contains[0].display"
    }));
}

#[test]
fn test_both_same_dup_key_never_byte_exact() {
    let raw = r#"{"a":1,"a":2}"#;
    let res = compare_responses(
        &default_case(),
        &resp(200, raw, FHIR_CT),
        &resp(200, raw, FHIR_CT),
        &opts_strict(),
    );
    assert_ne!(res.tier, Tier::ByteExact);
    assert_eq!(res.tier, Tier::CanonicalExact);
    assert!(!res.key_order_exact);
}

// -----------------------------------------------------------------------
// 6-13. HeaderAndContentTypeTests
// -----------------------------------------------------------------------

#[test]
fn test_content_type_mismatch_is_semantic_diff() {
    let doc = r#"{"resourceType":"Parameters","parameter":[]}"#;
    let res = compare_responses(
        &default_case(),
        &resp(200, doc, "text/plain; charset=utf-8"),
        &resp(200, doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
    assert!(!res.content_type_exact);
    assert!(
        res.diffs
            .iter()
            .any(|d| d.kind == "header" && d.path == "header.content-type")
    );
}

#[test]
fn test_content_type_charset_and_whitespace_ignored() {
    let doc = r#"{"resourceType":"Parameters","parameter":[]}"#;
    let res = compare_responses(
        &default_case(),
        &resp(200, doc, "application/fhir+json; charset=utf-8"),
        &resp(200, doc, "application/fhir+json"),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::ByteExact);
    assert!(res.content_type_exact);
}

#[test]
fn test_empty_content_type_on_204_and_head_ok() {
    let mut case = default_case();
    case.method = "HEAD".to_string();
    let res = compare_responses(
        &case,
        &resp(204, "", ""),
        &resp(204, "", ""),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::ByteExact);
    assert!(res.content_type_exact);
}

#[test]
fn test_location_header_mismatch_on_301_is_semantic_diff() {
    let res = compare_responses(
        &default_case(),
        &resp_with_headers(
            301,
            "",
            "",
            &[("location", "http://127.0.0.1:9001/r4/wrong")],
        ),
        &resp_with_headers(
            301,
            "",
            "",
            &[("location", "http://127.0.0.1:9002/r4/metadata")],
        ),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
    assert!(
        res.diffs
            .iter()
            .any(|d| d.kind == "header" && d.path == "header.location")
    );
}

#[test]
fn test_location_header_loopback_port_masked() {
    let res = compare_responses(
        &default_case(),
        &resp_with_headers(
            301,
            "",
            "",
            &[("location", "http://127.0.0.1:19730/r4/metadata")],
        ),
        &resp_with_headers(
            301,
            "",
            "",
            &[("location", "http://127.0.0.1:28000/r4/metadata")],
        ),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::ByteExact);
}

#[test]
fn test_options_cors_headers_compared() {
    let mut case = default_case();
    case.method = "OPTIONS".to_string();

    let res_diff = compare_responses(
        &case,
        &resp_with_headers(
            204,
            "",
            "",
            &[
                ("access-control-allow-origin", "*"),
                ("access-control-allow-methods", "GET, POST"),
            ],
        ),
        &resp_with_headers(
            204,
            "",
            "",
            &[
                ("access-control-allow-origin", "*"),
                ("access-control-allow-methods", "GET, POST, OPTIONS"),
            ],
        ),
        &opts_strict(),
    );
    assert_eq!(res_diff.tier, Tier::SemanticDiff);
    assert!(
        res_diff
            .diffs
            .iter()
            .any(|d| d.path == "header.access-control-allow-methods")
    );

    let res_ok = compare_responses(
        &case,
        &resp_with_headers(
            204,
            "",
            "",
            &[
                ("access-control-allow-origin", "*"),
                ("access-control-allow-methods", "POST, GET, OPTIONS"),
            ],
        ),
        &resp_with_headers(
            204,
            "",
            "",
            &[
                ("access-control-allow-origin", "*"),
                ("access-control-allow-methods", "GET, OPTIONS, POST"),
            ],
        ),
        &opts_strict(),
    );
    assert_eq!(res_ok.tier, Tier::ByteExact);
}

#[test]
fn test_options_allow_header_compared() {
    let mut case = default_case();
    case.method = "OPTIONS".to_string();

    let res_ok = compare_responses(
        &case,
        &resp_with_headers(204, "", "", &[("Allow", "POST, GET, OPTIONS")]),
        &resp_with_headers(204, "", "", &[("allow", "GET, OPTIONS, POST")]),
        &opts_strict(),
    );
    assert_eq!(res_ok.tier, Tier::ByteExact);

    let res_diff = compare_responses(
        &case,
        &resp_with_headers(204, "", "", &[("Allow", "GET, POST")]),
        &resp_with_headers(204, "", "", &[("allow", "GET, POST, OPTIONS")]),
        &opts_strict(),
    );
    assert_eq!(res_diff.tier, Tier::SemanticDiff);
    assert!(res_diff.diffs.iter().any(|d| d.path == "header.allow"));
}

#[test]
fn test_x_cache_id_presence_compared_uuid_masked() {
    let doc = r#"{"resourceType":"Parameters","parameter":[]}"#;
    let case = FuzzCase::get("c1", "cache", "start", "r4", "/$cache-control?mode=start");

    let res_ok = compare_responses(
        &case,
        &resp_with_headers(
            200,
            doc,
            FHIR_CT,
            &[("x-cache-id", "11111111-1111-1111-1111-111111111111")],
        ),
        &resp_with_headers(
            200,
            doc,
            FHIR_CT,
            &[("x-cache-id", "22222222-2222-2222-2222-222222222222")],
        ),
        &opts_strict(),
    );
    assert_eq!(res_ok.tier, Tier::ByteExact);

    let res_missing = compare_responses(
        &case,
        &resp(200, doc, FHIR_CT),
        &resp_with_headers(
            200,
            doc,
            FHIR_CT,
            &[("x-cache-id", "22222222-2222-2222-2222-222222222222")],
        ),
        &opts_strict(),
    );
    assert_eq!(res_missing.tier, Tier::SemanticDiff);
    assert!(
        res_missing
            .diffs
            .iter()
            .any(|d| d.path == "header.x-cache-id")
    );
}

// -----------------------------------------------------------------------
// 14-16. SortSensitivityTests
// -----------------------------------------------------------------------

#[test]
fn test_sort_sensitive_keeps_reordered_contains_semantic() {
    let r_doc = json!({
        "resourceType": "ValueSet",
        "expansion": {"contains": [{"code": "B"}, {"code": "A"}]},
    });
    let j_doc = json!({
        "resourceType": "ValueSet",
        "expansion": {"contains": [{"code": "A"}, {"code": "B"}]},
    });

    let unsorted_case = FuzzCase::get("c1", "f", "s", "r4", "/ValueSet/$expand?url=u");
    let res_unsorted = compare_responses(
        &unsorted_case,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_unsorted.tier, Tier::OrderOnlyDiff);

    let sorted_case = FuzzCase::get("c2", "f", "s", "r4", "/ValueSet/$expand?url=u&sort=code");
    let res_sorted = compare_responses(
        &sorted_case,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_sorted.tier, Tier::SemanticDiff);
}

#[test]
fn test_sort_sensitive_keeps_reordered_bundle_entry_semantic() {
    let r_doc = json!({"resourceType": "Bundle", "type": "searchset", "entry": [{"fullUrl": "u2"}, {"fullUrl": "u1"}]});
    let j_doc = json!({"resourceType": "Bundle", "type": "searchset", "entry": [{"fullUrl": "u1"}, {"fullUrl": "u2"}]});
    let case = FuzzCase::get("c1", "f", "s", "r4", "/ValueSet?_sort=url");
    let res = compare_responses(
        &case,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
}

#[test]
fn test_is_sort_sensitive() {
    let c1 = FuzzCase::get("1", "f", "s", "r4", "/ValueSet/$expand?url=u&sort=code");
    let c2 = FuzzCase::get("2", "f", "s", "r4", "/ValueSet?_sort=url");
    let c3 = FuzzCase::post(
        "3",
        "f",
        "s",
        "r4",
        "/ValueSet/$expand",
        json!({"resourceType": "Parameters", "parameter": [{"name": "sort", "valueCode": "display"}]}),
    );
    let c4 = FuzzCase::post(
        "4",
        "f",
        "s",
        "r4",
        "/ValueSet/$expand",
        json!({"resourceType": "ValueSet", "compose": {"include": [{"concept": [{"code": "a", "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 1}]}]}]}}),
    );
    let c5 = FuzzCase::get("5", "f", "s", "r4", "/ValueSet/$expand?url=u");

    assert!(is_sort_sensitive(&c1));
    assert!(is_sort_sensitive(&c2));
    assert!(is_sort_sensitive(&c3));
    assert!(is_sort_sensitive(&c4));
    assert!(!is_sort_sensitive(&c5));
}

// -----------------------------------------------------------------------
// 17-22. MaskingAndTextScopeTests
// -----------------------------------------------------------------------

#[test]
fn test_valueset_date_not_masked() {
    let r_doc =
        json!({"resourceType": "ValueSet", "date": "2025-01-01T00:00:00Z", "status": "active"});
    let j_doc =
        json!({"resourceType": "ValueSet", "date": "2026-06-15T12:00:00Z", "status": "active"});
    let res = compare_responses(
        &default_case(),
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
    assert_eq!(canonicalize_value(&r_doc)["date"], "2025-01-01T00:00:00Z");
}

#[test]
fn test_implicit_valueset_dates_masked_snomed_loinc_omop_icd11() {
    let implicit_urls = [
        "http://snomed.info/sct?fhir_vs=isa/73211009",
        "http://loinc.org/vs/LL360-9",
        "https://fhir-terminology.ohdsi.org/ValueSet/all",
        "http://id.who.int/icd/release/11/mms?fhir_vs",
    ];
    for url in implicit_urls {
        let r_doc = json!({"resourceType": "ValueSet", "url": url, "date": "2025-01-01T00:00:00Z"});
        let j_doc = json!({"resourceType": "ValueSet", "url": url, "date": "2026-06-15T12:00:00Z"});
        let res = compare_responses(
            &default_case(),
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        );
        assert_eq!(
            res.tier,
            Tier::ByteExact,
            "Expected implicit ValueSet date masked for {url}"
        );
    }

    // Static ValueSet with ordinary URL must NOT have date masked
    let r_static = json!({"resourceType": "ValueSet", "url": "http://hl7.org/fhir/ValueSet/administrative-gender", "date": "2025-01-01T00:00:00Z"});
    let j_static = json!({"resourceType": "ValueSet", "url": "http://hl7.org/fhir/ValueSet/administrative-gender", "date": "2026-06-15T12:00:00Z"});
    let res_static = compare_responses(
        &default_case(),
        &resp_json(200, &r_static, FHIR_CT),
        &resp_json(200, &j_static, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_static.tier, Tier::SemanticDiff);
}

#[test]
fn test_capability_and_conceptmap_date_masked() {
    for rt in [
        "CapabilityStatement",
        "TerminologyCapabilities",
        "ConceptMap",
    ] {
        let r_doc = json!({"resourceType": rt, "date": "2025-01-01T00:00:00Z"});
        let j_doc = json!({"resourceType": rt, "date": "2026-06-15T12:00:00Z"});
        let res = compare_responses(
            &default_case(),
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        );
        assert_eq!(res.tier, Tier::ByteExact, "Expected {rt}.date to be masked");
    }
}

#[test]
fn test_codeable_concept_text_is_semantic_not_text_only() {
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [{"name": "codeableConcept", "valueCodeableConcept": {"text": "Male"}}],
    });
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [{"name": "codeableConcept", "valueCodeableConcept": {"text": "Female"}}],
    });
    assert!(!is_text_only_diff(&r_doc, &j_doc));
    let res = compare_responses(
        &default_case(),
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
}

#[test]
fn test_operation_outcome_details_text_is_text_only() {
    let r_doc = json!({
        "resourceType": "OperationOutcome",
        "text": {"status": "generated", "div": "<div>Rust msg</div>"},
        "issue": [{"severity": "error", "code": "invalid", "details": {"text": "Rust wording"}, "diagnostics": "r-diag"}],
    });
    let j_doc = json!({
        "resourceType": "OperationOutcome",
        "text": {"status": "generated", "div": "<div>JS msg</div>"},
        "issue": [{"severity": "error", "code": "invalid", "details": {"text": "JS wording"}, "diagnostics": "j-diag"}],
    });
    assert!(is_text_only_diff(&r_doc, &j_doc));
    let res = compare_responses(
        &default_case(),
        &resp_json(400, &r_doc, FHIR_CT),
        &resp_json(400, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    // Never masked as ByteExact / CanonicalExact
    assert_eq!(res.tier, Tier::SemanticDiff);
}

#[test]
fn test_dynamic_expansion_identifier_timestamp_meta_and_bundle_id_masked() {
    let r_vs = json!({
        "resourceType": "ValueSet",
        "meta": {"lastUpdated": "2026-01-01T00:00:00.123Z"},
        "expansion": {
            "identifier": "urn:uuid:11111111-1111-1111-1111-111111111111",
            "timestamp": "2026-01-01T00:00:00Z",
            "contains": [{"code": "A"}]
        }
    });
    let j_vs = json!({
        "resourceType": "ValueSet",
        "meta": {"lastUpdated": "2026-02-02T12:34:56+02:00"},
        "expansion": {
            "identifier": "urn:uuid:22222222-2222-2222-2222-222222222222",
            "timestamp": "2026-02-02T12:34:56Z",
            "contains": [{"code": "A"}]
        }
    });
    let res = compare_responses(
        &default_case(),
        &resp_json(200, &r_vs, FHIR_CT),
        &resp_json(200, &j_vs, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::ByteExact);

    let r_b = json!({
        "resourceType": "Bundle",
        "id": "11111111-1111-1111-1111-111111111111",
        "timestamp": "2026-01-01T00:00:00Z",
        "link": [{"relation": "self", "url": "http://127.0.0.1:9001/r4/CodeSystem"}]
    });
    let j_b = json!({
        "resourceType": "Bundle",
        "id": "22222222-2222-2222-2222-222222222222",
        "timestamp": "2026-02-02T12:34:56Z",
        "link": [{"relation": "self", "url": "http://127.0.0.1:28000/r4/CodeSystem"}]
    });
    let res_b = compare_responses(
        &default_case(),
        &resp_json(200, &r_b, FHIR_CT),
        &resp_json(200, &j_b, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_b.tier, Tier::ByteExact);
}

// -----------------------------------------------------------------------
// 23-32. SurgicalOracleIssueTests (all 9 rules + Rust 500 + transport)
// -----------------------------------------------------------------------

#[test]
fn test_rule1_offline_does_not_mask_rust_500() {
    let j_doc = json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception", "diagnostics": "Non-loopback access disabled"}]});
    let r_500 = json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception", "diagnostics": "Rust panic"}]});
    let res_both_500 = compare_responses(
        &default_case(),
        &resp_json(500, &r_500, FHIR_CT),
        &resp_json(500, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_ne!(res_both_500.tier, Tier::OracleOffline);

    let r_200 = json!({"resourceType": "Parameters", "parameter": [{"name": "result", "valueBoolean": true}]});
    let res_ok = compare_responses(
        &default_case(),
        &resp_json(200, &r_200, FHIR_CT),
        &resp_json(500, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_ok.tier, Tier::OracleOffline);
    assert_eq!(
        res_ok.oracle_issue.as_deref(),
        Some("ORACLE_OFFLINE:js_hgvs_no_network")
    );
}

#[test]
fn test_rule2_js_500_does_not_mask_malformed_rust_400() {
    let j_500 = json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception"}]});

    // Empty / malformed Rust 400 -> must NOT be UPSTREAM_JS_BUG
    let res_bad1 = compare_responses(
        &default_case(),
        &resp(400, "{}", FHIR_CT),
        &resp_json(500, &j_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_bad1.tier, Tier::StatusDiff);

    let res_bad2 = compare_responses(
        &default_case(),
        &resp_json(
            400,
            &json!({"resourceType": "OperationOutcome", "issue": []}),
            FHIR_CT,
        ),
        &resp_json(500, &j_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_bad2.tier, Tier::StatusDiff);

    let res_bad3 = compare_responses(
        &default_case(),
        &resp_json(400, &json!({"resourceType": "Parameters"}), FHIR_CT),
        &resp_json(500, &j_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_bad3.tier, Tier::StatusDiff);

    // Valid Rust OperationOutcome with non-empty issue -> UPSTREAM_JS_BUG
    let r_good = json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "invalid"}]});
    let res_good = compare_responses(
        &default_case(),
        &resp_json(400, &r_good, FHIR_CT),
        &resp_json(500, &j_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_good.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res_good.oracle_issue.as_deref(),
        Some("UPSTREAM_JS_BUG:js_500_crash(rust=400)")
    );
}

#[test]
fn test_transport_errors_and_rust_500_tiers() {
    let ok = resp_json(200, &json!({"resourceType": "Parameters"}), FHIR_CT);

    let mut rust_err = ok.clone();
    rust_err.transport_error = Some("connection refused".to_string());
    let res_r = compare_responses(&default_case(), &rust_err, &ok, &opts_strict());
    assert_eq!(res_r.tier, Tier::RustServerError);

    let mut js_err = ok.clone();
    js_err.transport_error = Some("timed out".to_string());
    let res_j = compare_responses(&default_case(), &ok, &js_err, &opts_strict());
    assert_eq!(res_j.tier, Tier::OracleTransportError);
    assert!(res_j.oracle_issue.is_none());
    assert!(
        res_j
            .signature
            .starts_with("ORACLE_TRANSPORT_ERROR:transport:")
    );

    let r_500 = resp_json(
        500,
        &json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception"}]}),
        FHIR_CT,
    );
    let res_500 = compare_responses(&default_case(), &r_500, &ok, &opts_strict());
    assert_eq!(res_500.tier, Tier::RustServerError);
}

// -----------------------------------------------------------------------
// 33-37. StripExtraRustPropsTests
// -----------------------------------------------------------------------

#[test]
fn test_strips_valid_extra_lookup_property() {
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "active"}]},
        ],
    });
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "active"}]},
            {"name": "property", "part": [{"name": "code", "valueCode": "localNote"}, {"name": "value", "valueString": "hi"}]},
        ],
    });
    let (_, stripped) = strip_extra_rust_props(&r_doc, &j_doc);
    assert!(!stripped.is_empty());

    let res = compare_responses(
        &default_case(),
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_extra(),
    );
    assert_eq!(res.tier, Tier::ExtraPropsOnlyDiff);
}

#[test]
fn test_allow_extra_properties_false_keeps_semantic_diff() {
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "active"}]},
        ],
    });
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "active"}]},
            {"name": "property", "part": [{"name": "code", "valueCode": "localNote"}, {"name": "value", "valueString": "hi"}]},
        ],
    });
    let res = compare_responses(
        &default_case(),
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::SemanticDiff);
}

#[test]
fn test_does_not_strip_contradictory_duplicate_property() {
    // 1. $lookup Parameters: bogus status=retired alongside status=active
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "active"}]},
        ],
    });
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "active"}]},
            {"name": "property", "part": [{"name": "code", "valueCode": "status"}, {"name": "value", "valueCode": "retired"}]},
        ],
    });
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_extra()
        )
        .tier,
        Tier::SemanticDiff
    );

    // 2. R5 contains[].property: bogus status=retired alongside status=active
    let j_vs = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "contains": [{"code": "A", "property": [{"code": "status", "valueCode": "active"}]}],
        },
    });
    let r_vs = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "contains": [{"code": "A", "property": [{"code": "status", "valueCode": "active"}, {"code": "status", "valueCode": "retired"}]}],
        },
    });
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &r_vs, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_extra()
        )
        .tier,
        Tier::SemanticDiff
    );

    // 3. R4 contains[].extension: bogus duplicate status=retired alongside status=active
    let j_r4 = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "contains": [{
                "code": "A",
                "extension": [{"url": CONTAINS_PROP_EXT_URL, "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "active"}]}],
            }],
        },
    });
    let r_r4 = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "contains": [{
                "code": "A",
                "extension": [
                    {"url": CONTAINS_PROP_EXT_URL, "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "active"}]},
                    {"url": CONTAINS_PROP_EXT_URL, "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "retired"}]},
                ],
            }],
        },
    });
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &r_r4, FHIR_CT),
            &resp_json(200, &j_r4, FHIR_CT),
            &opts_extra()
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_strips_r4_supp_00058_uri_subextension_and_supp_00052_ucum_props() {
    // supp-00058: extra `uri` sub-extension inside R4 extension-ValueSet.expansion.property
    let j_58 = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "extension": [{"url": EXP_PROP_EXT_URL, "extension": [{"url": "code", "valueCode": "localNote"}]}],
            "contains": [{"code": "A"}],
        },
    });
    let r_58 = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "extension": [{
                "url": EXP_PROP_EXT_URL,
                "extension": [
                    {"url": "code", "valueCode": "localNote"},
                    {"url": "uri", "valueUri": "http://example.org/localNote"},
                ],
            }],
            "contains": [{"code": "A"}],
        },
    });
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &r_58, FHIR_CT),
            &resp_json(200, &j_58, FHIR_CT),
            &opts_extra()
        )
        .tier,
        Tier::ExtraPropsOnlyDiff
    );

    // supp-00052: extra R4 expansion.property & contains.property extensions on UCUM/URI
    let j_52 = json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "mg"}]}});
    let r_52 = json!({
        "resourceType": "ValueSet",
        "expansion": {
            "extension": [{"url": EXP_PROP_EXT_URL, "extension": [{"url": "code", "valueCode": "localNote"}]}],
            "contains": [{
                "code": "mg",
                "extension": [{"url": CONTAINS_PROP_EXT_URL, "extension": [{"url": "code", "valueCode": "localNote"}, {"url": "value", "valueString": "milligram"}]}],
            }],
        },
    });
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &r_52, FHIR_CT),
            &resp_json(200, &j_52, FHIR_CT),
            &opts_extra()
        )
        .tier,
        Tier::ExtraPropsOnlyDiff
    );
}

#[test]
fn test_strip_extra_props_does_not_conflate_bool_and_int() {
    let j_vs = json!({
        "resourceType": "ValueSet",
        "expansion": {"contains": [{"code": "A", "property": [{"code": "flag", "valueBoolean": true}]}]},
    });
    let r_vs = json!({
        "resourceType": "ValueSet",
        "expansion": {"contains": [{"code": "A", "property": [{"code": "flag", "valueBoolean": 1}]}]},
    });
    let (cleaned, stripped) = strip_extra_rust_props(&r_vs, &j_vs);
    assert!(stripped.is_empty());
    assert!(!strict_json_equal(&cleaned, &j_vs));
}

// -----------------------------------------------------------------------
// 38-41. CanonicalExact, Invalid JSON masking, Non-JSON, Cluster signatures
// -----------------------------------------------------------------------

#[test]
fn test_key_order_diff_is_canonical_exact_not_byte_exact() {
    let r_raw = r#"{"a":1,"b":2}"#;
    let j_raw = r#"{"b":2,"a":1}"#;
    let res = compare_responses(
        &default_case(),
        &resp(200, r_raw, FHIR_CT),
        &resp(200, j_raw, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::CanonicalExact);
    assert!(!res.key_order_exact);
    assert!(res.diffs.is_empty());
}

#[test]
fn test_invalid_json_syntax_error_wording_masked() {
    let r_doc = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "invalid", "diagnostics": "Invalid JSON: expected value at line 1 column 1"}]
    });
    let j_doc = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "invalid", "diagnostics": "Invalid JSON: Unexpected token 'x'"}]
    });
    let res = compare_responses(
        &default_case(),
        &resp_json(400, &r_doc, FHIR_CT),
        &resp_json(400, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::ByteExact);
}

#[test]
fn test_non_json_body_comparison() {
    let r_same = resp(200, "plain text http://127.0.0.1:9001/r4/ok", "text/plain");
    let j_same = resp(200, "plain text http://127.0.0.1:28000/r4/ok", "text/plain");
    let res_ok = compare_responses(&default_case(), &r_same, &j_same, &opts_strict());
    assert_eq!(res_ok.tier, Tier::ByteExact);

    let r_diff = resp(200, "hello", "text/plain");
    let j_diff = resp(200, "world", "text/plain");
    let res_diff = compare_responses(&default_case(), &r_diff, &j_diff, &opts_strict());
    assert_eq!(res_diff.tier, Tier::SemanticDiff);
    assert!(res_diff.diffs.iter().any(|d| d.kind == "non_json"));
}

#[test]
fn test_cluster_signature_grouping_and_normalization() {
    let r_doc = json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "A"}, {"code": "X"}]}});
    let j_doc = json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "A"}, {"code": "Y"}]}});

    let c1 = FuzzCase::get("c1", "f", "s", "r4", "/ValueSet/$expand?url=http://a");
    let c2 = FuzzCase::get("c2", "f", "s", "r4", "/ValueSet/$expand?url=http://b");
    let res1 = compare_responses(
        &c1,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    let res2 = compare_responses(
        &c2,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(cluster_signature(&c1, &res1), cluster_signature(&c2, &res2));
    assert!(
        cluster_signature(&c1, &res1)
            .starts_with("GET /ValueSet/$expand | SEMANTIC_DIFF:value@$.expansion.contains[].code")
    );

    // Instance read normalizes resource ID to :id
    let c_id1 = FuzzCase::get("i1", "f", "s", "r4", "/CodeSystem/snomed-1");
    let c_id2 = FuzzCase::get("i2", "f", "s", "r4", "/CodeSystem/loinc-2");
    assert_eq!(
        cluster_signature(&c_id1, &res1),
        cluster_signature(&c_id2, &res2)
    );
    assert!(cluster_signature(&c_id1, &res1).starts_with("GET /CodeSystem/:id | "));

    // Exact matches cluster simply by tier
    let exact = compare_responses(
        &c1,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &r_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(cluster_signature(&c1, &exact), "BYTE_EXACT");
}

// -----------------------------------------------------------------------
// 42-47. C2/C3/C5 & Surgical ?fhir_vs=refset (SNOMEDCTReferenceSetList)
// -----------------------------------------------------------------------

#[test]
fn test_refset_list_sorted_vs_legacy_cache_accepted_and_rejected_cases() {
    let refset_case = FuzzCase::get(
        "rs1",
        "editions_v2_deep",
        "sct-imp-refsets",
        "r4",
        "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=refset",
    );

    let entry_a = json!({
        "system": "http://snomed.info/sct",
        "version": "http://snomed.info/sct/900000000000207008/version/20260701",
        "code": "447562003",
        "display": "ICD-10 complex map reference set"
    });
    let entry_b = json!({
        "system": "http://snomed.info/sct",
        "version": "http://snomed.info/sct/900000000000207008/version/20260701",
        "code": "900000000000497000",
        "display": "CTV3 simple map reference set"
    });
    let entry_c = json!({
        "system": "http://snomed.info/sct",
        "version": "http://snomed.info/sct/900000000000207008/version/20260701",
        "code": "900000000000509007",
        "display": "US English language reference set"
    });

    // Legacy JS .cache insertion order (unsorted by code)
    let js_legacy = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=refset",
        "name": "SNOMEDCTReferenceSetList",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-1111-1111-1111-111111111111",
            "timestamp": "2026-01-01T00:00:00Z",
            "total": 3,
            "contains": [entry_c.clone(), entry_a.clone(), entry_b.clone()]
        }
    });

    // 1. Rust sorted strictly ascending by code, exact same multiset -> REFSET_LIST_SORTED_VS_LEGACY_CACHE
    let rust_sorted = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=refset",
        "name": "SNOMEDCTReferenceSetList",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:22222222-2222-2222-2222-222222222222",
            "timestamp": "2026-01-01T00:00:01Z",
            "total": 3,
            "contains": [entry_a.clone(), entry_b.clone(), entry_c.clone()]
        }
    });
    let res_ok = compare_responses(
        &refset_case,
        &resp_json(200, &rust_sorted, FHIR_CT),
        &resp_json(200, &js_legacy, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_ok.tier, Tier::RefsetListSortedVsLegacyCache);
    assert_eq!(
        res_ok.signature,
        "REFSET_LIST_SORTED_VS_LEGACY_CACHE:list_order@$.expansion.contains"
    );

    // 2. Rust NOT sorted by code (even with exact same multiset) -> REJECTED as SEMANTIC_DIFF
    let rust_unsorted = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=refset",
        "name": "SNOMEDCTReferenceSetList",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:22222222-2222-2222-2222-222222222222",
            "timestamp": "2026-01-01T00:00:01Z",
            "total": 3,
            "contains": [entry_b.clone(), entry_a.clone(), entry_c.clone()]
        }
    });
    let res_unsorted = compare_responses(
        &refset_case,
        &resp_json(200, &rust_unsorted, FHIR_CT),
        &resp_json(200, &js_legacy, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_unsorted.tier, Tier::SemanticDiff);

    // 3. Any entry differs (e.g. display mismatch) -> REJECTED as SEMANTIC_DIFF
    let mut entry_b_bad = entry_b.clone();
    entry_b_bad["display"] = json!("Wrong display");
    let rust_wrong_entry = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=refset",
        "name": "SNOMEDCTReferenceSetList",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:22222222-2222-2222-2222-222222222222",
            "timestamp": "2026-01-01T00:00:01Z",
            "total": 3,
            "contains": [entry_a.clone(), entry_b_bad, entry_c.clone()]
        }
    });
    let res_wrong = compare_responses(
        &refset_case,
        &resp_json(200, &rust_wrong_entry, FHIR_CT),
        &resp_json(200, &js_legacy, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_wrong.tier, Tier::SemanticDiff);

    // 4. ?fhir_vs=refset/<id> (NOT ?fhir_vs=refset) -> ordering NOT relaxed (STILL ORDER_ONLY_DIFF)
    let refset_id_case = FuzzCase::get(
        "rs2",
        "editions_v2_deep",
        "sct-imp-refset-id",
        "r4",
        "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=refset/447562003",
    );
    let r_refset_id = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=refset/447562003",
        "name": "SNOMEDCTReferenceSetList",
        "status": "active",
        "expansion": {"contains": [entry_a.clone(), entry_b.clone()]}
    });
    let j_refset_id = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=refset/447562003",
        "name": "SNOMEDCTReferenceSetList",
        "status": "active",
        "expansion": {"contains": [entry_b.clone(), entry_a.clone()]}
    });
    let res_id = compare_responses(
        &refset_id_case,
        &resp_json(200, &r_refset_id, FHIR_CT),
        &resp_json(200, &j_refset_id, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_id.tier, Tier::OrderOnlyDiff);
}

#[test]
fn test_non_refset_expansion_reordered_remains_order_only_diff() {
    let case = FuzzCase::get(
        "ord1",
        "expand_snomed_ecl",
        "isa",
        "r4",
        "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=isa/73211009",
    );
    let r_doc = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=isa/73211009",
        "name": "SNOMEDCTIsa",
        "expansion": {"contains": [{"code": "100"}, {"code": "200"}]}
    });
    let j_doc = json!({
        "resourceType": "ValueSet",
        "url": "http://snomed.info/sct?fhir_vs=isa/73211009",
        "name": "SNOMEDCTIsa",
        "expansion": {"contains": [{"code": "200"}, {"code": "100"}]}
    });
    let res = compare_responses(
        &case,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::OrderOnlyDiff);
}

#[test]
fn test_both_5xx_exact_vs_rust_server_error() {
    let oo_500 = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "exception", "diagnostics": "getNextContext not supported by OMOP - too large to iterate"}]
    });
    // Canonically identical 500 JSON (even with different object key order) -> BOTH_5XX_EXACT (never BYTE_EXACT/CANONICAL_EXACT)
    let r_reordered = r#"{"issue":[{"diagnostics":"getNextContext not supported by OMOP - too large to iterate","code":"exception","severity":"error"}],"resourceType":"OperationOutcome"}"#;
    let res_same = compare_responses(
        &default_case(),
        &resp(500, r_reordered, FHIR_CT),
        &resp_json(500, &oo_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_same.tier, Tier::Both5xxExact);
    assert_eq!(res_same.signature, "BOTH_5XX_EXACT:500");
    assert_eq!(
        cluster_signature(&default_case(), &res_same),
        "BOTH_5XX_EXACT:500"
    );

    // Different 500 bodies (including JS offline error) -> MUST remain RUST_SERVER_ERROR!
    let js_offline = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "exception", "diagnostics": "Non-loopback access disabled"}]
    });
    let res_diff = compare_responses(
        &default_case(),
        &resp_json(500, &oo_500, FHIR_CT),
        &resp_json(500, &js_offline, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_diff.tier, Tier::RustServerError);

    // Mismatched 5xx status codes (500 vs 503) -> RUST_SERVER_ERROR
    let res_500_vs_503 = compare_responses(
        &default_case(),
        &resp_json(500, &oo_500, FHIR_CT),
        &resp_json(503, &oo_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_500_vs_503.tier, Tier::RustServerError);

    // Rust 500 vs JS 400 -> RUST_SERVER_ERROR
    let res_500_vs_400 = compare_responses(
        &default_case(),
        &resp_json(500, &oo_500, FHIR_CT),
        &resp_json(400, &oo_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_500_vs_400.tier, Tier::RustServerError);

    // Non-JSON 500 bodies -> RUST_SERVER_ERROR
    let res_non_json = compare_responses(
        &default_case(),
        &resp(500, "Internal Server Error", "text/plain"),
        &resp(500, "Internal Server Error", "text/plain"),
        &opts_strict(),
    );
    assert_eq!(res_non_json.tier, Tier::RustServerError);

    // Content-Type mismatch on identical 500 JSON -> RUST_SERVER_ERROR
    let res_ct_diff = compare_responses(
        &default_case(),
        &resp_json(500, &oo_500, "text/plain"),
        &resp_json(500, &oo_500, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_ct_diff.tier, Tier::RustServerError);
}

#[test]
fn test_c2_upstream_bug_rules_reject_broken_rust_responses() {
    // 1. Rule js_500: Rust 200 with empty Parameters (no `parameter` array) -> StatusDiff, NOT UPSTREAM_JS_BUG
    let j_500 = json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception"}]});
    let r_empty_params = json!({"resourceType": "Parameters"});
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &r_empty_params, FHIR_CT),
            &resp_json(500, &j_500, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Rule js_500: Rust 405 with empty object or non-OO -> StatusDiff, NOT UPSTREAM_JS_BUG
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(
                405,
                &json!({"resourceType": "Parameters", "parameter": []}),
                FHIR_CT
            ),
            &resp_json(500, &j_500, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Rule js_500: Rust 400 with issue missing severity/code -> StatusDiff
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(
                400,
                &json!({"resourceType": "OperationOutcome", "issue": [{}]}),
                FHIR_CT
            ),
            &resp_json(500, &j_500, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Rule js_500: Rust 200 with error OperationOutcome -> StatusDiff
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(200, &j_500, FHIR_CT),
            &resp_json(500, &j_500, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Rule js_500: Rust 400 with duplicate JSON keys -> StatusDiff
    let r_dup = r#"{"resourceType":"OperationOutcome","issue":[{"severity":"error","code":"invalid","code":"invalid"}]}"#;
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp(400, r_dup, FHIR_CT),
            &resp_json(500, &j_500, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );
}

#[test]
fn test_c3_js_transport_error_counted_as_diff_not_excluded() {
    let ok = resp_json(
        200,
        &json!({"resourceType": "Parameters", "parameter": [{"name": "result", "valueBoolean": true}]}),
        FHIR_CT,
    );
    let js_timeout = HttpResponse {
        status: 0,
        headers: BTreeMap::new(),
        raw_body: String::new(),
        elapsed_ms: 60000.0,
        non_utf8: None,
        transport_error: Some("transport error: operation timed out".to_string()),
    };
    let res = compare_responses(&default_case(), &ok, &js_timeout, &opts_strict());
    assert_eq!(res.tier, Tier::OracleTransportError);
    assert!(res.oracle_issue.is_none());
    assert!(res.diffs.iter().any(|d| d.kind == "transport_error"));
}

// -----------------------------------------------------------------------
// Narrow Accepted Non-Semantic Variation Tests (positive & negative)
// -----------------------------------------------------------------------

#[test]
fn test_non_semantic_ecl_parser_wording_positive_and_negative() {
    let make_ecl_oo = |code: &str, tx_type: &str, msg_id: Option<&str>, text: &str| {
        let mut issue = json!({
            "severity": "error",
            "code": code,
            "details": {
                "text": text,
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": tx_type}]
            }
        });
        if let Some(mid) = msg_id {
            issue["extension"] = json!([{"url": OO_MSG_ID_EXT_URL, "valueString": mid}]);
        }
        json!({"resourceType": "OperationOutcome", "issue": [issue]})
    };

    // Positive with both INVALID_ECL and VALUESET_CONTAINS_ECL_INVALID
    for mid in ["INVALID_ECL", "VALUESET_CONTAINS_ECL_INVALID"] {
        let r = make_ecl_oo(
            "invalid",
            "vs-invalid",
            Some(mid),
            "Invalid ECL expression: '((<<404684003': (syntax error at position 13: expected ')')",
        );
        let j = make_ecl_oo(
            "invalid",
            "vs-invalid",
            Some(mid),
            "Invalid ECL expression: '((<<404684003': (Parser error at token 4: Expected RPAREN, got EOF)",
        );
        let res = compare_responses(
            &default_case(),
            &resp_json(400, &r, FHIR_CT),
            &resp_json(400, &j, FHIR_CT),
            &opts_strict(),
        );
        assert_eq!(res.tier, Tier::KnownNonSemanticVariation);
        assert_eq!(res.signature, "NON_SEMANTIC:ecl_parser_wording");
        assert_eq!(
            cluster_signature(&default_case(), &res),
            "NON_SEMANTIC:ecl_parser_wording"
        );
    }

    // Negative 1: 400 vs 422 MUST NEVER be swallowed!
    let r_ok = make_ecl_oo(
        "invalid",
        "vs-invalid",
        Some("INVALID_ECL"),
        "Invalid ECL expression: '((<<404684003': (rust err)",
    );
    let j_ok = make_ecl_oo(
        "invalid",
        "vs-invalid",
        Some("INVALID_ECL"),
        "Invalid ECL expression: '((<<404684003': (js err)",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(400, &r_ok, FHIR_CT),
            &resp_json(422, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Negative 2: different issue.code -> SEMANTIC_DIFF
    let r_bad_code = make_ecl_oo(
        "processing",
        "vs-invalid",
        Some("INVALID_ECL"),
        "Invalid ECL expression: '((<<404684003': (rust err)",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(400, &r_bad_code, FHIR_CT),
            &resp_json(400, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: missing operationoutcome-message-id -> SEMANTIC_DIFF
    let r_no_mid = make_ecl_oo(
        "invalid",
        "vs-invalid",
        None,
        "Invalid ECL expression: '((<<404684003': (rust err)",
    );
    let j_no_mid = make_ecl_oo(
        "invalid",
        "vs-invalid",
        None,
        "Invalid ECL expression: '((<<404684003': (js err)",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(400, &r_no_mid, FHIR_CT),
            &resp_json(400, &j_no_mid, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 4: different expression prefix -> SEMANTIC_DIFF
    let r_diff_expr = make_ecl_oo(
        "invalid",
        "vs-invalid",
        Some("INVALID_ECL"),
        "Invalid ECL expression: 'OTHER': (rust err)",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(400, &r_diff_expr, FHIR_CT),
            &resp_json(400, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_non_semantic_invalid_regex_engine_wording_positive_and_negative() {
    let make_regex_oo = |code: &str, tx_type: &str, msg_id: Option<&str>, text: &str| {
        let mut issue = json!({
            "severity": "error",
            "code": code,
            "details": {
                "text": text,
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": tx_type}]
            }
        });
        if let Some(mid) = msg_id {
            issue["extension"] = json!([{"url": OO_MSG_ID_EXT_URL, "valueString": mid}]);
        }
        json!({"resourceType": "OperationOutcome", "issue": [issue]})
    };

    // Positive: advp-r4-00049 and advp-r5-00053 shapes (422 INVALID_REGEX, same pattern prefix)
    for (r_txt, j_txt) in [
        (
            "The regex '\\d+\\w*(' is not valid: regex parse error:\n    ^(?:\\d+\\w*()$ \n           ^\nerror: unclosed group",
            "The regex '\\d+\\w*(' is not valid: error parsing regexp: missing closing ): `^(?:\\d+\\w*()$`",
        ),
        (
            "The regex '[unclosed' is not valid: regex parse error:\n    ^(?:[unclosed)$\n        ^\nerror: unclosed character class",
            "The regex '[unclosed' is not valid: error parsing regexp: missing closing ]: `[unclosed)$`",
        ),
    ] {
        let r = make_regex_oo("exception", "vs-invalid", Some("INVALID_REGEX"), r_txt);
        let j = make_regex_oo("exception", "vs-invalid", Some("INVALID_REGEX"), j_txt);
        let res = compare_responses(
            &default_case(),
            &resp_json(422, &r, FHIR_CT),
            &resp_json(422, &j, FHIR_CT),
            &opts_strict(),
        );
        assert_eq!(res.tier, Tier::KnownNonSemanticVariation);
        assert_eq!(res.signature, "NON_SEMANTIC:invalid_regex_engine_wording");
        assert_eq!(
            cluster_signature(&default_case(), &res),
            "NON_SEMANTIC:invalid_regex_engine_wording"
        );
    }

    let r_ok = make_regex_oo(
        "exception",
        "vs-invalid",
        Some("INVALID_REGEX"),
        "The regex '[unclosed' is not valid: regex parse error",
    );
    let j_ok = make_regex_oo(
        "exception",
        "vs-invalid",
        Some("INVALID_REGEX"),
        "The regex '[unclosed' is not valid: error parsing regexp: missing closing ]",
    );

    // Negative 1: wrong HTTP status (400 vs 400 or 422 vs 400) -> NOT classified
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(400, &r_ok, FHIR_CT),
            &resp_json(400, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_ok, FHIR_CT),
            &resp_json(400, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Negative 2: different issue.code -> SEMANTIC_DIFF
    let r_bad_code = make_regex_oo(
        "invalid",
        "vs-invalid",
        Some("INVALID_REGEX"),
        "The regex '[unclosed' is not valid: regex parse error",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_bad_code, FHIR_CT),
            &resp_json(422, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: different tx-issue-type -> SEMANTIC_DIFF
    let r_bad_tx = make_regex_oo(
        "exception",
        "invalid-data",
        Some("INVALID_REGEX"),
        "The regex '[unclosed' is not valid: regex parse error",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_bad_tx, FHIR_CT),
            &resp_json(422, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 4: missing or different operationoutcome-message-id -> SEMANTIC_DIFF
    let r_no_mid = make_regex_oo(
        "exception",
        "vs-invalid",
        None,
        "The regex '[unclosed' is not valid: regex parse error",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_no_mid, FHIR_CT),
            &resp_json(422, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 5: different regex pattern prefix -> SEMANTIC_DIFF
    let r_diff_pat = make_regex_oo(
        "exception",
        "vs-invalid",
        Some("INVALID_REGEX"),
        "The regex '(other' is not valid: regex parse error",
    );
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_diff_pat, FHIR_CT),
            &resp_json(422, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 6: multi-issue OperationOutcome -> SEMANTIC_DIFF
    let r_two = json!({
        "resourceType": "OperationOutcome",
        "issue": [r_ok["issue"][0].clone(), r_ok["issue"][0].clone()]
    });
    let j_two = json!({
        "resourceType": "OperationOutcome",
        "issue": [j_ok["issue"][0].clone(), j_ok["issue"][0].clone()]
    });
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_two, FHIR_CT),
            &resp_json(422, &j_two, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 7: extra differing field (e.g. expression) -> SEMANTIC_DIFF
    let mut r_extra_expr = r_ok.clone();
    r_extra_expr["issue"][0]["expression"] = json!(["filter"]);
    assert_eq!(
        compare_responses(
            &default_case(),
            &resp_json(422, &r_extra_expr, FHIR_CT),
            &resp_json(422, &j_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_non_semantic_diagnostics_trace_param_positive_and_negative() {
    let req_with_diag = FuzzCase::post(
        "diag1",
        "http_features",
        "diag",
        "r4",
        "/ValueSet/$validate-code",
        json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "code", "valueCode": "A1"},
                {"name": "diagnostics", "valueBoolean": true}
            ]
        }),
    );
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": true},
            {"name": "diagnostics", "valueString": "Validated 1 coding(s) in 54 microseconds"}
        ]
    });
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": true},
            {"name": "diagnostics", "valueString": "0ms tx-op\n1ms done"}
        ]
    });

    // Positive
    let res = compare_responses(
        &req_with_diag,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res.signature, "NON_SEMANTIC:diagnostics_trace_param");

    let nested = |value: &str| {
        json!({"resourceType":"Parameters","parameter":[
        {"name":"property","part":[{"name":"diagnostics","valueString":value}]}]})
    };
    assert_eq!(
        compare_responses(
            &req_with_diag,
            &resp_json(200, &nested("a"), FHIR_CT),
            &resp_json(200, &nested("b"), FHIR_CT),
            &opts_strict()
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 1: request did NOT ask for diagnostics=true -> SEMANTIC_DIFF
    let req_no_diag = FuzzCase::post(
        "diag2",
        "http_features",
        "no-diag",
        "r4",
        "/ValueSet/$validate-code",
        json!({"resourceType": "Parameters", "parameter": [{"name": "code", "valueCode": "A1"}]}),
    );
    assert_eq!(
        compare_responses(
            &req_no_diag,
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: message ALSO differs -> SEMANTIC_DIFF
    let r_also_msg = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "message", "valueString": "Rust message"},
            {"name": "diagnostics", "valueString": "Validated 1 coding(s) in 54 microseconds"}
        ]
    });
    let j_also_msg = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "message", "valueString": "JS message"},
            {"name": "diagnostics", "valueString": "0ms tx-op\n1ms done"}
        ]
    });
    assert_eq!(
        compare_responses(
            &req_with_diag,
            &resp_json(200, &r_also_msg, FHIR_CT),
            &resp_json(200, &j_also_msg, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_non_semantic_metadata_server_identity_positive_and_negative() {
    let meta_tc = FuzzCase::get("m1", "rest_api", "tc", "r4", "/metadata?mode=terminology");
    let r_tc = json!({
        "resourceType": "TerminologyCapabilities",
        "id": "FhirServer",
        "url": "http://127.0.0.1:9001/r4/TerminologyCapabilities/tx",
        "version": "0.1.0",
        "name": "FHIRsmithNextR4Terminology",
        "title": "FHIRsmith Next R4 Terminology Capabilities",
        "status": "active",
        "date": "2026-11-17",
        "description": "Terminology Capability Statement for FHIR Terminology Server",
        "kind": "instance",
        "codeSystem": [{"uri": "http://hl7.org/fhir/administrative-gender"}]
    });
    let j_tc = json!({
        "resourceType": "TerminologyCapabilities",
        "id": "FhirServer",
        "url": "http://127.0.0.1:28000/r4/TerminologyCapabilities/tx",
        "version": "1.1.1-snapshot",
        "name": "FHIRTerminologyServer",
        "title": "FHIR Terminology Server",
        "status": "active",
        "date": "2026-12-06T00:55:14.220Z",
        "description": "FHIR Terminology Server",
        "kind": "instance",
        "codeSystem": [{"uri": "http://hl7.org/fhir/administrative-gender"}]
    });

    let res = compare_responses(
        &meta_tc,
        &resp_json(200, &r_tc, FHIR_CT),
        &resp_json(200, &j_tc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res.signature, "NON_SEMANTIC:metadata_server_identity");

    // Negative 1: semantic capability diff (format or codeSystem differs) -> MUST stay SEMANTIC_DIFF!
    let mut r_tc_sem_diff = r_tc.clone();
    r_tc_sem_diff["codeSystem"] = json!([]);
    assert_eq!(
        compare_responses(
            &meta_tc,
            &resp_json(200, &r_tc_sem_diff, FHIR_CT),
            &resp_json(200, &j_tc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    let meta_cs = FuzzCase::get("m2", "rest_api", "cs", "r5", "/metadata");
    let r_cs = json!({
        "resourceType": "CapabilityStatement",
        "status": "active",
        "kind": "instance",
        "name": "RustServer",
        "format": ["application/fhir+json"]
    });
    let j_cs = json!({
        "resourceType": "CapabilityStatement",
        "status": "active",
        "kind": "instance",
        "name": "JsServer",
        "format": ["application/fhir+xml", "application/fhir+json"]
    });
    assert_eq!(
        compare_responses(
            &meta_cs,
            &resp_json(200, &r_cs, FHIR_CT),
            &resp_json(200, &j_cs, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_non_semantic_cache_closed_prose_positive_and_negative() {
    let r_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "not-found",
            "extension": [{"url": OO_MSG_ID_EXT_URL, "valueString": "CACHE_ID_CLOSED"}],
            "details": {
                "text": "Cache-id '<SESSION_CID>' was closed by the client",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "cache-id-unknown"}]
            }
        }]
    });
    let j_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "not-found",
            "extension": [{"url": OO_MSG_ID_EXT_URL, "valueString": "CACHE_ID_CLOSED"}],
            "details": {
                "text": "The cache '<SESSION_CID>' was closed 0 seconds ago by the client, using $cache-control?mode=end",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "cache-id-unknown"}]
            }
        }]
    });

    // Positive 1: 404 on closed cache use
    let c_404 = FuzzCase::post(
        "cc1",
        "stateful_cache",
        "closed-use",
        "r4",
        "/ValueSet/$expand",
        json!({}),
    );
    let res_404 = compare_responses(
        &c_404,
        &resp_json(404, &r_oo, FHIR_CT),
        &resp_json(404, &j_oo, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_404.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res_404.signature, "NON_SEMANTIC:cache_closed_prose");

    // Positive 2: 200 on /$cache-control
    let c_200 = FuzzCase::post(
        "cc2",
        "stateful_cache",
        "check",
        "r4",
        "/$cache-control",
        json!({"resourceType": "Parameters", "parameter": [{"name": "mode", "valueCode": "check"}]}),
    );
    let r_200 = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "cache-id", "valueId": "<SESSION_CID>"},
            {"name": "valid", "valueBoolean": false},
            {"name": "outcome", "resource": r_oo}
        ]
    });
    let j_200 = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "cache-id", "valueId": "<SESSION_CID>"},
            {"name": "valid", "valueBoolean": false},
            {"name": "outcome", "resource": j_oo}
        ]
    });
    let res_200 = compare_responses(
        &c_200,
        &resp_json(200, &r_200, FHIR_CT),
        &resp_json(200, &j_200, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_200.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res_200.signature, "NON_SEMANTIC:cache_closed_prose");

    // Negative: missing CACHE_ID_CLOSED -> SEMANTIC_DIFF
    let r_bad = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "not-found", "details": {"text": "was closed by the client"}}]
    });
    let j_bad = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "not-found", "details": {"text": "different was closed by the client"}}]
    });
    assert_eq!(
        compare_responses(
            &c_404,
            &resp_json(404, &r_bad, FHIR_CT),
            &resp_json(404, &j_bad, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

// -----------------------------------------------------------------------
// Narrow Documented UPSTREAM_JS_BUG Classifiers (045-062)
// -----------------------------------------------------------------------

#[test]
fn test_upstream_045_vcl_and_code_filter_union() {
    let vcl_url =
        "http://fhir.org/VCL?v1=%28urn%3Av3%3Avcl%3Aanimals%29%28dog%2Cconcept%3C%3Cmammal%29";
    let exp_case = FuzzCase::post(
        "v3vcl-1",
        "v3_vcl",
        "and",
        "r4",
        "/ValueSet/$expand",
        json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": vcl_url}]}),
    );
    let r_exp = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "url": vcl_url,
        "expansion": {"total": 1, "contains": [{"system": "urn:v3:vcl:animals", "code": "dog"}]}
    });
    let j_exp = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "url": vcl_url,
        "expansion": {"total": 2, "contains": [{"system": "urn:v3:vcl:animals", "code": "dog"}, {"system": "urn:v3:vcl:animals", "code": "cat"}]}
    });
    let res = compare_responses(
        &exp_case,
        &resp_json(200, &r_exp, FHIR_CT),
        &resp_json(200, &j_exp, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res.signature,
        "UPSTREAM_JS_BUG:045_vcl_and_code_filter_union"
    );

    let mut mutated = r_exp.clone();
    mutated["expansion"]["offset"] = json!(12);
    assert_eq!(
        compare_responses(
            &exp_case,
            &resp_json(200, &mutated, FHIR_CT),
            &resp_json(200, &j_exp, FHIR_CT),
            &opts_strict()
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative: Rust returns a code NOT in JS -> SEMANTIC_DIFF
    let r_bad = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "url": vcl_url,
        "expansion": {"total": 1, "contains": [{"system": "urn:v3:vcl:animals", "code": "bird"}]}
    });
    assert_eq!(
        compare_responses(
            &exp_case,
            &resp_json(200, &r_bad, FHIR_CT),
            &resp_json(200, &j_exp, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Positive: $validate-code
    let vc_case = FuzzCase::post(
        "v3vcl-2",
        "v3_vcl",
        "vc",
        "r4",
        "/ValueSet/$validate-code",
        json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": vcl_url}, {"name": "code", "valueCode": "cat"}]}),
    );
    let r_vc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "system", "valueUri": "urn:v3:vcl:animals"},
            {"name": "code", "valueCode": "cat"},
            {"name": "message", "valueString": "The provided code 'urn:v3:vcl:animals#cat' is not in the value set"}
        ]
    });
    let j_vc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": true},
            {"name": "system", "valueUri": "urn:v3:vcl:animals"},
            {"name": "code", "valueCode": "cat"}
        ]
    });
    let res_vc = compare_responses(
        &vc_case,
        &resp_json(200, &r_vc, FHIR_CT),
        &resp_json(200, &j_vc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_vc.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res_vc.signature,
        "UPSTREAM_JS_BUG:045_vcl_and_code_filter_union"
    );
}

#[test]
fn test_upstream_055_matches_for_display_reversed_lang() {
    let make_case = |lang: Option<&str>| {
        let mut params = vec![
            json!({"name": "system", "valueUri": "urn:cs"}),
            json!({"name": "code", "valueCode": "P1"}),
            json!({
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": "urn:cs",
                    "status": "active",
                    "content": "complete",
                    "concept": [{
                        "code": "P1",
                        "display": "Parent EN",
                        "concept": [{
                            "code": "C1",
                            "display": "Child EN",
                            "designation": [{"language": "de", "value": "Deutsch C1"}]
                        }]
                    }]
                }
            }),
        ];
        if let Some(l) = lang {
            params.push(json!({"name": "displayLanguage", "valueCode": l}));
        }
        FuzzCase::post(
            "lk55",
            "lookup",
            "lang",
            "r5",
            "/CodeSystem/$lookup",
            json!({"resourceType": "Parameters", "parameter": params}),
        )
    };
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "property",
            "part": [
                {"name": "code", "valueCode": "child"},
                {"name": "value", "valueCode": "C1"},
                {"name": "description", "valueString": "Deutsch C1"}
            ]
        }]
    });
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "property",
            "part": [
                {"name": "code", "valueCode": "child"},
                {"name": "value", "valueCode": "C1"},
                {"name": "description", "valueString": "Child EN"}
            ]
        }]
    });

    // Positive with regional de-DE
    let res = compare_responses(
        &make_case(Some("de-DE")),
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res.signature,
        "UPSTREAM_JS_BUG:055_matchesForDisplay_reversed_lang"
    );

    let mut no_evidence = make_case(Some("de-DE"));
    no_evidence.body.as_mut().unwrap()["parameter"]
        .as_array_mut()
        .unwrap()
        .remove(2);
    assert_eq!(
        compare_responses(
            &no_evidence,
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict()
        )
        .tier,
        Tier::SemanticDiff
    );

    // Positive 2 (lk-r5-00067): displayLanguage=fr-BE matching fr designation on BOTH
    // a display-bearing parent (C1) and a displayless child (D2_2_C1 where JS falls back to "")
    let case_fr_be = FuzzCase::post(
        "lk-r5-00067",
        "lookup",
        "fr-be-displayless",
        "r5",
        "/CodeSystem/$lookup",
        json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": "urn:cs:fr"},
                {"name": "code", "valueCode": "D1_1_C2"},
                {"name": "displayLanguage", "valueCode": "fr-BE"},
                {
                    "name": "tx-resource",
                    "resource": {
                        "resourceType": "CodeSystem",
                        "url": "urn:cs:fr",
                        "status": "active",
                        "content": "complete",
                        "concept": [{
                            "code": "C1",
                            "display": "Alpha cardiac C1",
                            "designation": [{"language": "fr", "value": "Francais cardiac C1"}],
                            "concept": [{
                                "code": "D1_1_C2",
                                "display": "Renal cardiac D1_1_C2",
                                "concept": [{
                                    "code": "D2_2_C1",
                                    "designation": [{"language": "fr", "value": "Francais mild D2_2_C1"}]
                                }]
                            }]
                        }]
                    }
                }
            ]
        }),
    );
    let r_fr = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "property",
                "part": [
                    {"name": "code", "valueCode": "parent"},
                    {"name": "value", "valueCode": "C1"},
                    {"name": "description", "valueString": "Francais cardiac C1"}
                ]
            },
            {
                "name": "property",
                "part": [
                    {"name": "code", "valueCode": "child"},
                    {"name": "value", "valueCode": "D2_2_C1"},
                    {"name": "description", "valueString": "Francais mild D2_2_C1"}
                ]
            }
        ]
    });
    let j_fr = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "property",
                "part": [
                    {"name": "code", "valueCode": "parent"},
                    {"name": "value", "valueCode": "C1"},
                    {"name": "description", "valueString": "Alpha cardiac C1"}
                ]
            },
            {
                "name": "property",
                "part": [
                    {"name": "code", "valueCode": "child"},
                    {"name": "value", "valueCode": "D2_2_C1"},
                    {"name": "description", "valueString": ""}
                ]
            }
        ]
    });
    let res_fr = compare_responses(
        &case_fr_be,
        &resp_json(200, &r_fr, FHIR_CT),
        &resp_json(200, &j_fr, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_fr.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res_fr.signature,
        "UPSTREAM_JS_BUG:055_matchesForDisplay_reversed_lang"
    );

    // Negative: if D2_2_C1 actually HAS a default display in the CS yet JS emitted "", stay SEMANTIC_DIFF
    let mut case_fr_be_with_disp = case_fr_be.clone();
    case_fr_be_with_disp.body.as_mut().unwrap()["parameter"][3]["resource"]["concept"][0]["concept"]
        [0]["concept"][0]["display"] = json!("Default Mild D2_2_C1");
    assert_eq!(
        compare_responses(
            &case_fr_be_with_disp,
            &resp_json(200, &r_fr, FHIR_CT),
            &resp_json(200, &j_fr, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative: non-regional `de` -> SEMANTIC_DIFF
    assert_eq!(
        compare_responses(
            &make_case(Some("de")),
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative: no displayLanguage -> SEMANTIC_DIFF
    assert_eq!(
        compare_responses(
            &make_case(None),
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_upstream_bug_067_scg_concrete_ecl_dropped() {
    let req_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:v5:ecl:concrete",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": "http://snomed.info/sct",
                            "filter": [{
                                "property": "constraint",
                                "op": "=",
                                "value": "<< 373873005 : 1142139005 >= #100"
                            }]
                        }]
                    }
                }
            },
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "763158003 : 1142139005 = #500"}
        ]
    });
    let vc_case = FuzzCase::post(
        "v5pse-r4-00096",
        "procedural_search_and_ecl_deep",
        "ecl-vc-scg-concrete",
        "r4",
        "/ValueSet/$validate-code",
        req_body,
    );
    let r_ok = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": true},
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "763158003 : 1142139005 = #500"},
            {"name": "version", "valueString": "http://snomed.info/sct/900000000000207008/version/20260701"},
            {"name": "display", "valueString": "763158003|Medicinal product|:1142139005=#500"}
        ]
    });
    let j_false = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "763158003 : 1142139005 = #500"},
            {"name": "version", "valueString": "http://snomed.info/sct/900000000000207008/version/20260701"},
            {"name": "display", "valueString": "763158003|Medicinal product|:1142139005=#500"},
            {"name": "message", "valueString": "The provided code is not in the value set"},
            {
                "name": "issues",
                "resource": {
                    "resourceType": "OperationOutcome",
                    "issue": [{
                        "severity": "error",
                        "code": "code-invalid",
                        "details": {
                            "coding": [{
                                "system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type",
                                "code": "not-in-vs"
                            }]
                        }
                    }]
                }
            }
        ]
    });

    // Positive: exact UPSTREAM-BUG-067 shape
    let res = compare_responses(
        &vc_case,
        &resp_json(200, &r_ok, FHIR_CT),
        &resp_json(200, &j_false, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res.signature,
        "UPSTREAM_JS_BUG:067_scg_concrete_ecl_dropped"
    );

    let mut mutated = r_ok.clone();
    mutated["parameter"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"result","valueBoolean":false}));
    assert_eq!(
        compare_responses(
            &vc_case,
            &resp_json(200, &mutated, FHIR_CT),
            &resp_json(200, &j_false, FHIR_CT),
            &opts_strict()
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 1: non-concrete SCG -> MUST stay SemanticDiff
    let mut r_nonconcrete = r_ok.clone();
    let mut j_nonconcrete = j_false.clone();
    r_nonconcrete["parameter"][2]["valueCode"] = json!("73211009 : 363698007 = 113331007");
    j_nonconcrete["parameter"][2]["valueCode"] = json!("73211009 : 363698007 = 113331007");
    assert_eq!(
        compare_responses(
            &vc_case,
            &resp_json(200, &r_nonconcrete, FHIR_CT),
            &resp_json(200, &j_nonconcrete, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: reversed (Rust false, JS true) -> MUST stay SemanticDiff
    assert_eq!(
        compare_responses(
            &vc_case,
            &resp_json(200, &j_false, FHIR_CT),
            &resp_json(200, &r_ok, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: JS issue is invalid-code (not not-in-vs) -> MUST stay SemanticDiff
    let mut j_other_issue = j_false.clone();
    j_other_issue["parameter"][6]["resource"]["issue"][0]["details"]["coding"][0]["code"] =
        json!("invalid-code");
    assert_eq!(
        compare_responses(
            &vc_case,
            &resp_json(200, &r_ok, FHIR_CT),
            &resp_json(200, &j_other_issue, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 4: sqlite-v2 JS (fixed in PR #489) -> MUST stay SemanticDiff
    assert_eq!(
        compare_responses(
            &vc_case,
            &resp_json(200, &r_ok, FHIR_CT),
            &resp_json(200, &j_false, FHIR_CT),
            &opts_strict().with_js_sqlite_v2(true),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_upstream_bug_069_expand_ignores_vcl_of_op_extension() {
    let case = FuzzCase::post(
        "advg-r4-00068",
        "adv_grammar",
        "vcl-of",
        "r4",
        "/ValueSet/$expand",
        json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://fhir.org/VCL?v1=%28urn%3Aadvg%3Avcl%3Acs%3Ar4%29%28%7Balpha1%2Calpha1%7D.parent%3B%28concept%3C%3Calpha1%29%29"},
                {"name": "count", "valueInteger": 5}
            ]
        }),
    );
    let r_vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "url": "http://fhir.org/VCL?v1=%28urn%3Aadvg%3Avcl%3Acs%3Ar4%29%28%7Balpha1%2Calpha1%7D.parent%3B%28concept%3C%3Calpha1%29%29",
        "name": "VCL",
        "expansion": {
            "identifier": "urn:uuid:36a97e69-e2dd-4a53-bb6d-7e8657fb3e6d",
            "timestamp": "2026-12-06T13:29:12Z",
            "total": 2,
            "parameter": [
                {"name": "count", "valueInteger": 5},
                {"name": "used-codesystem", "valueUri": "urn:advg:vcl:cs:r4|1.0"}
            ],
            "contains": [{
                "system": "urn:advg:vcl:cs:r4",
                "code": "alpha",
                "display": "Alpha Café",
                "contains": [{
                    "system": "urn:advg:vcl:cs:r4",
                    "code": "alpha1",
                    "display": "Alpha One"
                }]
            }]
        }
    });
    let j_vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "url": "http://fhir.org/VCL?v1=%28urn%3Aadvg%3Avcl%3Acs%3Ar4%29%28%7Balpha1%2Calpha1%7D.parent%3B%28concept%3C%3Calpha1%29%29",
        "name": "VCL",
        "expansion": {
            "identifier": "urn:uuid:359e187c-b6d7-4457-b3db-49927b71d502",
            "timestamp": "2026-12-06T13:29:12Z",
            "total": 1,
            "parameter": [
                {"name": "count", "valueInteger": 5},
                {"name": "used-codesystem", "valueUri": "urn:advg:vcl:cs:r4|1.0"}
            ],
            "contains": [{
                "system": "urn:advg:vcl:cs:r4",
                "code": "alpha1",
                "display": "Alpha One"
            }]
        }
    });

    // Positive: exact UPSTREAM-BUG-069 shape (VCL of `.parent`)
    let res = compare_responses(
        &case,
        &resp_json(200, &r_vs, FHIR_CT),
        &resp_json(200, &j_vs, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res.signature,
        "UPSTREAM_JS_BUG:069_expand_ignores_vcl_of_op_extension"
    );

    let mut mutated = r_vs.clone();
    mutated["expansion"]["contains"][0]["contains"][0]["inactive"] = json!(true);
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &mutated, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_strict()
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 1: VCL without `of` operator (dot only in URI `hl7.org`) -> SemanticDiff
    let non_of_case = FuzzCase::post(
        "neg-069-no-of",
        "adv_grammar",
        "vcl",
        "r4",
        "/ValueSet/$expand",
        json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://fhir.org/VCL?v1=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%3Bfemale%29"}
            ]
        }),
    );
    assert_eq!(
        compare_responses(
            &non_of_case,
            &resp_json(200, &r_vs, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: reversed (JS has more codes than Rust) -> SemanticDiff
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &j_vs, FHIR_CT),
            &resp_json(200, &r_vs, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: JS contains a code NOT in Rust (disjoint) -> SemanticDiff
    let mut j_disjoint = j_vs.clone();
    j_disjoint["expansion"]["contains"][0]["code"] = json!("beta");
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &r_vs, FHIR_CT),
            &resp_json(200, &j_disjoint, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_upstream_bug_073_classic_scg_gb_vs_us_preferred_display() {
    let case = FuzzCase::post(
        "advg-r4-00038",
        "adv_grammar",
        "scg-gb-vs-us",
        "r4",
        "/CodeSystem/$validate-code",
        json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://snomed.info/sct"},
                {"name": "code", "valueCode": "44054006 + 440501006 + 34556004"}
            ]
        }),
    );
    let r_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": true},
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "normalized-code", "valueCode": "44054006+440501006+34556004"},
            {"name": "code", "valueCode": "44054006 + 440501006 + 34556004"},
            {"name": "version", "valueString": "http://snomed.info/sct/900000000000207008/version/20260701"},
            {"name": "display", "valueString": "44054006|Type 2 diabetes mellitus|+440501006|Siewert type II adenocarcinoma of esophagogastric junction|+34556004|Upeneus parvus|"}
        ]
    });
    let j_doc = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": true},
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "normalized-code", "valueCode": "44054006+440501006+34556004"},
            {"name": "code", "valueCode": "44054006 + 440501006 + 34556004"},
            {"name": "version", "valueString": "http://snomed.info/sct/900000000000207008/version/20260701"},
            {"name": "display", "valueString": "44054006|Type 2 diabetes mellitus|+440501006|Siewert type II adenocarcinoma of oesophagogastric junction|+34556004|Upeneus parvus|"}
        ]
    });

    // Positive: exact UPSTREAM-BUG-073 on classic origin/main (`js_sqlite_v2 = false`)
    let res = compare_responses(
        &case,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res.signature,
        "UPSTREAM_JS_BUG:073_classic_scg_gb_vs_us_preferred_display"
    );

    // Negative 1: sqlite-v2 mode (PR #489 already fixed this!) -> MUST stay SemanticDiff
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict().with_js_sqlite_v2(true),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: reversed (Rust outputs GB, JS outputs US) -> MUST stay SemanticDiff
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &j_doc, FHIR_CT),
            &resp_json(200, &r_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: unrelated display diff (not US-vs-GB spelling) -> MUST stay SemanticDiff
    let mut j_unrelated = j_doc.clone();
    j_unrelated["parameter"][5]["valueString"] = json!(
        "44054006|Type 2 diabetes mellitus|+440501006|Completely different concept|+34556004|Upeneus parvus|"
    );
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_unrelated, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_non_semantic_r3_metadata_terminology_parameters() {
    let case = FuzzCase::get(
        "r3-meta-term-1",
        "stu3_r3_deep",
        "stu3/metadata/terminology-parameters",
        "r3",
        "/metadata?mode=terminology",
    );
    let r_doc = json!({
        "resourceType": "Parameters",
        "id": "FhirServer",
        "parameter": [
            {"name": "url", "valueUri": "http://127.0.0.1:45235/r3/TerminologyCapabilities/tx"},
            {"name": "version", "valueCode": "0.1.0"},
            {"name": "date", "valueDateTime": "2026-11-17"},
            {"name": "system", "valueUri": "http://hl7.org/fhir/concept-property-type"},
            {"name": "version", "valueCode": "6.0.1"},
            {"name": "version", "valueCode": "3.0.2"},
            {"name": "expansion.parameter", "valueCode": "url"}
        ]
    });
    let j_doc = json!({
        "resourceType": "Parameters",
        "id": "FhirServer",
        "parameter": [
            {"name": "url", "valueUri": "http://127.0.0.1:38759/r3/TerminologyCapabilities/tx"},
            {"name": "version", "valueCode": "1.1.2-snapshot"},
            {"name": "date", "valueDateTime": "2026-12-06T19:45:32.192Z"},
            {"name": "system", "valueUri": "http://hl7.org/fhir/concept-property-type"},
            {"name": "version", "valueCode": "3.0.2"},
            {"name": "version", "valueCode": "6.0.1"},
            {"name": "expansion.parameter", "valueCode": "url"}
        ]
    });

    // Positive: differs only in server version/date and per-system version order
    let res = compare_responses(
        &case,
        &resp_json(200, &r_doc, FHIR_CT),
        &resp_json(200, &j_doc, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res.signature, "NON_SEMANTIC:metadata_server_identity");

    // Negative 1: missing a version for a system -> MUST stay SemanticDiff
    let mut r_missing_ver = r_doc.clone();
    r_missing_ver["parameter"].as_array_mut().unwrap().remove(4);
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &r_missing_ver, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: missing expansion.parameter -> MUST stay SemanticDiff
    let mut r_missing_ep = r_doc.clone();
    r_missing_ep["parameter"].as_array_mut().unwrap().pop();
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(200, &r_missing_ep, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: non-terminology /metadata returning Parameters -> MUST stay SemanticDiff
    let non_term = FuzzCase::get("r3-meta-nonterm", "stu3_r3_deep", "x", "r3", "/metadata");
    assert_eq!(
        compare_responses(
            &non_term,
            &resp_json(200, &r_doc, FHIR_CT),
            &resp_json(200, &j_doc, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_non_semantic_xml_parser_error_wording_positive_and_negative() {
    let mut case = FuzzCase::get(
        "xml-err-1",
        "xml_wire_deep",
        "adv-xml-broken-syntax",
        "r3",
        "/ValueSet/$expand",
    )
    .with_header("Content-Type", "application/fhir+xml")
    .with_header("Accept", "application/fhir+json");
    case.method = "POST".into();
    case.raw_body =
        Some("<Parameters xmlns=\"http://hl7.org/fhir\"><parameter name=\"x></Parameters>".into());

    let r_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "details": {
                "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}],
                "text": "Invalid XML: Malformed XML: expected '\"' not '<' at 1:72"
            },
            "diagnostics": "Invalid XML: Malformed XML: expected '\"' not '<' at 1:72"
        }]
    });
    let j_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "details": {
                "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}],
                "text": "Invalid XML: The XML isn't well-formed: Attributes for 'parameter' have open quote. (line 1)"
            },
            "diagnostics": "Invalid XML: The XML isn't well-formed: Attributes for 'parameter' have open quote. (line 1)"
        }]
    });

    // Positive A: both 400 Invalid XML wording diff
    let res_a = compare_responses(
        &case,
        &resp_json(400, &r_oo, FHIR_CT),
        &resp_json(400, &j_oo, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_a.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res_a.signature, "NON_SEMANTIC:xml_parser_error_wording");

    // Positive B: xmlw-r3-00129 (<valueInteger value="12.5"/>)
    let mut case_b = case.clone();
    case_b.raw_body = Some(
        "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"count\"/><valueInteger value=\"12.5\"/></parameter></Parameters>".into(),
    );
    let r_oo_b = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "details": {
                "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}],
                "text": "Invalid XML: Invalid integer '12.5' for <valueInteger value=\"...\">"
            },
            "diagnostics": "Invalid XML: Invalid integer '12.5' for <valueInteger value=\"...\">"
        }]
    });
    let j_oo_b = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id", "valueString": "TX_PARAM_INVALID_VALUE"}],
            "severity": "error",
            "code": "invalid",
            "details": {
                "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}],
                "text": "The parameter 'count' has the value 12.5 as a valueInteger, which isn't valid: a valueInteger is a JSON whole number"
            },
            "expression": ["Parameters.parameter[1]"]
        }]
    });
    let res_b = compare_responses(
        &case_b,
        &resp_json(400, &r_oo_b, FHIR_CT),
        &resp_json(400, &j_oo_b, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_b.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res_b.signature, "NON_SEMANTIC:xml_parser_error_wording");

    // Negative 1: non-XML Content-Type -> MUST stay SemanticDiff
    let case_json_ct = case
        .clone()
        .with_header("Content-Type", "application/fhir+json");
    assert_eq!(
        compare_responses(
            &case_json_ct,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(400, &j_oo, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: Rust did NOT reject in XML parser (e.g. Wrong_type_for_resource_expected) -> MUST stay SemanticDiff
    let r_wrong_rt = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id", "valueString": "Wrong_type_for_resource_expected"}],
            "severity": "error",
            "code": "invalid",
            "details": {
                "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}],
                "text": "Wrong type for resource. Expected Parameters but found NotAFhirResource"
            }
        }]
    });
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(400, &r_wrong_rt, FHIR_CT),
            &resp_json(400, &j_oo, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: different issue.code (`required` vs `invalid`) -> MUST stay SemanticDiff
    let mut r_req = r_oo.clone();
    r_req["issue"][0]["code"] = json!("required");
    assert_eq!(
        compare_responses(
            &case,
            &resp_json(400, &r_req, FHIR_CT),
            &resp_json(400, &j_oo, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );
}

#[test]
fn test_js_json_lone_surrogate_accepted() {
    let make_case = |raw: &str| FuzzCase {
        case_id: "jtp-surr".into(),
        family: "json_types_and_postcoord".into(),
        subkind: "json-unicode-lone-high-surrogate".into(),
        release: "r4".into(),
        method: "POST".into(),
        path: "/CodeSystem/$validate-code".into(),
        body: None,
        raw_body: Some(raw.into()),
        headers: BTreeMap::from([("Content-Type".into(), FHIR_CT.into())]),
        root_relative: false,
    };
    let r_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "diagnostics": "Invalid JSON: unexpected end of hex escape at line 1 column 191",
            "details": {
                "text": "Invalid JSON: unexpected end of hex escape at line 1 column 191",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "invalid-data"}]
            }
        }]
    });
    let j_raw_200 = HttpResponse {
        status: 200,
        headers: BTreeMap::from([("content-type".to_string(), FHIR_CT.to_string())]),
        raw_body: r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":false},{"name":"message","valueString":"Bad \ud800 surrogate"}]}"#.to_string(),
        elapsed_ms: 1.0,
        non_utf8: None, transport_error: None,
    };

    // Positive 1: lone high surrogate
    let c_hi = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"display","valueString":"Bad \uD800 surrogate"}]}"#,
    );
    let res_hi = compare_responses(
        &c_hi,
        &resp_json(400, &r_oo, FHIR_CT),
        &j_raw_200,
        &opts_strict(),
    );
    assert_eq!(res_hi.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res_hi.signature,
        "UPSTREAM_JS_BUG:js_json_lone_surrogate_accepted"
    );

    // Positive 2: lone low surrogate
    let c_lo = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"filter","valueString":"m\uDC00"}]}"#,
    );
    let res_lo = compare_responses(
        &c_lo,
        &resp_json(400, &r_oo, FHIR_CT),
        &j_raw_200,
        &opts_strict(),
    );
    assert_eq!(res_lo.tier, Tier::UpstreamJsBug);
    assert_eq!(
        res_lo.signature,
        "UPSTREAM_JS_BUG:js_json_lone_surrogate_accepted"
    );

    // Negative 1: valid surrogate pair (emoji) -> MUST stay StatusDiff
    let c_pair = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"display","valueString":"Ok \uD83D\uDE00"}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_pair,
            &resp_json(400, &r_oo, FHIR_CT),
            &j_raw_200,
            &opts_strict()
        )
        .tier,
        Tier::StatusDiff
    );

    // Negative 2: escaped backslash before uD800 (`\\uD800` is literal text) -> MUST stay StatusDiff
    let c_esc = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"display","valueString":"Literal \\uD800"}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_esc,
            &resp_json(400, &r_oo, FHIR_CT),
            &j_raw_200,
            &opts_strict()
        )
        .tier,
        Tier::StatusDiff
    );

    // Negative 3: Rust returned non-Invalid-JSON error -> MUST stay StatusDiff
    let r_other = json!({
        "resourceType": "OperationOutcome",
        "issue": [{"severity": "error", "code": "invalid", "details": {"text": "Missing parameter"}}]
    });
    assert_eq!(
        compare_responses(
            &c_hi,
            &resp_json(400, &r_other, FHIR_CT),
            &j_raw_200,
            &opts_strict()
        )
        .tier,
        Tier::StatusDiff
    );
}

#[test]
fn test_non_semantic_js_json_float_integer_syntax() {
    let make_case = |raw: &str| FuzzCase {
        case_id: "jtp-float-int".into(),
        family: "json_types_and_postcoord".into(),
        subkind: "json-num-count-one-dot-zero-zero".into(),
        release: "r5".into(),
        method: "POST".into(),
        path: "/ValueSet/$expand".into(),
        body: None,
        raw_body: Some(raw.into()),
        headers: BTreeMap::from([("Content-Type".into(), FHIR_CT.into())]),
        root_relative: false,
    };
    let r_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "details": {
                "text": "Invalid FHIR type for parameter 'count'",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "invalid-data"}]
            },
            "diagnostics": "Invalid FHIR type for parameter 'count'"
        }]
    });
    let j_vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "expansion": {"total": 4}
    });

    for raw in [
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1.00}]}"#,
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1.5e1}]}"#,
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1e0}]}"#,
    ] {
        let res = compare_responses(
            &make_case(raw),
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_strict(),
        );
        assert_eq!(res.tier, Tier::KnownNonSemanticVariation, "raw={raw}");
        assert_eq!(res.signature, "NON_SEMANTIC:js_json_float_integer_syntax");
    }

    // Negative 1: non-integer float `1.5` -> MUST stay StatusDiff
    let c_frac = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1.5}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_frac,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Negative 2: plain integer `1` -> MUST stay StatusDiff
    let c_plain = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_plain,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );

    // Negative 3: float syntax on `valueDecimal` (not integer) -> MUST stay StatusDiff
    let c_dec = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"score","valueDecimal":1.00}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_dec,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(200, &j_vs, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );
}

#[test]
fn test_non_semantic_json_huge_number_400_wording() {
    let make_case = |raw: &str| FuzzCase {
        case_id: "jtp-huge".into(),
        family: "json_types_and_postcoord".into(),
        subkind: "json-num-count-huge-overflow".into(),
        release: "r5".into(),
        method: "POST".into(),
        path: "/ValueSet/$expand".into(),
        body: None,
        raw_body: Some(raw.into()),
        headers: BTreeMap::from([("Content-Type".into(), FHIR_CT.into())]),
        root_relative: false,
    };
    let r_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "diagnostics": "Invalid JSON: number out of range at line 1 column 157",
            "details": {
                "text": "Invalid JSON: number out of range at line 1 column 157",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "invalid-data"}]
            }
        }]
    });
    let j_oo_param = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "details": {
                "text": "The parameter 'count' has the value null as a valueInteger, which isn't valid: a valueInteger is a JSON number",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "invalid-data"}]
            },
            "expression": ["Parameters.parameter[1]"]
        }]
    });
    let j_oo_lookup = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "details": {
                "text": "Must provide either coding parameter, or system and code parameters",
                "coding": [{"system": TX_ISSUE_TYPE_SYSTEM, "code": "invalid-data"}]
            },
            "diagnostics": "Must provide either coding parameter, or system and code parameters"
        }]
    });

    // Positive 1: valueInteger 1e309
    let c1 = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1e309}]}"#,
    );
    let res1 = compare_responses(
        &c1,
        &resp_json(400, &r_oo, FHIR_CT),
        &resp_json(400, &j_oo_param, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res1.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res1.signature, "NON_SEMANTIC:json_huge_number_400_wording");

    // Positive 2: tx-resource decimal 1e309 on $lookup
    let mut c2 = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"tx-resource","resource":{"resourceType":"CodeSystem","property":[{"valueDecimal":1e309}]}}]}"#,
    );
    c2.path = "/CodeSystem/$lookup".into();
    let res2 = compare_responses(
        &c2,
        &resp_json(400, &r_oo, FHIR_CT),
        &resp_json(400, &j_oo_lookup, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res2.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res2.signature, "NON_SEMANTIC:json_huge_number_400_wording");

    let mut mutated = r_oo.clone();
    mutated["issue"]
        .as_array_mut()
        .unwrap()
        .push(json!({"severity":"fatal","code":"exception"}));
    assert_eq!(
        compare_responses(
            &c1,
            &resp_json(400, &mutated, FHIR_CT),
            &resp_json(400, &j_oo_param, FHIR_CT),
            &opts_strict()
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 1: finite number `1e308` -> MUST stay SemanticDiff
    let c_finite = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"count","valueInteger":1e308}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_finite,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(400, &j_oo_param, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 2: `"1e309"` inside a JSON string literal -> MUST stay SemanticDiff
    let c_str = make_case(
        r#"{"resourceType":"Parameters","parameter":[{"name":"filter","valueString":"1e309"}]}"#,
    );
    assert_eq!(
        compare_responses(
            &c_str,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(400, &j_oo_param, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::SemanticDiff
    );

    // Negative 3: status != 400 -> MUST stay StatusDiff
    assert_eq!(
        compare_responses(
            &c1,
            &resp_json(400, &r_oo, FHIR_CT),
            &resp_json(422, &j_oo_param, FHIR_CT),
            &opts_strict(),
        )
        .tier,
        Tier::StatusDiff
    );
}

#[test]
fn test_non_semantic_validate_issues_order_positive_and_negative() {
    let mut c = default_case();
    c.path = "/ValueSet/$validate-code".into();
    let r = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "issues", "resource": {
                "resourceType": "OperationOutcome",
                "issue": [
                    {"severity": "information", "code": "business-rule", "details": {"text": "draft"}},
                    {"severity": "information", "code": "code-invalid", "details": {"text": "not in vs"}}
                ]
            }}
        ]
    });
    let j_reordered = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "issues", "resource": {
                "resourceType": "OperationOutcome",
                "issue": [
                    {"severity": "information", "code": "code-invalid", "details": {"text": "not in vs"}},
                    {"severity": "information", "code": "business-rule", "details": {"text": "draft"}}
                ]
            }}
        ]
    });
    let j_changed = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "result", "valueBoolean": false},
            {"name": "issues", "resource": {
                "resourceType": "OperationOutcome",
                "issue": [
                    {"severity": "information", "code": "code-invalid", "details": {"text": "DIFFERENT"}},
                    {"severity": "information", "code": "business-rule", "details": {"text": "draft"}}
                ]
            }}
        ]
    });
    let res_ok = compare_responses(
        &c,
        &resp_json(200, &r, FHIR_CT),
        &resp_json(200, &j_reordered, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_ok.tier, Tier::KnownNonSemanticVariation);
    assert_eq!(res_ok.signature, "NON_SEMANTIC:validate_issues_order");

    let res_diff = compare_responses(
        &c,
        &resp_json(200, &r, FHIR_CT),
        &resp_json(200, &j_changed, FHIR_CT),
        &opts_strict(),
    );
    assert_eq!(res_diff.tier, Tier::SemanticDiff);
}

#[test]
fn distinct_invalid_utf8_is_never_exact() {
    let mut a = resp(200, "�", FHIR_CT);
    a.non_utf8 = Some(vec![0xfe]);
    let mut b = a.clone();
    b.non_utf8 = Some(vec![0xff]);
    assert_eq!(
        compare_responses(&default_case(), &a, &b, &opts_strict()).tier,
        Tier::SemanticDiff
    );
}
