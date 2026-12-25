//! `$expand` with a text `filter`: whether `expansion.total` is reported. In FHIRsmith
//! `66b25c2e`+ (`tx/workers/expand.js:1538`, A9), a whole-system text filter reports `total`
//! when unpaged or when `count = 0`, and omits `total` only when paged (`count > 0`). Listed
//! and filtered includes keep `total`.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn total(include: Value, extra: Vec<Value>) -> (Option<u64>, usize) {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut parameter = vec![
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:total",
            "version":"1","status":"active","content":"complete",
            "property":[{"code":"kind","type":"code"}],
            "concept":[
                {"code":"male","display":"Male","property":[{"code":"kind","valueCode":"x"}]},
                {"code":"female","display":"Female","property":[{"code":"kind","valueCode":"x"}]},
                {"code":"other","display":"Other"}]}}),
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[include]}}}),
    ];
    parameter.extend(extra);
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    (
        out["expansion"]["total"].as_u64(),
        out["expansion"]["contains"].as_array().map_or(0, Vec::len),
    )
}

fn s(name: &str, value: &str) -> Value {
    json!({"name":name,"valueString":value})
}

fn n(name: &str, value: i64) -> Value {
    json!({"name":name,"valueInteger":value})
}

#[test]
fn a_text_filter_over_a_whole_code_system_reports_no_total() {
    let whole = || json!({"system":"urn:test:total"});
    assert_eq!(total(whole(), vec![]), (Some(3), 3));
    // Unpaged whole-system text filter: all matches are counted (expand.js:1538, A9).
    assert_eq!(total(whole(), vec![s("filter", "male")]), (Some(1), 1));
    assert_eq!(total(whole(), vec![s("filter", "zzz")]), (Some(0), 0));
    // Paged whole-system text filter (`count > 0`): rest aren't read, so no total.
    assert_eq!(
        total(
            whole(),
            vec![s("filter", "male"), n("count", 1), n("offset", 1)]
        ),
        (None, 0)
    );
    // only the count is asked for: it is the answer
    assert_eq!(
        total(whole(), vec![s("filter", "male"), n("count", 0)]),
        (Some(1), 0)
    );
    // Whole-system text filter on a hierarchical CS stays flat (expand.js:1572 parent=null)
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:hier",
            "version":"1","status":"active","content":"complete","hierarchyMeaning":"is-a",
            "concept":[{"code":"p","display":"Test Parent","concept":[
                {"code":"c1","display":"Test Child 1"},
                {"code":"c2","display":"Test Child 2"}]}]}},
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:test:hier"}]}}},
        {"name":"filter","valueString":"test"},
    ]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    assert_eq!(out["expansion"]["total"], 3);
    assert_eq!(out["expansion"]["contains"].as_array().unwrap().len(), 3);
}

#[test]
fn a_text_filter_over_listed_or_filtered_codes_keeps_the_total() {
    let listed = json!({"system":"urn:test:total","concept":[{"code":"male"},{"code":"other"}]});
    assert_eq!(total(listed, vec![s("filter", "male")]), (Some(1), 1));
    let filtered = json!({"system":"urn:test:total",
        "filter":[{"property":"kind","op":"=","value":"x"}]});
    assert_eq!(total(filtered, vec![s("filter", "female")]), (Some(1), 1));
}

/// FHIRsmith (c44c6593) names the plain url and gives no size when a text filter leaves more
/// codes than the limit: `tooCostlyMessage(url, '>' + limit)` from `#checkLimit`.
#[test]
fn a_text_filter_over_the_limit_is_refused_without_a_size() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:costly",
            "version":"1","status":"active","content":"complete",
            "concept":[
                {"code":"a","display":"Blood one"},
                {"code":"b","display":"Blood two"},
                {"code":"c","display":"Other"}]}},
        {"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:costly-vs",
            "version":"2","status":"active","compose":{"include":[{"system":"urn:test:costly",
                "concept":[{"code":"a"},{"code":"b"},{"code":"c"}]}]}}},
        {"name":"filter","valueString":"blood"},
        {"name":"__Too-Costly-Threshold","valueInteger":1},
    ]});
    let error = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
    assert_eq!(
        error.to_string(),
        "The value set 'urn:test:costly-vs' expansion has too many codes to produce (>1)"
    );
}
