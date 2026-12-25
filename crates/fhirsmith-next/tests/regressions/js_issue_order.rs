//! The order FHIRsmith (sqlite-v2 build, PR #405 `8357c618`) gives issues and extensions,
//! where this server's order differed (task 117: Publisher replay calls and probes on an
//! in-memory code system, each expectation FHIRsmith's answer to the same request).
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CS: &str = "urn:test:cs";

fn code_system() -> Value {
    json!({"resourceType":"CodeSystem","url":CS,"version":"1","status":"active","content":"complete",
        "property":[{"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"}],
        "concept":[{"code":"a","display":"Alpha"},{"code":"b","display":"Beta"},
            {"code":"old","display":"Old","property":[{"code":"inactive","valueBoolean":true}]}]})
}

fn value_set(codes: &[&str]) -> Value {
    json!({"resourceType":"ValueSet","url":"urn:test:vs","version":"1","status":"active",
        "compose":{"include":[{"system":CS,"concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()}]}})
}

fn run(operation: &str, mut params: Vec<Value>, codes: &[&str]) -> Value {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    params.push(json!({"name":"tx-resource","resource":code_system()}));
    params.push(json!({"name":"tx-resource","resource":value_set(codes)}));
    params.insert(0, json!({"name":"url","valueUri":"urn:test:vs"}));
    let p = json!({"resourceType":"Parameters","parameter":params});
    execute(&catalog.view(vec![], &p), "ValueSet", operation, &p).unwrap()
}

/// (severity initial, tx-issue-type) of each issue, in order
fn issues(out: &Value) -> Vec<(char, String)> {
    let issues = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "issues")
        .map(|p| p["resource"]["issue"].as_array().unwrap().clone())
        .unwrap_or_default();
    issues
        .iter()
        .map(|i| {
            (
                i["severity"].as_str().unwrap().chars().next().unwrap(),
                i["details"]["coding"][0]["code"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect()
}

fn coding(code: &str, display: Option<&str>) -> Value {
    let mut c = json!({"system":CS,"code":code});
    if let Some(d) = display {
        c["display"] = d.into();
    }
    json!({"name":"coding","valueCoding":c})
}

fn order(list: &[(char, &str)]) -> Vec<(char, String)> {
    list.iter().map(|(s, c)| (*s, (*c).to_owned())).collect()
}

#[test]
fn validation_issues_in_fhirsmith_order() {
    // an unknown code of a Coding (or a code): the unknown code, then the membership; a
    // value set that lists it is reported as invalid last
    let out = run("validate-code", vec![coding("zz", None)], &["a", "zz"]);
    assert_eq!(
        issues(&out),
        order(&[
            ('e', "invalid-code"),
            ('e', "not-in-vs"),
            ('e', "vs-invalid")
        ])
    );
    let out = run(
        "validate-code",
        vec![
            json!({"name":"code","valueCode":"zz"}),
            json!({"name":"system","valueUri":CS}),
        ],
        &["a"],
    );
    assert_eq!(
        issues(&out),
        order(&[('e', "invalid-code"), ('e', "not-in-vs")])
    );
    // a member with a wrong display: the value set's own problems are not reported
    let out = run(
        "validate-code",
        vec![coding("a", Some("Wrong"))],
        &["a", "zz"],
    );
    assert_eq!(issues(&out), order(&[('e', "invalid-display")]));
    // an inactive code is reported last, after the value set's problems...
    let out = run("validate-code", vec![coding("old", None)], &["a", "zz"]);
    assert_eq!(
        issues(&out),
        order(&[
            ('e', "not-in-vs"),
            ('e', "vs-invalid"),
            ('w', "code-comment")
        ])
    );
    // ...and after a later coding of a CodeableConcept
    let cc = json!({"name":"codeableConcept","valueCodeableConcept":{"coding":[
        {"system":CS,"code":"old"},{"system":CS,"code":"b"}]}});
    let out = run("validate-code", vec![cc], &["a", "old"]);
    assert_eq!(
        issues(&out),
        order(&[('i', "this-code-not-in-vs"), ('w', "code-comment")])
    );
}

/// In R4 the declarations of `expansion.property` follow every other expansion extension
/// (FHIRsmith writes them when it converts the R5 expansion, tx/xversion/xv-valueset.js
/// expansionFromR5).
#[test]
fn r4_property_declarations_follow_the_expansion_issue() {
    let out = run("expand", vec![], &["old", "zz"]);
    let urls: Vec<&str> = out["expansion"]["extension"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["url"].as_str().unwrap())
        .collect();
    assert_eq!(
        urls,
        [
            "http://hl7.org/fhir/StructureDefinition/expansion-issue",
            "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property"
        ]
    );
}

/// An R4 expansion with its definition writes an R5-only filter operator (child-of) into the
/// filter.op extension (tx/xversion/xv-valueset.js filterFromR5).
#[test]
fn r4_definition_carries_an_r5_filter_operator_as_its_extension() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({"resourceType":"CodeSystem","url":"urn:test:tree","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "concept":[{"code":"root","concept":[{"code":"leaf"}]}]});
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":"urn:test:tree",
        "filter":[{"property":"concept","op":"child-of","value":"root"}]}]}});
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":vs},{"name":"includeDefinition","valueBoolean":true},
        {"name":"tx-resource","resource":cs}]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    let filter = &out["compose"]["include"][0]["filter"][0];
    assert!(filter.get("op").is_none(), "{out}");
    assert_eq!(filter["_op"]["extension"][0]["valueCode"], "child-of");
    assert!(out.get("compose").is_some());
    // a value set listed without its definition gets no compose
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":"urn:test:tree"}]}}},
        {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:tree","version":"1","status":"active","content":"complete","concept":[{"code":"root"}]}}]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    assert!(out.get("compose").is_none(), "{out}");
}
