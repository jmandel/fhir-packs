//! `$expand` with `sort`, as FHIRsmith applies it (tx/workers/expand.js, end of the
//! expansion): the returned page is reordered after paging, flat pages only.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn expand(extra: Vec<Value>) -> Result<Vec<String>, fhirsmith_next::TxError> {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut parameter = vec![
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:sort",
            "version":"1","status":"active","content":"complete",
            "property":[{"code":"rank","type":"integer"}],
            "concept":[
                {"code":"b","display":"Zulu","property":[{"code":"rank","valueInteger":10}]},
                {"code":"_x","display":"alpha","property":[{"code":"rank","valueInteger":9}]},
                {"code":"A","display":"Mike"},
                {"code":"a","display":"echo","property":[{"code":"rank","valueInteger":1}]}]}}),
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:test:sort"}]}}}),
    ];
    parameter.extend(extra);
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)?;
    Ok(out["expansion"]["contains"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| r["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default())
}

fn s(name: &str, value: &str) -> Value {
    json!({"name":name,"valueString":value})
}

fn n(name: &str, value: i64) -> Value {
    json!({"name":name,"valueInteger":value})
}

#[test]
fn sort_reorders_the_returned_page() {
    let design = ["b", "_x", "A", "a"];
    assert_eq!(expand(vec![]).unwrap(), design);
    // collation order, not code point order: punctuation, then letters with lower case first
    assert_eq!(
        expand(vec![s("sort", "code")]).unwrap(),
        ["_x", "a", "A", "b"]
    );
    assert_eq!(
        expand(vec![s("sort", "-code")]).unwrap(),
        ["b", "A", "a", "_x"]
    );
    assert_eq!(
        expand(vec![s("sort", "display")]).unwrap(),
        ["_x", "a", "A", "b"]
    );
    assert_eq!(
        expand(vec![s("sort", "-display")]).unwrap(),
        ["b", "A", "a", "_x"]
    );
    for unordered in ["design", "codesystem", "Code", "bogus", ""] {
        assert_eq!(expand(vec![s("sort", unordered)]).unwrap(), design);
    }
    // the page is cut first, then ordered
    assert_eq!(
        expand(vec![s("sort", "code"), n("count", 2), n("offset", 1)]).unwrap(),
        ["_x", "A"]
    );
}

#[test]
fn sort_by_property_orders_numbers_and_puts_missing_values_last() {
    let rank = json!({"name":"property","valueCode":"rank"});
    // a row that returned no property orders with the rows lacking this one: last, or first
    // when reversed. (FHIRsmith fails on such a row with a 500; that is not copied.)
    assert_eq!(
        expand(vec![rank.clone(), s("sort", "prop:rank")]).unwrap(),
        ["a", "_x", "b", "A"]
    );
    assert_eq!(
        expand(vec![rank.clone(), s("sort", "-prop:rank")]).unwrap(),
        ["A", "b", "_x", "a"]
    );
    // no row returns a property when none is asked for: the order is left alone
    assert_eq!(
        expand(vec![s("sort", "prop:rank")]).unwrap(),
        ["b", "_x", "A", "a"]
    );
    // a single returned row is never compared
    assert_eq!(
        expand(vec![
            rank.clone(),
            s("sort", "prop:rank"),
            n("count", 1),
            n("offset", 2)
        ])
        .unwrap(),
        ["A"]
    );
    assert_eq!(
        expand(vec![rank.clone(), s("sort", "prop:rank"), n("count", 2)]).unwrap(),
        ["_x", "b"]
    );
    assert_eq!(
        expand(vec![rank, s("sort", "-prop:rank"), n("count", 2)]).unwrap(),
        ["b", "_x"]
    );
}
