//! Task 225, as FHIRsmith answers: a resource with a modifier extension the server does not
//! understand is refused where it is used (tx/library/extensions.js
//! `checkNoModifiersAnywhere`); `$subsumes` on a code system whose hierarchy is not is-a is
//! refused (FHIRsmith main subsumes.js, 66b25c2e); a media type is read by the grammar of
//! RFC 9110 (cs-mimetypes.js `#parseMimeType`, 66b25c2e); two different versions from one
//! kind of version rule are refused (worker.js `determineVersionBase`).
use fhirsmith_next::{Catalog, TxError, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const MODIFIER: &str = "urn:test:unknown-modifier";

fn code_system() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:m","version":"1.0.0","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[{"code":"prop","type":"code"}],
        "concept":[
            {"code":"A","display":"Concept A","designation":[{"language":"de","value":"Konzept A"}],
                "property":[{"code":"prop","valueCode":"x"}],
                "concept":[{"code":"A1","display":"Concept A1"}]},
            {"code":"B","display":"Concept B"}]})
}

fn value_set() -> Value {
    json!({"resourceType":"ValueSet","url":"urn:test:vs","version":"1.0.0","status":"active",
        "compose":{"include":[{"system":"urn:test:m"}]}})
}

/// `value` with a modifier extension at the JSON pointer `at`.
fn with_modifier(mut value: Value, at: &str) -> Value {
    value.pointer_mut(at).unwrap()["modifierExtension"] =
        json!([{"url": MODIFIER, "valueString": "changes the meaning"}]);
    value
}

fn tx(resource: Value) -> Value {
    json!({"name":"tx-resource","resource":resource})
}

fn run(kind: &str, operation: &str, parameter: Vec<Value>) -> Result<Value, TxError> {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), kind, operation, &p)
}

/// (status, message id, expression, message) of a refusal.
fn refusal(error: TxError) -> (u16, String, Value, String) {
    let outcome = error.outcome();
    let issue = &outcome["issue"][0];
    (
        error.status,
        issue["extension"][0]["valueString"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        issue["expression"].clone(),
        error.message,
    )
}

fn lookup(cs: Value, extra: Vec<Value>) -> Result<Value, TxError> {
    let mut parameter = vec![
        json!({"name":"system","valueUri":"urn:test:m"}),
        json!({"name":"code","valueCode":"A"}),
        tx(cs),
    ];
    parameter.extend(extra);
    run("CodeSystem", "lookup", parameter)
}

#[test]
fn a_code_system_with_an_unknown_modifier_extension_anywhere_is_refused_where_it_is_used() {
    assert!(lookup(code_system(), vec![]).is_ok());
    // a concept other than the one asked about, nested, on a property value
    for (at, path) in [
        ("", "CodeSystem"),
        ("/concept/1", "CodeSystem.concept[1]"),
        ("/concept/0/concept/0", "CodeSystem.concept[0].concept[0]"),
        ("/concept/0/property/0", "CodeSystem.concept[0].property[0]"),
        ("/property/0", "CodeSystem.property[0]"),
    ] {
        let (status, id, expression, message) =
            refusal(lookup(with_modifier(code_system(), at), vec![]).unwrap_err());
        assert_eq!(
            (status, id.as_str(), expression),
            (422, "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN", json!([path])),
            "{at}"
        );
        assert_eq!(
            message,
            format!(
                "The code system urn:test:m|1.0.0 can't be processed: {path} has a modifier extension that isn't understood ({MODIFIER})"
            )
        );
    }
    // a value set that includes it
    let expanded = run(
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":value_set()}),
            tx(with_modifier(code_system(), "/concept/1")),
        ],
    )
    .unwrap_err();
    assert_eq!(refusal(expanded).1, "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN");
}

#[test]
fn packed_upload_reports_the_first_modifier_in_document_order() {
    let mut cs = code_system();
    cs["concept"][0]["concept"][0]["designation"] = json!(
        (0..=10)
            .map(|i| json!({"value": format!("Name {i}")}))
            .collect::<Vec<_>>()
    );
    let cs = with_modifier(
        with_modifier(cs, "/concept/1"),
        "/concept/0/concept/0/designation/10",
    );
    let (status, id, path, _) = refusal(lookup(cs, vec![]).unwrap_err());
    assert_eq!(status, 422);
    assert_eq!(id, "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN");
    assert_eq!(
        path,
        json!(["CodeSystem.concept[0].concept[0].designation[10]"])
    );
}

#[test]
fn a_code_system_the_request_does_not_use_is_not_checked() {
    let other = with_modifier(
        json!({"resourceType":"CodeSystem","url":"urn:test:other","version":"1","status":"active",
            "content":"complete","concept":[{"code":"z"}]}),
        "",
    );
    assert!(lookup(code_system(), vec![tx(other)]).is_ok());
}

#[test]
fn a_supplement_in_use_with_an_unknown_modifier_extension_is_refused() {
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:m-sup","version":"1.0.0",
        "status":"active","content":"supplement","supplements":"urn:test:m",
        "concept":[{"code":"A","designation":[{"language":"fr","value":"Concept A (fr)"}]}]});
    let use_it = json!({"name":"useSupplement","valueCanonical":"urn:test:m-sup"});
    assert!(lookup(code_system(), vec![tx(supplement.clone()), use_it.clone()]).is_ok());
    let (status, id, expression, _) = refusal(
        lookup(
            code_system(),
            vec![
                tx(with_modifier(supplement, "/concept/0/designation/0")),
                use_it,
            ],
        )
        .unwrap_err(),
    );
    assert_eq!(
        (status, id.as_str(), expression),
        (
            422,
            "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN",
            json!(["CodeSystem.concept[0].designation[0]"])
        )
    );
}

#[test]
fn a_value_set_with_an_unknown_modifier_extension_anywhere_is_refused() {
    let mut listed = value_set();
    listed["compose"]["include"][0]["concept"] =
        json!([{"code":"A","designation":[{"value":"a"}]},{"code":"B"}]);
    listed["compose"]["exclude"] = json!([{"system":"urn:test:m","concept":[{"code":"A1"}]}]);
    for (at, path) in [
        ("", "ValueSet"),
        ("/compose", "ValueSet.compose"),
        (
            "/compose/include/0/concept/0/designation/0",
            "ValueSet.compose.include[0].concept[0].designation[0]",
        ),
        ("/compose/exclude/0", "ValueSet.compose.exclude[0]"),
    ] {
        for operation in ["expand", "validate-code"] {
            let mut parameter = vec![
                json!({"name":"valueSet","resource":with_modifier(listed.clone(), at)}),
                tx(code_system()),
            ];
            if operation == "validate-code" {
                // (not the code the modifier extension is on)
                parameter.push(json!({"name":"system","valueUri":"urn:test:m"}));
                parameter.push(json!({"name":"code","valueCode":"B"}));
            }
            let (status, id, expression, message) =
                refusal(run("ValueSet", operation, parameter).unwrap_err());
            assert_eq!(
                (status, id.as_str(), expression),
                (422, "VALUESET_MODIFIER_EXTENSION_UNKNOWN", json!([path])),
                "{operation} {at}"
            );
            assert!(
                message.starts_with("The value set urn:test:vs|1.0.0 can't be processed: "),
                "{message}"
            );
        }
    }
}

#[test]
fn a_concept_map_is_refused_for_an_unknown_modifier_extension_but_not_the_r4_equivalence() {
    let map = json!({"resourceType":"ConceptMap","url":"urn:test:cm","version":"1","status":"active",
        "group":[{"source":"urn:test:m","target":"urn:test:m","element":[{"code":"A1","target":[
            {"code":"B","relationship":"equivalent","dependsOn":[{"attribute":"urn:a","valueCode":"x"}]}]}]},
            {"source":"urn:test:other","target":"urn:test:m","element":[{"code":"z","target":[
            {"code":"B","relationship":"equivalent"}]}]}]});
    let translate = |map: Value| {
        run(
            "ConceptMap",
            "translate",
            vec![
                json!({"name":"url","valueUri":"urn:test:cm"}),
                json!({"name":"sourceSystem","valueUri":"urn:test:m"}),
                json!({"name":"sourceCode","valueCode":"A1"}),
                tx(map),
                tx(code_system()),
            ],
        )
    };
    assert!(translate(map.clone()).is_ok());
    // in a group the translation does not read, too
    for (at, path) in [
        (
            "/group/0/element/0/target/0/dependsOn/0",
            "ConceptMap.group[0].element[0].target[0].dependsOn[0]",
        ),
        ("/group/1", "ConceptMap.group[1]"),
    ] {
        let (status, id, expression, _) =
            refusal(translate(with_modifier(map.clone(), at)).unwrap_err());
        assert_eq!(
            (status, id.as_str(), expression),
            (422, "CONCEPTMAP_MODIFIER_EXTENSION_UNKNOWN", json!([path])),
            "{at}"
        );
    }
    let mut converted = map;
    converted["group"][0]["element"][0]["target"][0]["modifierExtension"] = json!([{
        "url":"http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence",
        "valueCode":"equal"}]);
    assert!(translate(converted).is_ok());
}

fn subsumes(meaning: Option<&str>) -> Result<Value, TxError> {
    let mut cs = code_system();
    match meaning {
        Some(meaning) => cs["hierarchyMeaning"] = meaning.into(),
        None => {
            cs.as_object_mut().unwrap().remove("hierarchyMeaning");
        }
    }
    run(
        "CodeSystem",
        "subsumes",
        vec![
            json!({"name":"system","valueUri":"urn:test:m"}),
            json!({"name":"codeA","valueCode":"A"}),
            json!({"name":"codeB","valueCode":"A1"}),
            tx(cs),
        ],
    )
}

#[test]
fn subsumption_is_tested_only_in_an_is_a_hierarchy() {
    for meaning in [None, Some("is-a")] {
        let answer = subsumes(meaning).unwrap();
        assert_eq!(
            answer["parameter"][0]["valueCode"], "subsumes",
            "{meaning:?}"
        );
    }
    for meaning in ["part-of", "grouped-by", "classified-with"] {
        let (status, id, _, message) = refusal(subsumes(Some(meaning)).unwrap_err());
        assert_eq!(
            (status, id.as_str()),
            (422, "SUBSUMPTION_CS_HIERARCHY_MEANING")
        );
        assert_eq!(
            message,
            format!(
                "The CodeSystem 'urn:test:m|1.0.0' has hierarchyMeaning = {meaning}, so its hierarchy does not describe subsumption, and subsumption cannot be tested"
            )
        );
    }
}

fn validate_media_type(code: &str) -> Value {
    run(
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:ietf:bcp:13"}),
            json!({"name":"code","valueCode":code}),
        ],
    )
    .unwrap()
}

fn param<'a>(answer: &'a Value, name: &str) -> Option<&'a Value> {
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
}

#[test]
fn a_media_type_is_read_by_the_rfc_9110_grammar() {
    for (code, at) in [
        ("text/plain; =v", 13),
        ("text/plain; foo", 15),
        ("text/plain; foo=\"a", 18),
        ("application/fhir+json; profile=http://example.org/X", 36),
        ("text /plain", 5),
        ("text/plain ", 11),
        (" text/plain", 1),
        ("text/plain; a = b", 14),
    ] {
        let answer = validate_media_type(code);
        assert_eq!(
            param(&answer, "result").unwrap()["valueBoolean"],
            false,
            "{code}"
        );
        let issues = param(&answer, "issues").unwrap()["resource"]["issue"]
            .as_array()
            .unwrap()
            .clone();
        let reason = format!(
            "The code '{code}' isn't a valid media type (RFC 9110 section 8.3.1): the error is at character {at}"
        );
        assert!(
            issues
                .iter()
                .any(|i| i["severity"] == "information" && i["details"]["text"] == reason.as_str()),
            "{code}: {issues:?}"
        );
    }
    // a `;` in a quoted value is part of it; the parameters are sorted; an empty one dropped
    let quoted = validate_media_type("text/plain; z=\"a;b=c\"; a=1;");
    assert_eq!(param(&quoted, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&quoted, "normalized-code").unwrap()["valueCode"],
        "text/plain; a=1; z=\"a;b=c\""
    );
    let escaped = validate_media_type("text/plain; note=\"say \\\"hi\\\"\"");
    assert_eq!(param(&escaped, "result").unwrap()["valueBoolean"], true);
}

#[test]
fn two_different_versions_from_one_kind_of_rule_are_refused_by_every_operation() {
    let two = |name: &str| {
        vec![
            json!({"name":name,"valueCanonical":"urn:test:m|1.0.0"}),
            json!({"name":name,"valueCanonical":"urn:test:m|2.0.0"}),
        ]
    };
    let ask = |operation: &str, mut parameter: Vec<Value>| {
        parameter.push(tx(code_system()));
        let kind = if operation == "expand" {
            "ValueSet"
        } else {
            "CodeSystem"
        };
        refusal(run(kind, operation, parameter).unwrap_err())
    };
    let code = |extra: Vec<Value>| {
        let mut p = vec![
            json!({"name":"system","valueUri":"urn:test:m"}),
            json!({"name":"code","valueCode":"A"}),
        ];
        p.extend(extra);
        p
    };
    for (name, id) in [
        ("system-version", "SYSTEM_VERSION_MULTIPLE_DEFAULT"),
        ("force-system-version", "SYSTEM_VERSION_MULTIPLE_OVERRIDE"),
    ] {
        let mut expand = vec![json!({"name":"valueSet","resource":value_set()})];
        expand.extend(two(name));
        let mut subsumes = vec![
            json!({"name":"system","valueUri":"urn:test:m"}),
            json!({"name":"codeA","valueCode":"A"}),
            json!({"name":"codeB","valueCode":"A1"}),
        ];
        subsumes.extend(two(name));
        for (operation, parameter) in [
            ("expand", expand),
            ("lookup", code(two(name))),
            ("validate-code", {
                let mut p = code(two(name));
                p[0] = json!({"name":"url","valueUri":"urn:test:m"});
                p
            }),
            ("subsumes", subsumes),
        ] {
            let (status, found, _, message) = ask(operation, parameter);
            assert_eq!((status, found.as_str()), (400, id), "{operation} {name}");
            assert!(
                message.ends_with("urn:test:m: '1.0.0', '2.0.0'"),
                "{message}"
            );
        }
    }
    // two defaults where the version is stated decide nothing
    let mut stated = code(two("system-version"));
    stated.push(json!({"name":"version","valueString":"1.0.0"}));
    stated.push(tx(code_system()));
    assert!(run("CodeSystem", "lookup", stated).is_ok());
}
