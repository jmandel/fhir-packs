//! Local checks for FHIRsmith #502 and #503. All resources live in the request.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CS: &str = "http://example.org/cs/base";
const SUPP: &str = "http://example.org/cs/nl";
const CHILD: &str = "http://example.org/vs/child";

fn system() -> Value {
    json!({"resourceType":"CodeSystem","url":CS,"status":"active","content":"complete",
        "concept":[{"code":"A","display":"Alpha"},{"code":"B","display":"Beta"}]})
}

fn supplement() -> Value {
    json!({"resourceType":"CodeSystem","url":SUPP,"status":"active","content":"supplement","supplements":CS,
        "concept":[{"code":"A","designation":[{"language":"nl","value":"Alfa"}]}]})
}

fn validate(include: Value, child: Value, display: &str, global: bool) -> Value {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":include}}},
        {"name":"coding","valueCoding":{"system":CS,"code":"A","display":display}},
        {"name":"tx-resource","resource":system()},
        {"name":"tx-resource","resource":supplement()},
        {"name":"tx-resource","resource":{"resourceType":"ValueSet","url":CHILD,"status":"active","compose":child}}]});
    if global {
        p["parameter"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"useSupplement","valueCanonical":SUPP}));
    }
    let answer = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
    let mut result = json!({});
    for p in answer["parameter"].as_array().unwrap() {
        result[p["name"].as_str().unwrap()] = p.clone();
    }
    result
}

#[test]
fn imported_compose_supplement_is_local_unless_requested() {
    let child = json!({"include":[{"system":CS}],"extension":[{
        "url":"http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter",
        "extension":[{"url":"name","valueCode":"useSupplement"},{"url":"value","valueCanonical":SUPP}]}]});
    let direct = json!([{"system":CS},{"valueSet":[CHILD]}]);
    for (include, global, expected) in [
        (json!([{"valueSet":[CHILD]}]), false, true),
        (direct.clone(), false, false),
        (direct, true, true),
    ] {
        let r = validate(include, child.clone(), "Alfa", global);
        assert_eq!(r["result"]["valueBoolean"], expected, "{r}");
    }
}

#[test]
fn failed_intersection_cannot_supply_a_display() {
    let child = json!({"include":[{"system":CS,"concept":[{"code":"B"}]}]});
    let failed = json!({"system":CS,"concept":[{"code":"A","display":"Stale"}],"valueSet":[CHILD]});
    let winner = json!({"system":CS,"concept":[{"code":"A"}]});
    for display in ["Wrong", "Stale"] {
        let r = validate(json!([failed, winner]), child.clone(), display, false);
        let message = r["message"]["valueString"].as_str().unwrap();
        assert!(message.contains("Valid display is 'Alpha'"), "{message}");
        assert_eq!(r["result"]["valueBoolean"], false);
    }
    let winner = json!({"system":CS,"concept":[{"code":"A","display":"Winning choice"}]});
    let r = validate(json!([failed, winner]), child, "Wrong", false);
    let message = r["message"]["valueString"].as_str().unwrap();
    assert!(message.contains("one of 2 choices"), "{message}");
    assert!(
        message.contains("Winning choice") && !message.contains("Stale"),
        "{message}"
    );
}

#[test]
fn display_language_uses_the_matching_include_designations() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for (system, code, base, language, translation) in [
        (CS, "A", "Alpha", "de-CH", "Alfa"),
        ("urn:ietf:bcp:47", "nl", "Dutch", "nl", "Nederlands"),
    ] {
        let include = |value: &str| {
            json!({"system":system,"concept":[{"code":code,"display":base,
            "designation":[{"language":language,"value":value}]}]})
        };
        let mut failed = include("Stale");
        failed["valueSet"] = json!([CHILD]);
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[failed,include(translation)]}}},
            {"name":"displayLanguage","valueCode":language},
            {"name":"coding","valueCoding":{"system":system,"code":code}},
            {"name":"tx-resource","resource":self::system()},
            {"name":"tx-resource","resource":{"resourceType":"ValueSet","url":CHILD,"status":"active",
                "compose":{"include":[{"system":CS,"concept":[{"code":"B"}]}]}}}]});
        let answer = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
        assert!(
            answer["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "display" && p["valueString"] == translation),
            "{answer}"
        );
    }
}

#[test]
fn expansion_property_uri_conflict_is_a_422() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for uri in ["urn:base", "urn:other"] {
        let mut base = system();
        let mut supp = supplement();
        for (cs, u) in [(&mut base, "urn:base"), (&mut supp, uri)] {
            cs["property"] = json!([{"code":"category","uri":u,"type":"string"}]);
            cs["concept"][0]["property"] = json!([{"code":"category","valueString":"test"}]);
        }
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":CS}]}}},
            {"name":"property","valueCode":"*"},{"name":"useSupplement","valueCanonical":SUPP},
            {"name":"tx-resource","resource":base},{"name":"tx-resource","resource":supp}]});
        let r = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p);
        if uri == "urn:base" {
            r.unwrap();
        } else {
            let e = r.unwrap_err();
            assert_eq!(e.status, 422);
            assert!(
                e.outcome()
                    .to_string()
                    .contains("VS_EXP_PROPERTY_URI_MISMATCH")
            );
        }
    }
}

#[test]
fn imported_display_follows_the_first_successful_intersection() {
    // The first clause visits the translated child but fails on a later import.
    // The second clause uses the same child, so the memo must retain its winning
    // include and the scope in which the display was selected.
    const MISSING: &str = "http://example.org/vs/other";
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let child = json!({"resourceType":"ValueSet","url":CHILD,"status":"active",
        "extension":[{"url":"http://hl7.org/fhir/StructureDefinition/valueset-supplement","valueCanonical":SUPP}],
        "compose":{"include":[{"system":CS,"concept":[{"code":"B"}]},
            {"system":CS,"concept":[{"code":"A","display":"Child choice"}]}]}});
    let other = json!({"resourceType":"ValueSet","url":MISSING,"status":"active",
        "compose":{"include":[{"system":CS,"concept":[{"code":"B"}]}]}});
    for (display, expected) in [("Alfa", true), ("Child choice", true), ("Stale", false)] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[
                    {"system":CS,"concept":[{"code":"A","display":"Stale"}],"valueSet":[CHILD,MISSING]},
                    {"valueSet":[CHILD]}]}}},
            {"name":"coding","valueCoding":{"system":CS,"code":"A","display":display}},
            {"name":"tx-resource","resource":system()},
            {"name":"tx-resource","resource":supplement()},
            {"name":"tx-resource","resource":child},
            {"name":"tx-resource","resource":other}]});
        let answer = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
        let result = answer["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap();
        assert_eq!(result["valueBoolean"], expected, "{display}: {answer}");
    }
}
