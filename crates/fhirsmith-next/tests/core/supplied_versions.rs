//! Several versions of one value set or code system supplied as `tx-resource`, referenced
//! without a version. FHIRsmith (32e35f4d, tx/workers/worker.js findInAdditionalResources)
//! keeps the first supplied unless both versions are semver and the later one is as recent
//! or more. Each row is FHIRsmith's answer to the same request. The tx-ecosystem suites that
//! supply two versions (`version`, `overload`, `default-valueset-version`, `related2`) use
//! semver versions only, where the most recent wins.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn version(value: Value, version: &str) -> Value {
    let mut value = value;
    if !version.is_empty() {
        value["version"] = version.into();
    }
    value
}

/// The position (0-based) of the supplied version the expansion used.
fn chosen(kind: &str, versions: &[&str]) -> usize {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut parameter = vec![];
    for (index, v) in versions.iter().enumerate() {
        let code = format!("c{index}");
        let codes = json!({"resourceType":"CodeSystem","url":"urn:test:multi-cs","status":"active",
            "content":"complete","concept":[{"code":code}]});
        if kind == "CodeSystem" {
            parameter.push(json!({"name":"tx-resource","resource":version(codes, v)}));
        } else {
            if index == 0 {
                parameter.push(json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem",
                    "url":"urn:test:multi-cs","status":"active","content":"complete",
                    "concept":versions.iter().enumerate().map(|(i, _)| json!({"code":format!("c{i}")})).collect::<Vec<_>>()}}));
            }
            parameter.push(json!({"name":"tx-resource","resource":version(json!({
                "resourceType":"ValueSet","url":"urn:test:multi-vs","status":"active",
                "compose":{"include":[{"system":"urn:test:multi-cs","concept":[{"code":code}]}]}}), v)}));
        }
    }
    if kind == "CodeSystem" {
        parameter.push(
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
            "status":"active","compose":{"include":[{"system":"urn:test:multi-cs"}]}}}),
        );
    } else {
        parameter.push(json!({"name":"url","valueUri":"urn:test:multi-vs"}));
    }
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    let codes = out["expansion"]["contains"].as_array().unwrap();
    assert_eq!(codes.len(), 1, "{versions:?}");
    codes[0]["code"].as_str().unwrap()[1..].parse().unwrap()
}

#[test]
fn the_first_supplied_version_is_used_unless_a_later_one_is_a_more_recent_semver() {
    let cases: &[(&[&str], usize)] = &[
        (&["1.0.0", "2.0.0"], 1),
        (&["2.0.0", "1.0.0"], 0),
        (&["1.0", "2.0"], 1),
        (&["1.2", "1.10"], 1),
        (&["1.10", "1.2"], 0),
        (&["1.0.0", "1.0.0"], 1),
        (&["1.0.0", "2.0.0", "1.5.0"], 1),
        (&["3.0.0", "1.0.0", "2.0.0"], 0),
        (&["1.0.0-a", "1.0.0"], 1),
        (&["1.0.0", "1.0.0-a"], 0),
        // not semver on one side or both: the first supplied stays
        (&["1", "2"], 0),
        (&["2", "1"], 0),
        (&["a", "b"], 0),
        (&["2020-01-01", "2021-01-01"], 0),
        (&["", "1.0.0"], 0),
        (&["1.0.0", ""], 0),
        (&["01.0", "1.1"], 0),
        (&["1.0.0", "x", "2.0.0"], 2),
        (&["x", "1.0.0", "2.0.0"], 0),
    ];
    for (versions, expected) in cases {
        for kind in ["ValueSet", "CodeSystem"] {
            assert_eq!(chosen(kind, versions), *expected, "{kind} {versions:?}");
        }
    }
}

#[test]
fn unavailable_exclusion_under_an_unversioned_include() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let system = "http://example.org/fhir/CodeSystem/exclude-unknown";
    for excluded in ["a", "b"] {
        for coding in [
            json!({"system":system,"code":"a"}),
            json!({"system":system,"code":"a","version":"1.0.0"}),
        ] {
            for versions_match in [None, Some(true), Some(false)] {
                let mut req = json!({"resourceType":"Parameters","parameter":[
                    {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                     "compose":{"include":[{"system":system}],"exclude":[
                        {"system":system,"version":"9.9.9","concept":[{"code":excluded}]}]}}},
                    {"name":"coding","valueCoding":coding},
                    {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":system,
                     "version":"1.0.0","status":"active","content":"complete","concept":[{"code":"a"},{"code":"b"}]}}
                ]});
                if let Some(flag) = versions_match {
                    req["parameter"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"name":"versionsMatch","valueBoolean":flag}));
                }
                let result = execute(
                    &catalog.view(vec![], &req),
                    "ValueSet",
                    "validate-code",
                    &req,
                );
                if versions_match == Some(false) {
                    assert!(
                        result.unwrap()["parameter"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
                    );
                } else {
                    let err = result.unwrap_err();
                    assert_eq!(err.status, 422);
                    assert_eq!(err.code, "not-found");
                    assert!(
                        err.message.contains("9.9.9") && err.message.contains("1.0.0"),
                        "{err:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_known_concept_is_not_evidence_in_another_edition() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let system = "http://example.org/fhir/CodeSystem/rebound";
    for (old_code, expected) in [("A", false), ("B", true)] {
        let cs = |v: &str, code: &str| {
            json!({"resourceType":"CodeSystem","url":system,
            "status":"active","version":v,"content":"complete","caseSensitive":false,
            "concept":[{"code":code,"display":"Alpha"}]})
        };
        for submitted in ["A", "a"] {
            let req = json!({"resourceType":"Parameters","parameter":[
                {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{
                    "include":[{"system":system,"version":"2.0.0"}],
                    "exclude":[{"system":system,"version":"1.0.0"}]}}},
                {"name":"versionsMatch","valueBoolean":true},
                {"name":"coding","valueCoding":{"system":system,"version":"2.0.0","code":submitted}},
                {"name":"tx-resource","resource":cs("2.0.0","A")},
                {"name":"tx-resource","resource":cs("1.0.0",old_code)}]});
            let answer = execute(
                &catalog.view(vec![], &req),
                "ValueSet",
                "validate-code",
                &req,
            )
            .unwrap();
            let result = answer["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == "result")
                .unwrap();
            assert_eq!(
                result["valueBoolean"], expected,
                "{old_code} {submitted}: {answer}"
            );
        }
    }
}
