use super::*;
use crate::Catalog;
use std::sync::Arc;

fn tx(release: Release, resources: Vec<Value>, p: Vec<Value>) -> Tx<Value> {
    let view = Arc::new(Catalog::load(vec![], resources).unwrap()).view(vec![], &json!({}));
    super::super::execute_release(release, &view, "ConceptMap", "translate", &parameters(p))
}
fn cm(groups: Value) -> Value {
    json!({"resourceType":"ConceptMap","url":"urn:map","version":"1","group":groups})
}
fn primary(map: Value) -> Value {
    json!({"name":INSTANCE,"resource":map})
}
fn input(name: &str, sys: &str, code: &str) -> Value {
    part(name, "valueCoding", coding(sys, None, code, None))
}
fn matches(v: &Value) -> Vec<&Value> {
    list(v, "parameter")
        .iter()
        .filter(|v| v["name"] == "match")
        .collect()
}
fn sub<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    list(v, "part")
        .iter()
        .find(|p| field(p, "name") == Some(name))
        .and_then(|p| typed(p).map(|(_, v)| v))
}
fn code_system(s: &str, codes: &[&str]) -> Value {
    json!({"resourceType":"CodeSystem","url":s,"version":"1","content":"complete","caseSensitive":true,"concept":codes.iter().map(|c|json!({"code":c})).collect::<Vec<_>>()})
}
fn scope(s: &str, sys: &str, code: &str) -> Value {
    json!({"resourceType":"ValueSet","url":s,"compose":{"include":[{"system":sys,"concept":[{"code":code}]}]}})
}

#[test]
fn explicit_r4_mapping_request_scope_and_context() {
    let mut map = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"A,B","target":[{"code":"x","equivalence":"narrower"},{"code":"y","equivalence":"wider"}]}],"unmapped":{"mode":"provided"}}]),
    );
    map["sourceCanonical"] = "urn:declared".into();
    let installed = vec![
        code_system("urn:s", &["A", "B", "A,B"]),
        code_system("urn:t", &["x", "y"]),
        scope("urn:declared", "urn:s", "A,B"),
        scope("urn:allowed", "urn:s", "A"),
        scope("urn:one", "urn:t", "y"),
    ];
    let mut req = vec![
        primary(map.clone()),
        input("coding", "urn:s", "A,B"),
        part("target", "valueUri", "urn:t"),
    ];
    // a target scope that is not a value set keeps the matches, each with a note
    // (holdToTargetScope); the target-scope rule is tested below
    let v = tx(Release::R4, installed.clone(), req.clone()).unwrap();
    assert_eq!(matches(&v).len(), 2);
    req.remove(2);
    let v = tx(Release::R4, installed.clone(), req.clone()).unwrap();
    assert_eq!(matches(&v).len(), 2);
    req.push(part("target", "valueUri", "urn:one"));
    let v = tx(Release::R4, installed.clone(), req.clone()).unwrap();
    assert_eq!(matches(&v).len(), 1);
    assert_eq!(sub(matches(&v)[0], "concept").unwrap()["code"], "y");
    req.push(part("source", "valueUri", "urn:allowed"));
    assert_eq!(
        arg(&tx(Release::R4, installed.clone(), req).unwrap(), "result"),
        Some(&Value::Bool(false))
    );
    assert!(
        matches(
            &tx(
                Release::R4,
                installed,
                vec![primary(map), input("coding", "urn:s", "B")]
            )
            .unwrap()
        )
        .is_empty()
    );
}

/// FHIRsmith, asked `ConceptMap/$translate?url=http://hl7.org/fhir/ConceptMap/sc-medicationdispense-status&system=http://terminology.hl7.org/CodeSystem/medicationdispense-status&code=on-hold&target=http://hl7.org/fhir/resource-status`
/// (a code system, not a value set, as the R4 `target`), answers 200 with the match and a
/// note: the map was nominated, so the target scope is only used to hold the answers to it
/// (holdToTargetScope), and a target that cannot be checked against it is kept with a note.
/// Only when no map is nominated does the scope have to be a value set, since its code
/// systems are then what finds the maps (systemsOfScope), and that is a 404.
#[test]
fn unresolvable_target_scope_keeps_the_answers_of_a_nominated_map() {
    let map = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"A","target":[{"code":"x","equivalence":"equivalent"}]},{"code":"B","target":[{"code":"y","equivalence":"equivalent"}]}]}]),
    );
    let installed = vec![
        code_system("urn:s", &["A", "B"]),
        code_system("urn:t", &["x", "y"]),
        scope("urn:only-y", "urn:t", "y"),
        map,
    ];
    let ask = |release: Release, scope: &str, code: &str, nominated: bool| {
        let r4 = release == Release::R4;
        let mut p = vec![
            part("system", "valueUri", "urn:s"),
            part(if r4 { "code" } else { "sourceCode" }, "valueCode", code),
            part(if r4 { "target" } else { "targetScope" }, "valueUri", scope),
        ];
        if nominated {
            p.insert(0, part("url", "valueUri", "urn:map"));
        }
        tx(release, installed.clone(), p)
    };
    let why = |scope: &str| {
        format!(
            "'urn:t#x' could not be checked against the target scope '{scope}' (The value set '{scope}', which is the targetScope parameter, could not be found, so the scope of the translation cannot be determined)"
        )
    };
    for release in [Release::R4, Release::R5] {
        for scope in ["urn:t", "urn:nothing"] {
            let v = ask(release, scope, "A", true).unwrap();
            assert_eq!(arg(&v, "result"), Some(&Value::Bool(true)));
            let m = matches(&v);
            assert_eq!(m.len(), 1);
            assert_eq!(sub(m[0], "concept").unwrap()["code"], "x");
            assert_eq!(sub(m[0], "note"), Some(&Value::from(why(scope))));
            // the note comes before what the R4 form adds after originMap
            let names: Vec<_> = list(m[0], "part")
                .iter()
                .filter_map(|p| field(p, "name"))
                .collect();
            let origin = names.iter().position(|n| *n == "originMap").unwrap();
            assert_eq!(names[origin + 1], "note");
            if release == Release::R4 {
                assert_eq!(names[origin + 2], "source");
            }
            let e = ask(release, scope, "A", false).unwrap_err();
            assert_eq!(e.status, 404);
            assert_eq!(
                e.message,
                format!(
                    "The value set '{scope}', which is the targetScope parameter, could not be found, so the scope of the translation cannot be determined"
                )
            );
        }
        // a value set it does have still holds the answers to it
        let v = ask(release, "urn:only-y", "A", true).unwrap();
        assert_eq!(arg(&v, "result"), Some(&Value::Bool(false)));
        assert!(matches(&v).is_empty());
        let v = ask(release, "urn:only-y", "B", true).unwrap();
        assert_eq!(sub(matches(&v)[0], "concept").unwrap()["code"], "y");
        assert_eq!(sub(matches(&v)[0], "note"), None);
    }
}

/// FHIRsmith, asked `ConceptMap/$translate?url=…/loinc-smoking-status-to-snomed-ct-uv-ips&system=http://loinc.org&code=LA15920-4`,
/// answers result=false because LA15920-4 is not in the map's source value set, although the
/// map has an element for it; official case translate-6b states the same rule. When the declared
/// scope is not a known value set (IPS 1.1.0 absence-to-snomed-uv-ips names a CodeSystem) it
/// answers 404 with the message asserted here.
#[test]
fn r4_nominated_map_is_held_to_its_declared_source_scope() {
    let mut map = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"A","target":[{"code":"x","equivalence":"equivalent"}]},{"code":"B","target":[{"code":"y","equivalence":"equivalent"}]}]}]),
    );
    map["sourceUri"] = "urn:allowed".into();
    let mut installed = vec![
        code_system("urn:s", &["A", "B"]),
        code_system("urn:t", &["x", "y"]),
        scope("urn:allowed", "urn:s", "A"),
        map.clone(),
    ];
    let ask = |installed: &Vec<Value>, code: &str| {
        tx(
            Release::R4,
            installed.clone(),
            vec![
                part("url", "valueUri", "urn:map"),
                part("system", "valueUri", "urn:s"),
                part("code", "valueCode", code),
            ],
        )
    };
    let v = ask(&installed, "A").unwrap();
    assert_eq!(sub(matches(&v)[0], "concept").unwrap()["code"], "x");
    let v = ask(&installed, "B").unwrap();
    assert_eq!(arg(&v, "result"), Some(&Value::Bool(false)));
    assert!(matches(&v).is_empty());
    map["sourceUri"] = "urn:s".into();
    installed[3] = map;
    let e = ask(&installed, "A").unwrap_err();
    assert_eq!(e.status, 404);
    assert_eq!(
        e.message,
        "The value set 'urn:s', which is the source scope of the ConceptMap 'urn:map', could not be found, so the scope of the translation cannot be determined"
    );
}

#[test]
fn typed_r5_dependencies_products_reversal_and_no_map() {
    let mut map = cm(
        json!([{"source":"urn:s|2","target":"urn:t|3","element":[{"code":"a","target":[{"code":"b","relationship":"source-is-narrower-than-target","dependsOn":[{"attribute":"state","valueBoolean":true}],"product":[{"attribute":"extra","valueCoding":{"system":"urn:k","code":"x"}}],"property":[{"code":"rank","valueInteger":4}]}]},{"code":"none","noMap":true}],"unmapped":{"mode":"use-source-code","relationship":"equivalent"}}]),
    );
    map["additionalAttribute"] =
        json!([{"code":"state","uri":"urn:state"},{"code":"extra","uri":"urn:extra"}]);
    map["property"] = json!([{"code":"rank","uri":"urn:rank"}]);
    // a group whose source names a version applies to a coding of that version only
    // (listGroupsInScope, canonicalMatches)
    let p = vec![primary(map.clone()), input("sourceCoding", "urn:s", "a")];
    assert!(matches(&tx(Release::R5, vec![], p).unwrap()).is_empty());
    let versioned =
        |system: &str, version: &str, code: &str| coding(system, Some(version), code, None);
    // FHIRsmith reads no dependency and reports products only (translateUsingGroupsForwards)
    let v = tx(
        Release::R5,
        vec![],
        vec![
            primary(map.clone()),
            part("sourceCoding", "valueCoding", versioned("urn:s", "2", "a")),
        ],
    )
    .unwrap();
    let m = matches(&v)[0];
    assert_eq!(
        sub(m, "relationship"),
        Some(&json!("source-is-narrower-than-target"))
    );
    // the group's target as written (FHIRsmith then fails the translation on it:
    // group_target_with_a_version_fails_the_translation_as_fhirsmith)
    assert_eq!(
        sub(m, "concept").unwrap(),
        &json!({"system":"urn:t|3","code":"b"})
    );
    assert!(list(m, "part").iter().any(|p| p["name"] == "product"));
    for n in ["dependsOn", "property"] {
        assert!(!list(m, "part").iter().any(|p| p["name"] == n));
    }
    // FHIRsmith reports a reverse match as the map states it: concept is the target named,
    // sourceConcept the source found, and the relationship is not inverted.
    let reverse = vec![
        primary(map.clone()),
        part("targetCoding", "valueCoding", versioned("urn:t", "3", "b")),
    ];
    let v = tx(Release::R5, vec![], reverse).unwrap();
    assert!(matches(&v).iter().any(|m| sub(m, "relationship")
        == Some(&json!("source-is-narrower-than-target"))
        && sub(m, "concept").unwrap()["code"] == "b"
        && sub(m, "sourceConcept").unwrap() == &json!({"system":"urn:s","code":"a"})));
    let map = {
        let mut map = map;
        map["group"][0]["source"] = "urn:s".into();
        map
    };
    let v = tx(
        Release::R5,
        vec![],
        vec![primary(map), input("sourceCoding", "urn:s", "none")],
    )
    .unwrap();
    assert_eq!(arg(&v, "result"), Some(&Value::Bool(false)));
    assert_eq!(sub(matches(&v)[0], "noMap"), Some(&json!(true)));
    assert_eq!(
        sub(matches(&v)[0], "sourceConcept").unwrap()["code"],
        "none"
    );
}

#[test]
fn conflicts_modifiers_scoped_negatives_and_delegation() {
    let basic = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"a","target":[{"code":"b","equivalence":"equal"}]}]}]),
    );
    let paths = [
        "",
        "/group/0",
        "/group/0/element/0",
        "/group/0/element/0/target/0",
    ];
    for ptr in paths {
        let mut map = basic.clone();
        map.pointer_mut(ptr).unwrap()["modifierExtension"] =
            json!([{"url":"urn:unknown","valueBoolean":true}]);
        assert_eq!(
            tx(
                Release::R4,
                vec![],
                vec![primary(map), input("coding", "urn:s", "a")]
            )
            .unwrap_err()
            .status,
            422
        );
    }
    let cycle = cm(
        json!([{"source":"urn:s","target":"urn:t","unmapped":{"mode":"other-map","url":"urn:map|1"}}]),
    );
    assert_eq!(
        tx(
            Release::R4,
            vec![cycle],
            vec![
                part("url", "valueUri", "urn:map"),
                input("coding", "urn:s", "a")
            ]
        )
        .unwrap_err()
        .code,
        "business-rule"
    );
    let m = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"n","target":[{"equivalence":"unmatched"}]}]}]),
    );
    let v = tx(
        Release::R4,
        vec![],
        vec![primary(m), input("coding", "urn:s", "n")],
    )
    .unwrap();
    // A codeless negative R4 target is FHIRsmith's noMap (official case translate-4).
    assert_eq!(arg(&v, "result"), Some(&Value::Bool(false)));
    assert_eq!(sub(matches(&v)[0], "noMap"), Some(&json!(true)));
}

#[test]
fn r4_dependency_product_and_delegated_fixed_target_scope() {
    let mut child = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"A","target":[{"code":"B","equivalence":"equal","dependsOn":[{"property":"urn:eye","system":"urn:side","value":"left"}],"product":[{"property":"urn:answer","system":"urn:yes","value":"Y"}]}]}],"unmapped":{"mode":"fixed","code":"C","display":"Fallback"}}]),
    );
    child["url"] = "urn:child".into();
    let mut parent = cm(
        json!([{"source":"urn:s","target":"urn:t","unmapped":{"mode":"other-map","url":"urn:child|1"}}]),
    );
    parent["targetCanonical"] = "urn:one".into();
    let resources = vec![
        child.clone(),
        parent,
        scope("urn:one", "urn:t", "B"),
        code_system("urn:t", &["B", "C"]),
    ];
    let base = vec![
        part("url", "valueUri", "urn:map"),
        input("coding", "urn:s", "A"),
    ];
    // FHIRsmith does not read the dependency: the map's dependsOn does not hold the match back
    let v = tx(Release::R4, resources.clone(), base).unwrap();
    let m = matches(&v)[0];
    assert_eq!(sub(m, "concept").unwrap()["code"], "B");
    let product = list(m, "part")
        .iter()
        .find(|p| p["name"] == "product")
        .unwrap();
    assert_eq!(
        sub(product, "concept").unwrap(),
        &json!({"system":"urn:yes","code":"Y"})
    );
    assert_eq!(sub(product, "element"), Some(&json!("urn:answer")));
    // FHIRsmith does not hold a delegated map's answer to the delegating map's target scope;
    // the match is attributed to the map the chain started from.
    let delegated = tx(
        Release::R4,
        resources.clone(),
        vec![
            part("url", "valueUri", "urn:map"),
            input("coding", "urn:s", "missing"),
        ],
    )
    .unwrap();
    assert_eq!(sub(matches(&delegated)[0], "concept").unwrap()["code"], "C");
    assert_eq!(
        sub(matches(&delegated)[0], "originMap"),
        Some(&json!("urn:map|1"))
    );
    assert_eq!(
        arg(&delegated, "used-conceptmap"),
        Some(&json!("urn:child|1"))
    );
    let fixed = tx(
        Release::R4,
        resources,
        vec![primary(child), input("coding", "urn:s", "missing")],
    )
    .unwrap();
    assert_eq!(sub(matches(&fixed)[0], "concept").unwrap()["code"], "C");
}

#[test]
fn r5_checks_declared_scopes_and_reverse_selector_system() {
    let mut map = cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"A","target":[{"code":"B","relationship":"equivalent"},{"code":"C","relationship":"equivalent"}]},{"code":"Z","target":[{"code":"B","relationship":"equivalent"}]}]}]),
    );
    map["sourceScopeCanonical"] = "urn:src".into();
    map["targetScopeCanonical"] = "urn:tgt".into();
    let data = vec![
        scope("urn:src", "urn:s", "A"),
        scope("urn:tgt", "urn:t", "B"),
        code_system("urn:s", &["A", "Z"]),
        code_system("urn:t", &["B", "C"]),
    ];
    // The map's declared scope limits the concept asked about (FHIRsmith filterMapsByScope);
    // what it maps to is not held to the other scope.
    for (argname, sys, code, want) in [
        ("sourceCoding", "urn:s", "A", vec!["B", "C"]),
        ("sourceCoding", "urn:s", "Z", vec![]),
        ("targetCoding", "urn:t", "B", vec!["A", "Z"]),
        ("targetCoding", "urn:t", "C", vec![]),
    ] {
        let v = tx(
            Release::R5,
            data.clone(),
            vec![primary(map.clone()), input(argname, sys, code)],
        )
        .unwrap();
        let side = if argname == "sourceCoding" {
            "concept"
        } else {
            "sourceConcept"
        };
        let got: Vec<_> = matches(&v)
            .iter()
            .map(|m| sub(m, side).unwrap()["code"].as_str().unwrap())
            .collect();
        assert_eq!(got, want);
    }
    let other = tx(
        Release::R5,
        data,
        vec![
            primary(map),
            input("targetCoding", "urn:t", "B"),
            part("sourceSystem", "valueUri", "urn:other"),
        ],
    )
    .unwrap();
    assert_eq!(arg(&other, "result"), Some(&Value::Bool(false)));
    assert!(matches(&other).is_empty());
}

/// Official cases translate-vs-*: value sets in place of codes, forwards and in reverse.
#[test]
fn value_sets_stand_for_their_codes_in_both_directions() {
    let vs = |url: &str, sys: &str, codes: &[&str]| {
        json!({"resourceType":"ValueSet","url":url,"compose":{"include":[{"system":sys,
            "concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()}]}})
    };
    let map = cm(json!([{"source":"urn:s","target":"urn:t","element":[
        {"code":"s1","target":[{"valueSet":"urn:t12","relationship":"equivalent"}]},
        {"valueSet":"urn:s34","target":[{"code":"t3","relationship":"equivalent"}]}],
        "unmapped":{"mode":"fixed","valueSet":"urn:t46","relationship":"related-to"}}]));
    let data = vec![
        code_system("urn:s", &["s1", "s2", "s3", "s4"]),
        code_system("urn:t", &["t1", "t2", "t3", "t4", "t6"]),
        vs("urn:t12", "urn:t", &["t1", "t2"]),
        vs("urn:s34", "urn:s", &["s3", "s4"]),
        vs("urn:t46", "urn:t", &["t4", "t6"]),
    ];
    let codes = |name: &str, sys: &str, code: &str, side: &str| -> Vec<String> {
        let v = tx(
            Release::R5,
            data.clone(),
            vec![primary(map.clone()), input(name, sys, code)],
        )
        .unwrap();
        assert_eq!(arg(&v, "result"), Some(&Value::Bool(true)));
        matches(&v)
            .iter()
            .map(|m| sub(m, side).unwrap()["code"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        codes("sourceCoding", "urn:s", "s1", "concept"),
        ["t1", "t2"]
    );
    assert_eq!(codes("sourceCoding", "urn:s", "s3", "concept"), ["t3"]);
    assert_eq!(
        codes("sourceCoding", "urn:s", "s2", "concept"),
        ["t4", "t6"]
    );
    assert_eq!(
        codes("targetCoding", "urn:t", "t3", "sourceConcept"),
        ["s3", "s4"]
    );
    assert_eq!(
        codes("targetCoding", "urn:t", "t2", "sourceConcept"),
        ["s1"]
    );
}

/// A group target written `system|version` (an R5 canonical): FHIRsmith (`280b0906`,
/// `tx/provider.js` `getCodeSystemProvider`) splits `system|version` cleanly when the
/// coding carries no separate `version` (only rejecting an explicit conflicting `version`).
#[test]
fn group_target_with_a_version_resolves_against_pinned_version() {
    let installed = vec![
        code_system("urn:s", &["A"]),
        json!({"resourceType":"CodeSystem","url":"urn:t","version":"2","status":"active","content":"complete","concept":[{"code":"x","display":"X"}]}),
        scope("urn:scope", "urn:t", "x"),
    ];
    for release in [Release::R4, Release::R5] {
        let rel = if release == Release::R4 {
            "equivalence"
        } else {
            "relationship"
        };
        let piped = json!({"source":"urn:s","target":"urn:t|2","element":[{"code":"A","target":[{"code":"x",rel:"equivalent"}]}]});
        let plain = json!({"source":"urn:s","target":"urn:t","element":[{"code":"A","target":[{"code":"x",rel:"equivalent"}]}]});
        for with_scope in [false, true] {
            let mut req = vec![
                primary(cm(json!([piped.clone(), plain.clone()]))),
                input("coding", "urn:s", "A"),
            ];
            if with_scope {
                let name = if release == Release::R4 {
                    "target"
                } else {
                    "targetScope"
                };
                req.push(part(name, "valueUri", "urn:scope"));
            }
            let v = tx(release, installed.clone(), req).unwrap();
            let found: Vec<_> = matches(&v)
                .iter()
                .map(|m| sub(m, "concept").unwrap()["system"].clone())
                .collect();
            if with_scope {
                // `urn:t|2#x` is left out of `urn:scope` (whose include is `urn:t`), while `urn:t#x` stays
                assert_eq!(found, [json!("urn:t")], "{v}");
                assert_eq!(
                    arg(&v, "message"),
                    Some(&json!(
                        "A translation was left out because it is not in the target scope 'urn:scope': urn:t|2#x"
                    )),
                    "{v}"
                );
            } else {
                assert_eq!(found, [json!("urn:t|2"), json!("urn:t")], "{v}");
                assert_eq!(arg(&v, "message"), None, "{v}");
            }
            assert_eq!(arg(&v, "result"), Some(&Value::Bool(true)), "{v}");
        }
    }
}

/// The issue FHIRsmith gives for a map that gave no translation (translate.js mapIssue).
fn why(id: &str, code: &str, tx: &str, text: &str) -> Value {
    json!({
        "severity": "error", "code": code,
        "details": {"text": text, "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": tx}]},
        "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id", "valueString": id}]
    })
}
fn issues(v: &Value) -> Vec<Value> {
    arg(v, "issues")
        .map(|r| list(r, "issue").to_vec())
        .unwrap_or_default()
}
fn names(v: &Value) -> Vec<&str> {
    list(v, "parameter")
        .iter()
        .filter_map(|p| field(p, "name"))
        .collect()
}
fn cc(codings: &[(&str, &str)]) -> Value {
    json!({"coding": codings.iter().map(|(s, c)| coding(s, None, c, None)).collect::<Vec<_>>()})
}
fn r5_map() -> Value {
    cm(
        json!([{"source":"urn:s","target":"urn:t","element":[{"code":"A","target":[{"code":"x","relationship":"equivalent"}]},{"code":"A2","target":[{"code":"x","relationship":"equivalent"}]},{"code":"B"}]}]),
    )
}

/// FHIRsmith 89e6b5bd (tx/workers/translate.js codingsOf, combineAnswers): every coding of a
/// CodeableConcept is translated; the matches of all of them, each kept once, result true if
/// any was translated, the messages of the translated ones; when none was, every coding's
/// message (each once, joined with `; `) and every coding's issues (each once, by text).
#[test]
fn codeable_concept_translates_every_coding() {
    let installed = vec![
        code_system("urn:s", &["A", "A2", "B", "C"]),
        code_system("urn:t", &["x"]),
        r5_map(),
    ];
    let ask = |name: &str, concept: Value| {
        tx(
            Release::R5,
            installed.clone(),
            vec![
                part(name, "valueCodeableConcept", concept),
                part("targetSystem", "valueUri", "urn:t"),
            ],
        )
        .unwrap()
    };
    // the first coding has no map; the second is translated
    let v = ask(
        "sourceCodeableConcept",
        cc(&[("urn:other", "Z"), ("urn:s", "A")]),
    );
    assert_eq!(arg(&v, "result"), Some(&Value::Bool(true)));
    assert_eq!(matches(&v).len(), 1);
    assert_eq!(sub(matches(&v)[0], "sourceConcept").unwrap()["code"], "A");
    // the untranslated coding's message and issues are not part of a translation
    assert_eq!(names(&v), ["match", "result"]);
    // R4's name, and two codings with the same target: two matches, each saying its source
    let v = ask("codeableConcept", cc(&[("urn:s", "A"), ("urn:s", "A2")]));
    assert_eq!(matches(&v).len(), 2);
    // the same coding twice: its match once
    let v = ask(
        "sourceCodeableConcept",
        cc(&[("urn:s", "A"), ("urn:s", "A")]),
    );
    assert_eq!(matches(&v).len(), 1);
    // none translated: one message, each coding's reason
    let v = ask(
        "sourceCodeableConcept",
        cc(&[("urn:s", "B"), ("urn:s", "C")]),
    );
    assert_eq!(
        v["parameter"],
        json!([
            {"name": "message", "valueString": "No translations found"},
            {"name": "issues", "resource": {"resourceType": "OperationOutcome", "issue": [
                why("TRANSLATE_CONCEPTMAP_NO_MAPPING", "business-rule", "code-rule", "The ConceptMap urn:map|1 has no mapping for urn:s#B"),
                why("TRANSLATE_CONCEPTMAP_NO_MAPPING", "business-rule", "code-rule", "The ConceptMap urn:map|1 has no mapping for urn:s#C"),
            ]}},
            {"name": "result", "valueBoolean": false}
        ])
    );
    // messages that differ are joined
    let v = ask(
        "sourceCodeableConcept",
        cc(&[("urn:s", "B"), ("urn:other", "Z")]),
    );
    assert_eq!(
        arg(&v, "message").and_then(Value::as_str),
        Some(
            "No translations found; No ConceptMap is available to translate from 'urn:other' (no version given) to 'urn:t'"
        )
    );
    assert_eq!(issues(&v).len(), 1);
    // a CodeableConcept with no coding is refused, by its name
    let e = tx(
        Release::R5,
        installed.clone(),
        vec![part(
            "targetCodeableConcept",
            "valueCodeableConcept",
            json!({"text":"t"}),
        )],
    )
    .unwrap_err();
    assert_eq!(
        e.message,
        "targetCodeableConcept must contain at least one coding"
    );
}

/// FHIRsmith 89e6b5bd (translate.js handleTypeLevelTranslate; its test "a named ConceptMap that
/// is not known"): a map named by url that the server does not know is an answer - result
/// false, the message, and an issue saying the map is not known and which codings it can't
/// translate - before the sourceScope parameter or R5's refusal of `reverse` is looked at.
#[test]
fn unknown_named_map_is_no_translation_with_an_issue() {
    let installed = vec![
        code_system("urn:s", &["A", "B"]),
        scope("urn:allowed", "urn:s", "B"),
    ];
    for release in [Release::R4, Release::R5] {
        let v = tx(
            release,
            installed.clone(),
            vec![
                part("url", "valueUri", "urn:nope"),
                part("conceptMapVersion", "valueString", "2"),
                part(
                    "sourceCodeableConcept",
                    "valueCodeableConcept",
                    cc(&[("urn:s", "A"), ("urn:s", "B")]),
                ),
                part("sourceScope", "valueUri", "urn:allowed"),
                part("reverse", "valueBoolean", false),
            ],
        )
        .unwrap();
        let text = "The ConceptMap urn:nope|2 is not known, so it can't translate urn:s#A, urn:s#B";
        assert_eq!(
            v["parameter"],
            json!([
                {"name": "message", "valueString": text},
                {"name": "result", "valueBoolean": false},
                {"name": "issues", "resource": {"resourceType": "OperationOutcome", "issue": [
                    why("TRANSLATE_CONCEPTMAP_UNKNOWN", "not-found", "not-found", text)
                ]}}
            ]),
            "{release:?}"
        );
    }
}

/// FHIRsmith 89e6b5bd (translate.js translateOne, filterMapsByScope): a candidate map whose
/// declared source scope does not hold the code is why there is no translation
/// (TRANSLATE_CONCEPTMAP_SOURCE_SCOPE), forwards only; with no map left, the no-map answer
/// carries it.
#[test]
fn map_out_of_source_scope_is_said_to_be_why() {
    let mut map = r5_map();
    map["sourceScopeUri"] = "urn:allowed".into();
    let installed = vec![
        code_system("urn:s", &["A", "B"]),
        code_system("urn:t", &["x"]),
        scope("urn:allowed", "urn:s", "A"),
        map,
    ];
    let v = tx(
        Release::R5,
        installed.clone(),
        vec![
            input("sourceCoding", "urn:s", "B"),
            part("targetSystem", "valueUri", "urn:t"),
        ],
    )
    .unwrap();
    assert_eq!(names(&v), ["message", "result", "issues"]);
    assert_eq!(
        issues(&v),
        [why(
            "TRANSLATE_CONCEPTMAP_SOURCE_SCOPE",
            "business-rule",
            "not-in-vs",
            "The ConceptMap urn:map|1 doesn't apply: urn:s#B is not in its source scope urn:allowed"
        )]
    );
    // the target concept named (reverse): no issues
    let v = tx(
        Release::R5,
        installed,
        vec![
            input("targetCoding", "urn:t", "x"),
            part("system", "valueUri", "urn:s"),
        ],
    )
    .unwrap();
    assert!(arg(&v, "issues").is_none());
}

/// FHIRsmith 89e6b5bd (translate.js whyNoTranslation): a map that was consulted and gave no
/// translation says why - no group from the code's system to the target
/// (TRANSLATE_CONCEPTMAP_NO_GROUP, `(any)` with no target asked for), what it maps the code to
/// is outside the target scope (TRANSLATE_CONCEPTMAP_TARGET_SCOPE), or no mapping for the code
/// (TRANSLATE_CONCEPTMAP_NO_MAPPING); the issues come ahead of the result.
#[test]
fn consulted_map_says_why_it_gave_no_translation() {
    let installed = vec![
        code_system("urn:s", &["A", "B"]),
        code_system("urn:t", &["x", "y"]),
        scope("urn:one", "urn:t", "y"),
        r5_map(),
    ];
    let ask = |extra: Vec<Value>| {
        let mut p = vec![part("url", "valueUri", "urn:map")];
        p.extend(extra);
        tx(Release::R5, installed.clone(), p).unwrap()
    };
    let v = ask(vec![
        input("sourceCoding", "urn:s", "A"),
        part("targetSystem", "valueUri", "urn:u"),
    ]);
    assert_eq!(names(&v), ["issues", "result", "message"]);
    assert_eq!(
        issues(&v),
        [why(
            "TRANSLATE_CONCEPTMAP_NO_GROUP",
            "business-rule",
            "code-rule",
            "The ConceptMap urn:map|1 has no group that maps from urn:s to urn:u"
        )]
    );
    let v = ask(vec![input("sourceCoding", "urn:other", "A")]);
    assert_eq!(
        issues(&v)[0]["details"]["text"],
        "The ConceptMap urn:map|1 has no group that maps from urn:other to (any)"
    );
    let v = ask(vec![
        input("sourceCoding", "urn:s", "A"),
        part("targetScope", "valueUri", "urn:one"),
    ]);
    assert_eq!(arg(&v, "result"), Some(&Value::Bool(false)));
    assert_eq!(names(&v), ["message", "issues", "result"]);
    assert_eq!(
        issues(&v),
        [why(
            "TRANSLATE_CONCEPTMAP_TARGET_SCOPE",
            "business-rule",
            "not-in-vs",
            "The ConceptMap urn:map|1 maps urn:s#A to urn:t#x, which is not in the target scope urn:one"
        )]
    );
    let v = ask(vec![input("sourceCoding", "urn:s", "B")]);
    assert_eq!(
        issues(&v)[0]["details"]["text"],
        "The ConceptMap urn:map|1 has no mapping for urn:s#B"
    );
    // a translation: no issues
    let v = ask(vec![input("sourceCoding", "urn:s", "A")]);
    assert_eq!(arg(&v, "result"), Some(&Value::Bool(true)));
    assert!(arg(&v, "issues").is_none());
}

/// FHIRsmith d7681bf9 (translate.js checkNoImplicitRules): a map with implicit rules the
/// server does not understand is refused (422, CONCEPTMAP_IMPLICIT_RULES_UNKNOWN).
#[test]
fn a_map_with_implicit_rules_not_understood_is_refused() {
    let mut map = r5_map();
    map["implicitRules"] = "urn:test:rules".into();
    let refused = tx(
        Release::R5,
        vec![
            code_system("urn:s", &["A"]),
            code_system("urn:t", &["x"]),
            map,
        ],
        vec![
            input("sourceCoding", "urn:s", "A"),
            part("targetSystem", "valueUri", "urn:t"),
        ],
    )
    .unwrap_err();
    assert_eq!(refused.status, 422);
    assert!(
        refused
            .outcome()
            .to_string()
            .contains("CONCEPTMAP_IMPLICIT_RULES_UNKNOWN"),
        "{}",
        refused.outcome()
    );
}
