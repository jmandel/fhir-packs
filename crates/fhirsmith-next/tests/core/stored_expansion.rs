//! A value set's stored expansion: when it answers a request, and how (FHIRsmith
//! tx/library/stored-expansion.js, tx/workers/expand.js useStoredExpansion and handleStored,
//! validate.js prepare); and `excludeNotForUI` on codes however they are included
//! (expand.js `#passesStatus`).
use fhirsmith_next::{Catalog, TxError, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CS: &str = "urn:test:se";
const VS: &str = "urn:test:se-vs";

fn code_system() -> Value {
    json!({"resourceType":"CodeSystem","url":CS,"version":"1.0.0","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[{"code":"notSelectable","uri":"http://hl7.org/fhir/concept-properties#notSelectable","type":"boolean"},
            {"code":"status","uri":"http://hl7.org/fhir/concept-properties#status","type":"code"}],
        "concept":[{"code":"a","display":"Alpha"},
            {"code":"b","display":"Beta","property":[{"code":"status","valueCode":"retired"}]},
            {"code":"c","display":"Gamma","property":[{"code":"notSelectable","valueBoolean":true}],
                "concept":[{"code":"c1","display":"Gamma one"}]},
            {"code":"d","display":"Delta"}]})
}

fn row(code: &str, display: &str) -> Value {
    json!({"system":CS,"version":"1.0.0","code":code,"display":display})
}

/// The stored expansion: a, b (inactive), c (abstract) with c1 under it.
fn expansion(parameters: Value) -> Value {
    let mut b = row("b", "Beta");
    b["inactive"] = true.into();
    let mut c = row("c", "Gamma");
    c["abstract"] = true.into();
    c["contains"] = json!([row("c1", "Gamma one")]);
    json!({"identifier":"urn:uuid:4f2a8c1e-9b3d-4e6f-a1c2-7d8e9f0a1b2c","timestamp":"2026-12-01T00:00:00Z",
        "total":4,"parameter":parameters,"contains":[row("a","Alpha"), b, c]})
}

fn used() -> Value {
    json!([{"name":"used-codesystem","valueUri":format!("{CS}|1.0.0")}])
}

fn value_set(expansion: Value) -> Value {
    json!({"resourceType":"ValueSet","url":VS,"version":"1.0.0","status":"active","expansion":expansion})
}

fn call(resources: Vec<Value>, op: &str, parameter: Vec<Value>) -> Result<Value, TxError> {
    let catalog = Arc::new(Catalog::load(vec![], resources)?);
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), "ValueSet", op, &p)
}

fn expand(vs: Value, extra: Vec<Value>) -> Result<Value, TxError> {
    let mut parameter = vec![json!({"name":"valueSet","resource":vs})];
    parameter.extend(extra);
    call(vec![], "expand", parameter)
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    let mut out = json!({ "name": name });
    out[kind] = value.into();
    out
}

/// The codes, depth-first, each indented by its depth.
fn tree(answer: &Value) -> Vec<String> {
    fn walk(list: &Value, depth: usize, out: &mut Vec<String>) {
        for c in list.as_array().into_iter().flatten() {
            out.push(format!(
                "{}{}",
                ".".repeat(depth),
                c["code"].as_str().unwrap()
            ));
            walk(&c["contains"], depth + 1, out);
        }
    }
    let mut out = vec![];
    walk(&answer["expansion"]["contains"], 0, &mut out);
    out
}

fn names(answer: &Value) -> Vec<(String, String)> {
    answer["expansion"]["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let value = p
                .as_object()
                .unwrap()
                .iter()
                .find(|(k, _)| k.starts_with("value"))
                .map(|(_, v)| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap();
            (p["name"].as_str().unwrap().to_owned(), value)
        })
        .collect()
}

fn refused(result: Result<Value, TxError>, id: &str, text: &str) {
    let e = result.expect_err(id);
    assert_eq!((e.status, e.code.as_str()), (422, "not-supported"), "{e:?}");
    assert!(
        format!("{e:?}").contains(&format!("\"{id}\"")),
        "{id}: {e:?}"
    );
    assert!(e.message.contains(text), "{text}: {}", e.message);
}

#[test]
fn the_request_selects_and_pages_the_stored_codes() {
    let vs = value_set(expansion(used()));
    let none = expand(vs.clone(), vec![]).unwrap();
    assert_eq!(tree(&none), ["a", "b", "c", ".c1"]);
    assert_eq!(none["expansion"]["total"], 4);
    // (the expansion is made again, not returned as stored)
    assert_ne!(
        none["expansion"]["identifier"],
        expansion(used())["identifier"]
    );
    assert_eq!(none["expansion"]["contains"][0]["version"], "1.0.0");
    let active = expand(vs.clone(), vec![p("activeOnly", "valueBoolean", true)]).unwrap();
    assert_eq!(tree(&active), ["a", "c", ".c1"]);
    // an abstract code is left out, and the code under it moves up
    let ui = expand(vs.clone(), vec![p("excludeNotForUI", "valueBoolean", true)]).unwrap();
    assert_eq!(tree(&ui), ["a", "b", "c1"]);
    assert_eq!(ui["expansion"]["total"], 3);
    let flat = expand(vs.clone(), vec![p("excludeNested", "valueBoolean", true)]).unwrap();
    assert_eq!(tree(&flat), ["a", "b", "c", "c1"]);
    let filtered = expand(vs.clone(), vec![p("filter", "valueString", "gamma")]).unwrap();
    assert_eq!(tree(&filtered), ["c", ".c1"]);
    let page = expand(
        vs,
        vec![
            p("offset", "valueInteger", 1),
            p("count", "valueInteger", 2),
        ],
    )
    .unwrap();
    assert_eq!(tree(&page), ["b", "c"]);
    assert_eq!(page["expansion"]["total"], 4);
}

#[test]
fn the_request_parameters_come_first_then_those_it_was_made_with() {
    let mut made = used().as_array().unwrap().clone();
    made.push(p("activeOnly", "valueBoolean", true));
    let vs = value_set(expansion(Value::Array(made)));
    let answer = expand(
        vs,
        vec![
            p("activeOnly", "valueBoolean", true),
            p("displayLanguage", "valueCode", "en"),
        ],
    )
    .unwrap();
    assert_eq!(
        names(&answer),
        [
            ("displayLanguage".into(), "en".into()),
            ("activeOnly".into(), "true".into()),
            ("used-codesystem".into(), format!("{CS}|1.0.0")),
        ]
    );
}

#[test]
fn an_expansion_that_is_only_a_page_is_refused() {
    let mut total = expansion(used());
    total["total"] = 10.into();
    refused(
        expand(value_set(total.clone()), vec![]),
        "VALUESET_STORED_EXPANSION_PARTIAL",
        "(4 of 10 codes)",
    );
    let mut offset = expansion(used());
    offset["offset"] = 2.into();
    refused(
        expand(value_set(offset), vec![]),
        "VALUESET_STORED_EXPANSION_PARTIAL",
        "(offset 2)",
    );
    // and so is a validation against it
    refused(
        call(
            vec![],
            "validate-code",
            vec![
                json!({"name":"valueSet","resource":value_set(total)}),
                p("system", "valueUri", CS),
                p("code", "valueCode", "a"),
            ],
        ),
        "VALUESET_STORED_EXPANSION_PARTIAL",
        "has a stored expansion that is only part of its expansion",
    );
}

#[test]
fn what_it_was_made_with_must_serve_the_request() {
    let made = |extra: Value| {
        let mut parameters = used().as_array().unwrap().clone();
        parameters.push(extra);
        value_set(expansion(Value::Array(parameters)))
    };
    // a text filter: only the same filter
    let gamma = made(p("filter", "valueString", "gamma"));
    assert!(expand(gamma.clone(), vec![p("filter", "valueString", "Gamma")]).is_ok());
    refused(
        expand(gamma.clone(), vec![]),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "made with filter = 'gamma', but this request has filter = ''",
    );
    refused(
        expand(gamma, vec![p("filter", "valueString", "alpha")]),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "this request has filter = 'alpha'",
    );
    // a narrower selection than the request wants
    for name in ["activeOnly", "excludeNotForUI", "excludePostCoordinated"] {
        let vs = made(p(name, "valueBoolean", true));
        assert!(expand(vs.clone(), vec![p(name, "valueBoolean", true)]).is_ok());
        refused(
            expand(vs, vec![]),
            "VALUESET_STORED_EXPANSION_PARAMETER",
            &format!("made with {name} = 'true', but this request has {name} = 'false'"),
        );
    }
    // designations
    refused(
        expand(
            value_set(expansion(used())),
            vec![p("includeDesignations", "valueBoolean", true)],
        ),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "includeDesignations = 'false', but this request has includeDesignations = 'true'",
    );
    refused(
        expand(
            value_set(expansion(used())),
            vec![p("designation", "valueString", "urn:ietf:bcp:47|de")],
        ),
        "VALUESET_STORED_EXPANSION_MISSING",
        "with no designation 'urn:ietf:bcp:47|de'",
    );
    assert!(
        expand(
            made(p("includeDesignations", "valueBoolean", true)),
            vec![p("includeDesignations", "valueBoolean", true)]
        )
        .is_ok()
    );
}

#[test]
fn the_display_language_is_the_one_it_was_made_in() {
    let plain = value_set(expansion(used()));
    // none recorded: the value set's language, else the default, English
    for ok in ["en", "en-US"] {
        assert!(expand(plain.clone(), vec![p("displayLanguage", "valueCode", ok)]).is_ok());
    }
    refused(
        expand(plain.clone(), vec![p("displayLanguage", "valueCode", "de")]),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "displayLanguage = '(none: the default, en)', but this request has displayLanguage = 'de'",
    );
    let mut german = plain.clone();
    german["language"] = "de".into();
    assert!(
        expand(
            german.clone(),
            vec![p("displayLanguage", "valueCode", "de")]
        )
        .is_ok()
    );
    refused(
        expand(german, vec![p("displayLanguage", "valueCode", "en")]),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "made with displayLanguage = 'de'",
    );
    let mut parameters = used().as_array().unwrap().clone();
    parameters.push(p("displayLanguage", "valueCode", "fr"));
    let french = value_set(expansion(Value::Array(parameters)));
    assert!(
        expand(
            french.clone(),
            vec![p("displayLanguage", "valueCode", "fr")]
        )
        .is_ok()
    );
    refused(
        expand(french, vec![p("displayLanguage", "valueCode", "en")]),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "made with displayLanguage = 'fr'",
    );
    // a validation checks displays against the code system: the language does not matter
    let valid = call(
        vec![code_system()],
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":plain}),
            p("system", "valueUri", CS),
            p("code", "valueCode", "a"),
            p("displayLanguage", "valueCode", "de"),
        ],
    )
    .unwrap();
    assert!(
        valid["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
    );
}

#[test]
fn the_code_system_versions_are_the_ones_it_was_made_from() {
    let vs = value_set(expansion(used()));
    for name in [
        "system-version",
        "force-system-version",
        "check-system-version",
    ] {
        assert!(expand(vs.clone(), vec![p(name, "valueUri", format!("{CS}|1.0.0"))]).is_ok());
        refused(
            expand(vs.clone(), vec![p(name, "valueUri", format!("{CS}|2.0.0"))]),
            "VALUESET_STORED_EXPANSION_VERSION",
            &format!(
                "made with version 1.0.0 of {CS}, but this request asks for version 2.0.0 ({name})"
            ),
        );
    }
    // a validation's membership comes from it too
    refused(
        call(
            vec![],
            "validate-code",
            vec![
                json!({"name":"valueSet","resource":vs}),
                p("system", "valueUri", CS),
                p("code", "valueCode", "a"),
                p("force-system-version", "valueUri", format!("{CS}|2.0.0")),
            ],
        ),
        "VALUESET_STORED_EXPANSION_VERSION",
        "(force-system-version)",
    );
    // with no version recorded, a version asked for cannot be had
    let mut unrecorded = expansion(json!([]));
    fn strip(list: &mut Value) {
        for c in list.as_array_mut().into_iter().flatten() {
            c.as_object_mut().unwrap().remove("version");
            strip(&mut c["contains"]);
        }
    }
    strip(&mut unrecorded["contains"]);
    refused(
        expand(
            value_set(unrecorded),
            vec![p("force-system-version", "valueUri", format!("{CS}|1.0.0"))],
        ),
        "VALUESET_STORED_EXPANSION_VERSION",
        "made with version (none recorded)",
    );
    // a rule about a code system it has nothing from does not apply (stored-expansion.js
    // usesSystem)
    assert!(
        expand(
            value_set(expansion(used())),
            vec![p(
                "force-system-version",
                "valueUri",
                "http://snomed.info/sct|http://snomed.info/sct/900000000000207008/version/20250201"
            )]
        )
        .is_ok()
    );
}

#[test]
fn properties_and_supplements_must_be_ones_it_has() {
    let mut declared = expansion(used());
    declared["property"] =
        json!([{"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive"}]);
    let answer = expand(
        value_set(declared.clone()),
        vec![p("property", "valueString", "inactive")],
    )
    .unwrap();
    // (a declaration no returned code uses is not repeated)
    assert!(answer["expansion"]["property"].is_null());
    assert!(
        expand(
            value_set(declared.clone()),
            vec![p(
                "property",
                "valueString",
                "http://hl7.org/fhir/concept-properties#inactive"
            )]
        )
        .is_ok()
    );
    refused(
        expand(
            value_set(expansion(used())),
            vec![p("property", "valueString", "inactive")],
        ),
        "VALUESET_STORED_EXPANSION_MISSING",
        "with no property 'inactive'",
    );
    refused(
        expand(value_set(declared), vec![p("property", "valueString", "*")]),
        "VALUESET_STORED_EXPANSION_MISSING",
        "with no property '*'",
    );
    let supplement = "urn:test:se-supplement";
    refused(
        expand(
            value_set(expansion(used())),
            vec![p("useSupplement", "valueCanonical", supplement)],
        ),
        "VALUESET_STORED_EXPANSION_MISSING",
        &format!("with no supplement '{supplement}'"),
    );
    let mut with = used().as_array().unwrap().clone();
    with.push(p(
        "used-supplement",
        "valueUri",
        format!("{supplement}|1.0.0"),
    ));
    let mut vs = value_set(expansion(Value::Array(with)));
    assert!(expand(vs.clone(), vec![]).is_ok());
    // (one the value set requires counts as asked for)
    let other = json!({"resourceType":"CodeSystem","url":"urn:test:other","version":"1",
        "status":"active","content":"supplement","supplements":CS,
        "concept":[{"code":"a","designation":[{"language":"de","value":"Alpha (de)"}]}]});
    vs["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/valueset-supplement","valueCanonical":"urn:test:other"}]);
    refused(
        call(
            vec![code_system(), other],
            "expand",
            vec![json!({"name":"valueSet","resource":vs})],
        ),
        "VALUESET_STORED_EXPANSION_MISSING",
        "with no supplement 'urn:test:other'",
    );
}

#[test]
fn a_compose_is_expanded_unless_a_code_system_it_names_is_not_available() {
    let mut made = used().as_array().unwrap().clone();
    made.push(p("activeOnly", "valueBoolean", true));
    let mut available = value_set(expansion(Value::Array(made.clone())));
    available["compose"] = json!({"include":[{"system":CS}]});
    // (the compose: all of the code system, b and d among them)
    let answer = call(
        vec![code_system()],
        "expand",
        vec![json!({"name":"valueSet","resource":available})],
    )
    .unwrap();
    assert_eq!(tree(&answer), ["a", "b", "c", ".c1", "d"]);
    let mut unavailable = value_set(expansion(used()));
    unavailable["compose"] = json!({"include":[{"system":"urn:test:absent"}]});
    let answer = expand(
        unavailable.clone(),
        vec![p("activeOnly", "valueBoolean", true)],
    )
    .unwrap();
    assert_eq!(tree(&answer), ["a", "c", ".c1"]);
    // and then only when it was made the way the request asks
    let mut mismatched = value_set(expansion(Value::Array(made)));
    mismatched["compose"] = unavailable["compose"].clone();
    refused(
        expand(mismatched, vec![]),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        "activeOnly = 'true'",
    );
}

#[test]
fn an_imported_stored_expansion_follows_the_same_rules() {
    let importing = json!({"resourceType":"ValueSet","url":"urn:test:importing","status":"active",
        "compose":{"include":[{"valueSet":[VS]}]}});
    let run = |stored: Value, extra: Vec<Value>| {
        let mut parameter = vec![json!({"name":"url","valueUri":"urn:test:importing"})];
        parameter.extend(extra);
        call(vec![importing.clone(), stored], "expand", parameter)
    };
    let answer = run(
        value_set(expansion(used())),
        vec![p("activeOnly", "valueBoolean", true)],
    )
    .unwrap();
    assert_eq!(tree(&answer), ["a", "c", "c1"]);
    // Installed ValueSets with both compose and expansion store their rows separately.
    // With CS unavailable the imported set must fall back to those rows, including
    // nested codes, and still reject a genuinely partial expansion.
    let mut fallback = value_set(expansion(used()));
    fallback["compose"] = json!({"include":[{"system":CS}]});
    let direct = call(
        vec![fallback.clone()],
        "expand",
        vec![p("url", "valueUri", VS)],
    )
    .unwrap();
    assert_eq!(tree(&direct), ["a", "b", "c", ".c1"]);
    let restored = run(
        fallback.clone(),
        vec![p("activeOnly", "valueBoolean", true)],
    )
    .unwrap();
    assert_eq!(
        restored["expansion"]["contains"],
        answer["expansion"]["contains"]
    );
    assert_eq!(restored["expansion"]["contains"][0]["display"], "Alpha");
    fallback["expansion"]["total"] = 10.into();
    refused(
        run(fallback, vec![]),
        "VALUESET_STORED_EXPANSION_PARTIAL",
        "(4 of 10 codes)",
    );
    // (its codes keep the versions they state)
    assert_eq!(answer["expansion"]["contains"][0]["version"], "1.0.0");
    refused(
        run(
            value_set(expansion(used())),
            vec![p("displayLanguage", "valueCode", "de")],
        ),
        "VALUESET_STORED_EXPANSION_PARAMETER",
        &format!("The value set {VS}|1.0.0 has a stored expansion made with displayLanguage"),
    );
    let mut page = expansion(used());
    page["total"] = 10.into();
    refused(
        run(value_set(page), vec![]),
        "VALUESET_STORED_EXPANSION_PARTIAL",
        "(4 of 10 codes)",
    );
}

#[test]
fn exclude_not_for_ui_leaves_out_abstract_codes_however_included() {
    let run = |include: Value| {
        let vs = json!({"resourceType":"ValueSet","url":"urn:test:ui","status":"active",
            "compose":{"include":[include]}});
        let answer = call(
            vec![code_system(), vs],
            "expand",
            vec![
                json!({"name":"url","valueUri":"urn:test:ui"}),
                p("excludeNotForUI", "valueBoolean", true),
                p("excludeNested", "valueBoolean", true),
            ],
        )
        .unwrap();
        (tree(&answer), answer["expansion"]["total"].clone())
    };
    // a whole code system, listed codes, a filter
    assert_eq!(
        run(json!({"system":CS})),
        (
            vec!["a".into(), "b".into(), "c1".into(), "d".into()],
            json!(4)
        )
    );
    assert_eq!(
        run(json!({"system":CS,"concept":[{"code":"a"},{"code":"c"}]})),
        (vec!["a".to_owned()], json!(1))
    );
    assert_eq!(
        run(json!({"system":CS,"filter":[{"property":"concept","op":"is-a","value":"c"}]})),
        (vec!["c1".to_owned()], json!(1))
    );
}
