//! A `count` the limit does not allow is not a page. FHIRsmith (2cafcf07,
//! `tx/workers/expand.js` `#pageFits`, `#checkLimit`) then answers as it does with no count:
//! a value set within the limit comes back whole from the offset, and one over the limit is
//! refused as too costly, whatever the offset. A count up to the limit is a page of any value
//! set. With a text filter the page must also end within the limit.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const BIG: &str = "urn:test:big";
const SMALL: &str = "urn:test:small";

fn system(url: &str, n: usize) -> Value {
    let concepts: Vec<Value> = (0..n)
        .map(|i| json!({"code":format!("c{i}"),"display":format!("Concept {i}")}))
        .collect();
    json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":url,
        "version":"1","status":"active","content":"complete","concept":concepts}})
}

fn expand(systems: Vec<Value>, of: &str, extra: Value) -> Result<Value, String> {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut parameter = systems;
    parameter.push(
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
        "url":"urn:test:vs","version":"2","status":"active",
        "compose":{"include":[{"system":of}]}}}),
    );
    for (name, value) in extra.as_object().unwrap() {
        let carrier = if value.is_string() {
            "valueString"
        } else {
            "valueInteger"
        };
        parameter.push(json!({"name":name,carrier:value}));
    }
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).map_err(|e| e.to_string())
}

// limit 3 over a system of 5 codes and one of 2
fn at_three(of: &str, mut extra: Value) -> Result<Value, String> {
    extra["__Too-Costly-Threshold"] = 3.into();
    expand(vec![system(BIG, 5), system(SMALL, 2)], of, extra)
}

use crate::common::fhir::code_strs as codes;

fn echoed(expansion: &Value, name: &str) -> Option<i64> {
    expansion["expansion"]["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)?["valueInteger"]
        .as_i64()
}

const DISPLAY: &str =
    "The value set 'urn:test:vs|2' expansion has 5 codes, which is too many to display (3)";
const PRODUCE: &str = "The value set 'urn:test:vs' expansion has too many codes to produce (>3)";

#[test]
fn a_count_above_the_limit_returns_a_value_set_within_the_limit_whole() {
    let whole = at_three(SMALL, json!({"count":4})).unwrap();
    assert_eq!(codes(&whole), ["c0", "c1"]);
    assert_eq!(whole["expansion"]["total"], 2);
    assert_eq!(echoed(&whole, "count"), Some(4));

    let from_one = at_three(SMALL, json!({"count":20000,"offset":1})).unwrap();
    assert_eq!(codes(&from_one), ["c1"]);
    assert_eq!(from_one["expansion"]["total"], 2);
    assert_eq!(from_one["expansion"]["offset"], 1);

    let past_the_end = at_three(SMALL, json!({"count":20000,"offset":7})).unwrap();
    assert!(codes(&past_the_end).is_empty());
    assert_eq!(past_the_end["expansion"]["total"], 2);

    let text = at_three(SMALL, json!({"count":20000,"filter":"Concept"})).unwrap();
    assert_eq!(codes(&text), ["c0", "c1"]);
}

#[test]
fn a_count_above_the_limit_is_refused_like_no_count_when_the_value_set_is_over_the_limit() {
    let no_count = at_three(BIG, json!({})).unwrap_err();
    assert_eq!(no_count, DISPLAY);
    for extra in [
        json!({"count":4}),
        json!({"count":20000}),
        json!({"count":4,"offset":0}),
        // the offset does not bring the rest within the limit
        json!({"count":4,"offset":4}),
        json!({"offset":4}),
        json!({"offset":9}),
    ] {
        assert_eq!(
            at_three(BIG, extra.clone()).unwrap_err(),
            DISPLAY,
            "{extra}"
        );
    }
    assert_eq!(
        at_three(BIG, json!({"count":4,"filter":"Concept"})).unwrap_err(),
        PRODUCE
    );
}

#[test]
fn a_count_up_to_the_limit_is_a_page() {
    let page = at_three(BIG, json!({"count":3})).unwrap();
    assert_eq!(codes(&page), ["c0", "c1", "c2"]);
    let later = at_three(BIG, json!({"count":3,"offset":3})).unwrap();
    assert_eq!(codes(&later), ["c3", "c4"]);
    assert_eq!(later["expansion"]["total"], 5);
}

#[test]
fn with_a_text_filter_the_page_must_end_within_the_limit() {
    let page = at_three(BIG, json!({"count":3,"filter":"Concept"})).unwrap();
    assert_eq!(codes(&page), ["c0", "c1", "c2"]);
    let page = at_three(BIG, json!({"count":2,"offset":1,"filter":"Concept"})).unwrap();
    assert_eq!(codes(&page), ["c1", "c2"]);
    for extra in [
        json!({"count":3,"offset":1,"filter":"Concept"}),
        json!({"count":1,"offset":3,"filter":"Concept"}),
    ] {
        assert_eq!(
            at_three(BIG, extra.clone()).unwrap_err(),
            PRODUCE,
            "{extra}"
        );
    }
    // a value set within the limit: whole from the offset
    let small = at_three(SMALL, json!({"count":3,"offset":1,"filter":"Concept"})).unwrap();
    assert_eq!(codes(&small), ["c1"]);
}

#[test]
fn the_server_limit_of_10000_is_the_same_rule() {
    let systems = || vec![system(BIG, 10_001), system(SMALL, 2)];
    let whole = expand(systems(), SMALL, json!({"count":20000})).unwrap();
    assert_eq!(codes(&whole), ["c0", "c1"]);
    let refused = "The value set 'urn:test:vs|2' expansion has 10001 codes, which is too many to display (10000)";
    assert_eq!(expand(systems(), BIG, json!({})).unwrap_err(), refused);
    for count in [10_001, 20_000, 1_000_000] {
        assert_eq!(
            expand(systems(), BIG, json!({"count":count})).unwrap_err(),
            refused
        );
    }
    let page = expand(systems(), BIG, json!({"count":10_000})).unwrap();
    assert_eq!(codes(&page).len(), 10_000);
}

// `__Too-Costly-Threshold` carries the X-Too-Costly-Threshold header (FHIRsmith tx/tx.js
// externalLimit): it sets the limit, above 10,000 too, up to 100,000.
#[test]
fn the_header_sets_the_limit_up_to_100000_and_limit_can_only_lower_it() {
    let systems = || vec![system(BIG, 10_001)];
    let with = |extra: Value| expand(systems(), BIG, extra);
    for header in [10_001, 50_000, 200_000] {
        let whole = with(json!({"count":20000,"__Too-Costly-Threshold":header})).unwrap();
        assert_eq!(codes(&whole).len(), 10_001, "{header}");
        assert_eq!(whole["expansion"]["total"], 10_001);
        let unpaged = with(json!({"__Too-Costly-Threshold":header})).unwrap();
        assert_eq!(codes(&unpaged).len(), 10_001);
    }
    // limit=20000 does not raise the 10,000; with the header it is the smaller of the two
    let refused = |n: usize| {
        format!(
            "The value set 'urn:test:vs|2' expansion has 10001 codes, which is too many to display ({n})"
        )
    };
    assert_eq!(with(json!({"limit":20000})).unwrap_err(), refused(10_000));
    assert_eq!(
        with(json!({"limit":3,"__Too-Costly-Threshold":50_000})).unwrap_err(),
        refused(3)
    );
    assert_eq!(
        with(json!({"limit":50_000,"__Too-Costly-Threshold":5000})).unwrap_err(),
        refused(5000)
    );
    let raised = with(json!({"limit":20_000,"__Too-Costly-Threshold":50_000})).unwrap();
    assert_eq!(codes(&raised).len(), 10_001);
    // FHIRsmith does not read `_limit`
    let ignored = with(json!({"_limit":3,"__Too-Costly-Threshold":50_000})).unwrap();
    assert_eq!(codes(&ignored).len(), 10_001);
}
