//! Codes in another case on a code system that is not case sensitive, wrong displays of a
//! concept with no display, and the properties supplements give in `$lookup`, as upstream
//! FHIRsmith answers them (validate.js noteValueSetNormalForm and checkDisplays, cs-cs.js
//! _handleConceptFilter, lookup.js supplementProperties).
use super::*;
use crate::Catalog;
use std::sync::Arc;

fn run(resources: Vec<Value>, kind: &str, op: &str, params: Vec<Value>) -> Tx<Value> {
    let cat = Arc::new(Catalog::load(vec![], resources)?);
    let params = parameters(params);
    execute(&cat.view(vec![], &params), kind, op, &params)
}

/// The issues of a result: message id, severity, text.
fn issues(r: &Value) -> Vec<(String, String, String)> {
    let Some(outcome) = list(r, "parameter")
        .iter()
        .find(|p| p["name"] == "issues")
        .map(|p| &p["resource"])
    else {
        return vec![];
    };
    list(outcome, "issue")
        .iter()
        .map(|i| {
            let id = list(i, "extension")
                .iter()
                .find_map(|e| e["valueString"].as_str())
                .unwrap_or_default();
            (
                id.to_owned(),
                i["severity"].as_str().unwrap_or_default().to_owned(),
                i["details"]["text"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn codes(r: &Value) -> Vec<&str> {
    list(&r["expansion"], "contains")
        .iter()
        .map(|v| v["code"].as_str().unwrap())
        .collect()
}

const CI: &str = "urn:test:ci";

fn insensitive() -> Value {
    json!({"resourceType":"CodeSystem","url":CI,"version":"1","content":"complete",
        "caseSensitive":false,"concept":[
            {"code":"Alpha","display":"Alpha","concept":[{"code":"Beta","display":"Beta"}]},
            {"code":"Gamma","display":"Gamma"}]})
}

fn value_set(url: &str, include: Value) -> Value {
    json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active",
        "compose":{"include":[include]}})
}

fn validate(resources: &[Value], url: &str, system: &str, code: &str) -> Value {
    run(
        resources.to_vec(),
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", url),
            part(
                "coding",
                "valueCoding",
                json!({"system":system,"code":code}),
            ),
        ],
    )
    .unwrap()
}

/// A code in another case is a member through a listed concept or a filter, as through the
/// whole code system, and is reported in the code system's case.
#[test]
fn a_code_in_another_case_is_normalized_through_a_list_or_a_filter() {
    let mut sensitive = insensitive();
    sensitive["url"] = json!("urn:test:cs");
    sensitive["caseSensitive"] = json!(true);
    let resources = [
        insensitive(),
        sensitive,
        value_set(
            "urn:vs:list",
            json!({"system":CI,"concept":[{"code":"Alpha"},{"code":"Beta"}]}),
        ),
        value_set(
            "urn:vs:isa",
            json!({"system":CI,"filter":[{"property":"concept","op":"is-a","value":"Alpha"}]}),
        ),
        value_set(
            "urn:vs:cs-list",
            json!({"system":"urn:test:cs","concept":[{"code":"Alpha"}]}),
        ),
    ];
    for (url, code, normal) in [
        ("urn:vs:list", "alpha", "Alpha"),
        ("urn:vs:list", "BETA", "Beta"),
        ("urn:vs:isa", "beta", "Beta"),
    ] {
        let r = validate(&resources, url, CI, code);
        assert_eq!(arg(&r, "result"), Some(&json!(true)), "{url} {code}");
        assert_eq!(
            arg(&r, "normalized-code"),
            Some(&json!(normal)),
            "{url} {code}"
        );
        let found = issues(&r);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "CODE_CASE_DIFFERENCE");
        assert_eq!(found[0].1, "information");
        assert_eq!(
            found[0].2,
            format!(
                "The code '{code}' differs from the correct code '{normal}' by case. Although the code system '{CI}|1' is case insensitive, implementers are strongly encouraged to use the correct case anyway"
            )
        );
    }
    // in the code system's own case: nothing to report
    let r = validate(&resources, "urn:vs:list", CI, "Alpha");
    assert_eq!(arg(&r, "normalized-code"), None);
    assert!(issues(&r).is_empty());
    // a code system that is case sensitive: not a code
    let r = validate(&resources, "urn:vs:cs-list", "urn:test:cs", "alpha");
    assert_eq!(arg(&r, "result"), Some(&json!(false)));
    assert_eq!(arg(&r, "normalized-code"), None);
}

/// `in` and `not-in` name codes in any case on a code system that is not case sensitive;
/// `not-in` leaves out only the codes it names, not their descendants.
#[test]
fn in_and_not_in_filters_name_codes_in_any_case() {
    let filtered = |op: &str, value: &str| {
        value_set(
            &format!("urn:vs:{op}"),
            json!({"system":CI,"filter":[{"property":"concept","op":op,"value":value}]}),
        )
    };
    let resources = [
        insensitive(),
        filtered("in", "alpha, gamma"),
        filtered("not-in", "alpha"),
    ];
    let expand = |url: &str| {
        run(
            resources.to_vec(),
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", url)],
        )
        .unwrap()
    };
    assert_eq!(codes(&expand("urn:vs:in")), ["Alpha", "Gamma"]);
    assert_eq!(codes(&expand("urn:vs:not-in")), ["Beta", "Gamma"]);
    let member = |url: &str, code: &str| {
        arg(&validate(&resources, url, CI, code), "result") == Some(&json!(true))
    };
    assert!(member("urn:vs:in", "Alpha"));
    assert!(member("urn:vs:in", "GAMMA"));
    assert!(!member("urn:vs:in", "Beta"));
    assert!(!member("urn:vs:not-in", "Alpha"));
    assert!(!member("urn:vs:not-in", "ALPHA"));
    assert!(member("urn:vs:not-in", "Beta"));
}

fn no_display() -> Value {
    let synonym = |value: &str| json!({"language":"de","use":{"system":"http://snomed.info/sct","code":"900000000000013009"},"value":value});
    json!({"resourceType":"CodeSystem","url":"urn:test:nd","version":"1","content":"complete",
        "caseSensitive":true,"concept":[
            {"code":"syn","designation":[synonym("Deutsches Synonym")]},
            {"code":"syn2","designation":[synonym("Synonym eins"),synonym("Synonym zwei")]},
            {"code":"only","designation":[{"use":{
                "system":"http://terminology.hl7.org/CodeSystem/designation-usage","code":"display"},
                "value":"Only alt"}]},
            {"code":"ok","display":"Has a display"},
            {"code":"empty"}]})
}

fn check_display(code: &str, display: &str, lenient: bool) -> Value {
    check_display_in(code, display, lenient, None)
}

fn check_display_in(code: &str, display: &str, lenient: bool, language: Option<&str>) -> Value {
    let mut params = vec![
        part("url", "valueUri", "urn:test:nd"),
        part("code", "valueCode", code),
        part("display", "valueString", display),
    ];
    if let Some(language) = language {
        params.push(part("displayLanguage", "valueCode", language));
    }
    if lenient {
        params.push(part("lenient-display-validation", "valueBoolean", true));
    }
    run(vec![no_display()], "CodeSystem", "validate-code", params).unwrap()
}

/// A wrong display of a concept with no display but other designations: there is no known
/// display (NO_KNOWN_DISPLAY), the designations are listed, and it is an error.
#[test]
fn a_wrong_display_of_a_concept_with_no_display_lists_its_designations() {
    for (code, listed) in [
        ("syn", "the designation 'Deutsches Synonym' (de)"),
        (
            "syn2",
            "2 designations: 'Synonym eins' (de) or 'Synonym zwei' (de)",
        ),
    ] {
        let r = check_display(code, "Wrong", false);
        assert_eq!(arg(&r, "result"), Some(&json!(false)), "{code}");
        let text = format!(
            "Wrong Display Name 'Wrong' for urn:test:nd#{code}. There is no known display for this code (for the language(s) '--'), only {listed}"
        );
        assert_eq!(
            issues(&r),
            [(
                "NO_KNOWN_DISPLAY".to_owned(),
                "error".to_owned(),
                text.clone()
            )]
        );
        assert_eq!(arg(&r, "message"), Some(&json!(text)));
    }
    // one of its designations is a right display
    let r = check_display("syn", "Deutsches Synonym", false);
    assert_eq!(arg(&r, "result"), Some(&json!(true)));
    // lenient display validation: a warning
    let r = check_display("syn", "Wrong", true);
    assert_eq!(issues(&r)[0].1, "warning");
    // a designation-usage#display designation is a display
    let r = check_display("only", "Wrong", false);
    assert_eq!(
        issues(&r),
        [(
            "Display_Name_for__should_be_one_of__instead_of".to_owned(),
            "error".to_owned(),
            "Wrong Display Name 'Wrong' for urn:test:nd#only. Valid display is 'Only alt' (for the language(s) '--')".to_owned()
        )]
    );
}

/// `$lookup` of a code system that is not a CodeSystem resource (BCP 47 here) lists the
/// properties a supplement in use gives the code: asked for by code, or when no property is
/// asked for, not when only others are.
#[test]
fn lookup_lists_supplement_properties_whatever_the_provider() {
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:lang-supplement",
        "version":"1","status":"active","content":"supplement",
        "supplements":crate::procedural::LANG,
        "property":[{"code":"localNote","type":"string"}],
        "concept":[{"code":"en","property":[{"code":"localNote","valueString":"A note"}]}]});
    let lookup = |property: Option<&str>| {
        let mut params = vec![
            part("system", "valueUri", crate::procedural::LANG),
            part("code", "valueCode", "en"),
            part(
                "useSupplement",
                "valueCanonical",
                "urn:test:lang-supplement|1",
            ),
        ];
        if let Some(property) = property {
            params.push(part("property", "valueString", property));
        }
        let r = run(vec![supplement.clone()], "CodeSystem", "lookup", params).unwrap();
        list(&r, "parameter")
            .iter()
            .filter(|p| p["name"] == "property")
            .filter(|p| list(p, "part")[0]["valueCode"] == "localNote")
            .map(|p| list(p, "part")[1]["valueString"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(lookup(Some("localNote")), [json!("A note")]);
    assert_eq!(lookup(None), [json!("A note")]);
    assert!(lookup(Some("language")).is_empty());
}

/// The same for an edition (LOINC): its own properties are listed only by their codes, the
/// supplement's also for `property` (lookup.js supplementProperties after the provider's
/// extendLookup).
#[test]
#[ignore = "requires the pinned LOINC edition file"]
fn lookup_of_an_edition_lists_supplement_properties() {
    let dir = crate::edition::test_fixtures_dir();
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:loinc-supplement",
        "version":"1","status":"active","content":"supplement","supplements":"http://loinc.org",
        "property":[{"code":"localNote","type":"string"}],
        "concept":[{"code":"72287-6","property":[{"code":"localNote","valueString":"A note"}]}]});
    let cat =
        Arc::new(Catalog::load(vec![dir.join("loinc-2.83-ko.db")], vec![supplement]).unwrap());
    let lookup = |properties: &[&str]| {
        let mut params = vec![
            part("system", "valueUri", "http://loinc.org"),
            part("code", "valueCode", "72287-6"),
            part(
                "useSupplement",
                "valueCanonical",
                "urn:test:loinc-supplement|1",
            ),
        ];
        for p in properties {
            params.push(part("property", "valueString", *p));
        }
        let params = parameters(params);
        let r = execute(&cat.view(vec![], &params), "CodeSystem", "lookup", &params).unwrap();
        list(&r, "parameter")
            .iter()
            .filter(|p| p["name"] == "property")
            .map(|p| list(p, "part")[0]["valueCode"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let note = |properties: &[&str]| lookup(properties).contains(&"localNote".to_owned());
    assert!(note(&[]));
    assert!(note(&["localNote"]));
    assert!(note(&["property"]));
    assert!(note(&["*"]));
    assert!(!note(&["COMPONENT"]));
    assert_eq!(lookup(&["COMPONENT"]), ["COMPONENT"]);
}

/// A concept with no display and no designation has no display to check one against; a
/// concept with no display of its own is not displayed in another language by a designation
/// in its language (validate.js checkDisplays, designations.js hasDisplay).
#[test]
fn displays_of_a_concept_with_no_display() {
    let r = check_display("empty", "Anything", false);
    assert_eq!(arg(&r, "result"), Some(&json!(true)));
    assert!(issues(&r).is_empty(), "{:?}", issues(&r));
    let r = check_display_in("syn", "Deutsches Synonym", false, Some("fr"));
    assert_eq!(arg(&r, "result"), Some(&json!(false)));
    assert_eq!(
        issues(&r),
        [(
            "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR".to_owned(),
            "error".to_owned(),
            "Wrong Display Name 'Deutsches Synonym' for urn:test:nd#syn. There are no valid display names found for language(s) 'fr'. Default display is 'Deutsches Synonym'".to_owned()
        )]
    );
    // in its own language it is one
    let r = check_display_in("syn", "Deutsches Synonym", false, Some("de"));
    assert_eq!(arg(&r, "result"), Some(&json!(true)));
}
