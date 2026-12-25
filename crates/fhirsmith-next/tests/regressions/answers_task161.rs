//! Answers of FHIRsmith 5ae37b26 that task 161 matched: an empty Accept-Language entry named
//! in a display message, ISO 3166's user-assigned codes under a text filter, UCUM annotations
//! one after another, and a value set's stored expansion (now made again from its rows, as
//! FHIRsmith f4c3ea86 does).
use crate::common::fhir::{codes, empty_catalog as catalog, param, run};
use fhirsmith_next::engine::execute;
use serde_json::{Value, json};

/// FHIRsmith reads an empty Accept-Language entry as a language with no code (library/
/// languages.js fromAcceptLanguage) and names it in the display message as ''
/// (Languages.asString): `de,,fr` is 'de, , fr', `de,` is 'de, '.
#[test]
fn an_empty_language_entry_is_named_in_the_display_message() {
    let catalog = catalog();
    let cs = json!({"resourceType":"CodeSystem","url":"urn:test:t161-lang","version":"1",
        "status":"active","content":"complete","language":"en",
        "concept":[{"code":"a","display":"Alpha"}]});
    for (header, named) in [
        ("de,,fr", "de, , fr"),
        ("de,", "de, "),
        (",de", ", de"),
        ("de;q=0.8,,fr", ", fr, de; q=0.8"),
        ("de,fr", "de, fr"),
    ] {
        let answer = run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"tx-resource","resource":cs}),
                json!({"name":"system","valueUri":"urn:test:t161-lang"}),
                json!({"name":"code","valueCode":"a"}),
                json!({"name":"display","valueString":"x"}),
                json!({"name":"__Accept-Language","valueCode":header}),
            ],
        );
        let message = param(&answer, "message").unwrap()["valueString"]
            .as_str()
            .unwrap();
        assert!(
            message.contains(&format!("language(s) '{named}'")),
            "{header}: {message}"
        );
    }
}

/// cs-country.js searchFilter: a user-assigned code's placeholder display ('User-assigned')
/// is not searched; the code is.
#[test]
fn iso_3166_user_assigned_codes_are_found_by_code_only() {
    let catalog = catalog();
    let expand = |filter: &str| {
        codes(&run(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[{"system":"urn:iso:std:iso:3166"}]}}}),
                json!({"name":"filter","valueString":filter}),
                json!({"name":"count","valueInteger":60}),
            ],
        ))
    };
    assert_eq!(expand("us"), ["US", "USA", "SU"]);
    assert!(expand("user").is_empty());
    assert!(expand("assigned").is_empty());
    assert_eq!(expand("AA"), ["AA"]);
    assert_eq!(expand("QM"), ["QM"]);
}

/// ucum-parsers.js: an annotation can't follow another annotation (`m{a}{b}` is not a unit),
/// but an annotation can follow a component, and `.` can join annotations.
#[test]
fn ucum_annotations_one_after_another_are_refused() {
    let catalog = catalog();
    let validate = |code: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"system","valueUri":"http://unitsofmeasure.org"}),
                json!({"name":"code","valueCode":code}),
            ],
        )
    };
    for (code, at) in [
        ("m{a}{a}", 5),
        ("{a}{b}", 4),
        ("m{a}{a}/s", 5),
        ("kg{x}{y}{z}", 6),
    ] {
        let answer = validate(code);
        assert_eq!(
            param(&answer, "result").unwrap()["valueBoolean"],
            false,
            "{code}"
        );
        let reason = format!(
            "Error processing unit '{code}': An annotation can't follow another annotation at character {at}"
        );
        assert!(answer.to_string().contains(&reason), "{answer}");
    }
    for code in ["m{a}", "m{a}.{b}", "{a}.{b}/s"] {
        let answer = validate(code);
        assert_eq!(
            param(&answer, "result").unwrap()["valueBoolean"],
            true,
            "{code}"
        );
        assert_eq!(param(&answer, "display").unwrap()["valueString"], code);
    }
}

const CS: &str = "http://example.org/cs/t161";

fn stored_value_set(compose: Option<Value>, expansion: Value) -> Value {
    let mut vs = json!({"resourceType":"ValueSet","id":"t161","url":"http://example.org/vs/t161",
        "version":"2","status":"active","publisher":"P","expansion":expansion});
    if let Some(compose) = compose {
        vs["compose"] = compose;
    }
    vs
}

fn stored_expansion() -> Value {
    json!({"identifier":"urn:uuid:11111111-1111-4111-8111-111111111111",
        "timestamp":"2026-01-01T00:00:00Z","total":2,"parameter":[{"name":"p","valueString":"v"}],
        "contains":[{"system":CS,"code":"a","display":"Alpha (stored)"},
            {"system":CS,"code":"b","display":"Beta"}]})
}

/// tx/workers/expand.js expand (useStoredExpansion, handleStored): a value set with an
/// expansion and no compose, or a compose naming a code system that is not available, is
/// expanded from its stored expansion: the expansion is made again, with the parameters it
/// was made with, its codes, and its other elements as an expansion returns them. One that is
/// only a page of a larger expansion is refused.
#[test]
fn a_stored_expansion_is_made_again_from_its_rows() {
    let catalog = catalog();
    let expand = |vs: Value, extra: Vec<Value>| {
        let mut parameter = vec![json!({"name":"valueSet","resource":vs})];
        parameter.extend(extra);
        run(&catalog, "ValueSet", "expand", parameter)
    };
    let made_again = |answer: &Value| {
        let exp = &answer["expansion"];
        assert_ne!(exp["identifier"], stored_expansion()["identifier"]);
        assert_eq!(exp["total"], 2);
        assert_eq!(exp["parameter"], stored_expansion()["parameter"]);
        assert_eq!(exp["contains"], stored_expansion()["contains"]);
    };
    let answer = expand(stored_value_set(None, stored_expansion()), vec![]);
    made_again(&answer);
    assert!(answer.get("id").is_none() && answer.get("publisher").is_none());
    assert_eq!(answer["url"], "http://example.org/vs/t161");
    let with_definition = expand(
        stored_value_set(None, stored_expansion()),
        vec![json!({"name":"includeDefinition","valueBoolean":true})],
    );
    assert_eq!(with_definition["publisher"], "P");
    assert_eq!(codes(&with_definition), ["a", "b"]);
    // one page of a larger expansion is refused
    let mut page = stored_expansion();
    page["total"] = 5.into();
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":stored_value_set(None, page)}]});
    let refused = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_str()),
        (422, "not-supported")
    );
    assert!(
        refused.message.contains("(2 of 5 codes)"),
        "{}",
        refused.message
    );
    // a compose whose code system is not available
    let compose = json!({"include":[{"system":"http://example.org/cs/absent"}]});
    made_again(&expand(
        stored_value_set(Some(compose), stored_expansion()),
        vec![],
    ));
    // a text filter or a page is applied to the stored codes
    let filtered = expand(
        stored_value_set(None, stored_expansion()),
        vec![json!({"name":"filter","valueString":"beta"})],
    );
    assert_eq!(codes(&filtered), ["b"]);
    let paged = expand(
        stored_value_set(None, stored_expansion()),
        vec![json!({"name":"count","valueInteger":1})],
    );
    assert_eq!(codes(&paged), ["a"]);
    assert_eq!(paged["expansion"]["total"], 2);
}

/// A compose whose code systems are all available is expanded, whatever the stored expansion.
#[test]
fn a_compose_that_can_be_expanded_is_expanded() {
    let catalog = catalog();
    let cs = json!({"resourceType":"CodeSystem","url":CS,"version":"1","status":"active",
        "content":"complete","concept":[{"code":"a","display":"Alpha"},
            {"code":"b","display":"Beta"},{"code":"c","display":"Gamma"}]});
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":stored_value_set(
                Some(json!({"include":[{"system":CS}]})), stored_expansion())}),
            json!({"name":"tx-resource","resource":cs}),
        ],
    );
    assert_eq!(codes(&answer), ["a", "b", "c"]);
    assert_eq!(answer["expansion"]["contains"][0]["display"], "Alpha");
}

/// Returned to an R4 client, a stored expansion's R5-only elements are in their cross-version
/// extensions, after the extensions it has (tx/xversion/xv-valueset.js expansionFromR5).
#[test]
fn a_stored_expansion_returned_to_r4_has_its_r5_elements_in_extensions() {
    let catalog = catalog();
    let expansion = json!({"timestamp":"2026-01-01T00:00:00Z","total":1,
        "extension":[{"url":"urn:x","valueString":"kept"}],
        "property":[{"code":"status","uri":"http://hl7.org/fhir/concept-properties#status"}],
        "contains":[{"system":CS,"code":"a","display":"Alpha",
            "property":[{"code":"status","valueCode":"active"}],
            "designation":[{"value":"A","additionalUse":[{"system":"urn:use","code":"u"}]}]}]});
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name":"valueSet","resource":stored_value_set(None, expansion)})],
    );
    let exp = &answer["expansion"];
    assert!(exp.get("property").is_none());
    assert_eq!(
        exp["extension"],
        json!([{"url":"urn:x","valueString":"kept"},
            {"url":"http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property",
             "extension":[{"url":"code","valueCode":"status"},
                {"url":"uri","valueUri":"http://hl7.org/fhir/concept-properties#status"}]}])
    );
    let row = &exp["contains"][0];
    assert!(row.get("property").is_none());
    assert_eq!(
        row["extension"],
        json!([{"url":"http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property",
            "extension":[{"url":"code","valueCode":"status"},{"url":"value","valueCode":"active"}]}])
    );
    assert_eq!(
        row["designation"][0],
        json!({"value":"A","extension":[{"url":"http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.concept.designation.additionalUse",
            "valueCoding":{"system":"urn:use","code":"u"}}]})
    );
}
