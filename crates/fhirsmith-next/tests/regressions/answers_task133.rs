//! Answers that differed from FHIRsmith (task133-merge/js: sqlite-v2 with upstream efac7e75) in
//! task 133's probe and task 132's leftovers: a coding version pattern on an installed code
//! system, a code found only in the coding's version on the ValueSet route and in a
//! CodeableConcept, `valueSetVersion` forms, displays differing in whitespace, version rules
//! beside a coding version, a check rule on `$lookup`, an include's own order beside the value
//! sets it names, an abstract code outside the value set, a parameter with two values, ECL `*`,
//! the SNOMED CT display beside a localized one. The edition tests run against the pinned
//! editions with cargo test --test answers_task133 -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::Catalog;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

use crate::common::fhir::{codes, issues, params_named as param, run, try_run as execute_with};

fn names(answer: &Value) -> Vec<&str> {
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect()
}

fn ids(answer: &Value) -> Vec<String> {
    issues(answer).into_iter().map(|(_, id)| id).collect()
}

fn result(answer: &Value) -> bool {
    param(answer, "result")[0]["valueBoolean"] == true
}

fn text(answer: &Value, name: &str) -> String {
    let p = param(answer, name);
    let p = p.first().unwrap_or_else(|| panic!("no {name} in {answer}"));
    p.as_object()
        .unwrap()
        .iter()
        .find(|(k, _)| k.starts_with("value"))
        .map(|(_, v)| v.as_str().unwrap().to_owned())
        .unwrap()
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    json!({"name":name,(kind):value.into()})
}

fn value_set(url: &str, include: Value) -> Value {
    json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active",
        "compose":{"include":[include]}})
}

const GENDER: &str = "urn:test:gender";

/// An installed code system at 4.0.1 (no version algorithm) and a value set including it
/// with no version.
fn installed() -> Arc<Catalog> {
    Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":GENDER,"version":"4.0.1","status":"active",
                    "content":"complete","concept":[{"code":"female","display":"Female"},
                    {"code":"male","display":"Male"}]}),
                value_set("urn:test:gender-vs", json!({"system":GENDER})),
            ],
        )
        .unwrap(),
    )
}

/// validate.js determineVersion and provider.js getCodeSystemProvider: a coding version that
/// is a pattern matching the installed version (`4.0.x` of 4.0.1) is, in a value set, the
/// version the code is looked up in as written: an installed code system answers its exact
/// version only, so it is unknown; on the CodeSystem route the code system is the one the url
/// names and the coding's version only has to match it.
#[test]
fn a_coding_version_pattern_on_an_installed_code_system() {
    let catalog = installed();
    for (form, extra) in [
        (
            "coding",
            vec![p(
                "coding",
                "valueCoding",
                json!({"system":GENDER,"code":"female","version":"4.0.x"}),
            )],
        ),
        (
            "systemVersion",
            vec![
                p("system", "valueUri", GENDER),
                p("systemVersion", "valueString", "4.0.x"),
                p("code", "valueCode", "female"),
            ],
        ),
    ] {
        let mut params = vec![p("url", "valueUri", "urn:test:gender-vs")];
        params.extend(extra);
        let answer = run(&catalog, "ValueSet", "validate-code", params);
        assert!(!result(&answer), "{form}: {answer}");
        assert_eq!(text(&answer, "version"), "4.0.x", "{form}");
        assert!(param(&answer, "display").is_empty(), "{form}: {answer}");
        assert_eq!(ids(&answer), ["UNKNOWN_CODESYSTEM_VERSION"], "{form}");
        assert_eq!(
            text(&answer, "x-caused-by-unknown-system"),
            format!("{GENDER}|4.0.x")
        );
    }
    let cs = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", GENDER),
            p(
                "coding",
                "valueCoding",
                json!({"system":GENDER,"code":"female","version":"4.0.x"}),
            ),
        ],
    );
    assert!(result(&cs), "{cs}");
    assert_eq!(text(&cs, "version"), "4.0.1");
    assert_eq!(text(&cs, "display"), "Female");
    // a pattern the installed version does not match is a mismatch, as before
    let other = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", GENDER),
            p(
                "coding",
                "valueCoding",
                json!({"system":GENDER,"code":"female","version":"4.x"}),
            ),
        ],
    );
    assert!(!result(&other));
    assert_eq!(
        ids(&other),
        ["VALUESET_VALUE_MISMATCH", "UNKNOWN_CODESYSTEM_VERSION"]
    );
}

fn two_versions() -> Arc<Catalog> {
    let cs = |version: &str, concepts: Value| {
        json!({"resourceType":"CodeSystem","url":"urn:test:v","version":version,
            "status":"active","content":"complete","concept":concepts})
    };
    Arc::new(
        Catalog::load(
            vec![],
            vec![
                cs(
                    "1",
                    json!([{"code":"A","display":"Alpha"},{"code":"B","display":"Beta"}]),
                ),
                cs(
                    "2",
                    json!([{"code":"A","display":"Alpha 2"},{"code":"C","display":"Gamma"}]),
                ),
                json!({"resourceType":"ValueSet","url":"urn:test:v-vs","version":"1.0","status":"active",
                    "compose":{"include":[{"system":"urn:test:v"}]}}),
                json!({"resourceType":"ValueSet","url":"urn:test:v-vs","version":"2.0","status":"active",
                    "compose":{"include":[{"system":"urn:test:v","concept":[{"code":"A"}]}]}}),
            ],
        )
        .unwrap(),
    )
}

/// checkCodeableConcept `lookupVersion`: a code the include's version lacks is looked up in
/// the coding's own version; found there, its display is reported with that version first. In
/// a CodeableConcept no coding is reported.
#[test]
fn a_code_found_only_in_the_codings_version_on_the_value_set_route() {
    let catalog = two_versions();
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:v","version":"1"}]}}),
            ),
            p(
                "coding",
                "valueCoding",
                json!({"system":"urn:test:v","code":"C","version":"2"}),
            ),
        ],
    );
    assert!(!result(&answer));
    assert_eq!(names(&answer)[..2], ["version", "result"], "{answer}");
    assert_eq!(text(&answer, "display"), "Gamma");
    let cc = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:v"),
            p("version", "valueString", "1"),
            p(
                "codeableConcept",
                "valueCodeableConcept",
                json!({"coding":[{"system":"urn:test:v","code":"C","version":"2"}]}),
            ),
        ],
    );
    assert_eq!(
        names(&cc),
        ["result", "message", "codeableConcept", "issues"],
        "{cc}"
    );
}

/// validate.js resolveValueSet, worker.js findInAdditionalResources: an empty
/// `valueSetVersion` is none; a url with a version and another `valueSetVersion` names no value
/// set, and the message names both.
#[test]
fn value_set_version_forms() {
    let catalog = two_versions();
    let empty = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:v-vs"),
            p("valueSetVersion", "valueString", ""),
            p("system", "valueUri", "urn:test:v"),
            p("code", "valueCode", "A"),
        ],
    );
    assert!(result(&empty), "{empty}");
    let both = execute_with(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:v-vs|2.0"),
            p("valueSetVersion", "valueString", "1.0"),
            p("system", "valueUri", "urn:test:v"),
            p("code", "valueCode", "A"),
        ],
    )
    .unwrap_err();
    assert_eq!(both.status, 422);
    assert_eq!(
        both.message,
        "A definition for the value Set 'urn:test:v-vs|2.0|1.0' could not be found"
    );
    // the same version both ways is that value set
    let same = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:v-vs|2.0"),
            p("valueSetVersion", "valueString", "2.0"),
            p("system", "valueUri", "urn:test:v"),
            p("code", "valueCode", "C"),
        ],
    );
    assert!(!result(&same), "{same}");
}

/// designations.js hasDisplay: a display matches without regard to case, but not to
/// whitespace; one that matches only with its whitespace normalised is
/// Display_Name_WS_for__should_be_one_of__instead_of (an error, a warning when lenient).
#[test]
fn a_display_that_differs_in_whitespace() {
    let catalog = installed();
    for (lenient, severity) in [(false, "error"), (true, "warning")] {
        let answer = run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                p("url", "valueUri", "urn:test:gender-vs"),
                p("system", "valueUri", GENDER),
                p("code", "valueCode", "male"),
                p("display", "valueString", " Male "),
                p("lenient-display-validation", "valueBoolean", lenient),
            ],
        );
        assert_eq!(result(&answer), lenient, "{answer}");
        assert_eq!(
            issues(&answer),
            [(
                severity.to_owned(),
                "Display_Name_WS_for__should_be_one_of__instead_of".to_owned()
            )]
        );
        assert!(text(&answer, "message").starts_with("Wrong whitespace in Display Name ' Male '"));
    }
    let case = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:gender-vs"),
            p("system", "valueUri", GENDER),
            p("code", "valueCode", "male"),
            p("display", "valueString", "MALE"),
        ],
    );
    assert!(result(&case), "{case}");
}

/// worker.js determineVersionBase then validate.js determineVersion: a default rule decides
/// the version whether or not the coding's version is installed, and the mismatch says the
/// version resulted from the rule.
#[test]
fn a_default_rule_beside_an_installed_coding_version() {
    let catalog = two_versions();
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:v-vs|1.0"),
            p(
                "coding",
                "valueCoding",
                json!({"system":"urn:test:v","code":"A","version":"1"}),
            ),
            p("system-version", "valueCanonical", "urn:test:v|2"),
        ],
    );
    assert!(!result(&answer));
    assert_eq!(text(&answer, "version"), "2");
    assert_eq!(ids(&answer), ["VALUESET_VALUE_MISMATCH_CHANGED"]);
    assert!(
        text(&answer, "message").contains("version '2' resulting from the version ''"),
        "{answer}"
    );
}

/// worker.js determineVersionBase: a check-valueset-version rule with no other version is the
/// version a `$lookup` looks up, as written; check-system-version chooses no version, and a
/// lookup does not check the one it decides (lookup.js: findCodeSystem without `checkVer`).
#[test]
fn a_check_rule_on_lookup_is_the_version_looked_up() {
    let catalog = two_versions();
    let lookup = |name: &str, canonical: &str| {
        execute_with(
            &catalog,
            "CodeSystem",
            "lookup",
            vec![
                p("system", "valueUri", "urn:test:v"),
                p("code", "valueCode", "A"),
                p(name, "valueCanonical", canonical),
            ],
        )
    };
    let err = lookup("check-valueset-version", "urn:test:v|1.x").unwrap_err();
    assert_eq!(err.status, 422);
    assert_eq!(err.message, "CodeSystem not found: urn:test:v");
    let known = lookup("check-valueset-version", "urn:test:v|1").unwrap();
    assert_eq!(text(&known, "version"), "1");
    let unchosen = lookup("check-system-version", "urn:test:v|1").unwrap();
    assert_eq!(text(&unchosen, "version"), "2");
}

fn hierarchy() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:h","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a","concept":[
        {"code":"root","display":"Root","concept":[
            {"code":"mid","display":"Mid","concept":[
                {"code":"leaf1","display":"Leaf 1"},{"code":"leaf2","display":"Leaf 2"}]},
            {"code":"other","display":"Other"}]},
        {"code":"_abs","display":"Abstract","property":[{"code":"notSelectable","valueBoolean":true}],
            "concept":[{"code":"kid","display":"Kid"}]}],
        "property":[{"code":"notSelectable","type":"boolean"}]})
}

/// tx/workers/expand.js includeCodes: an include with a code system and value sets walks the
/// code system, with its filters, and tests each code against the value sets: the code
/// system's order (an is-a filter lists the concept first).
#[test]
fn an_include_with_value_sets_lists_its_code_systems_order() {
    let reversed = json!({"resourceType":"ValueSet","url":"urn:test:rev","status":"active",
        "compose":{"include":[{"system":"urn:test:h","concept":[
            {"code":"leaf2"},{"code":"leaf1"},{"code":"mid"},{"code":"root"}]}]}});
    let catalog = Arc::new(Catalog::load(vec![], vec![hierarchy(), reversed]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![p(
            "valueSet",
            "resource",
            json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{
            "system":"urn:test:h","valueSet":["urn:test:rev"],
            "filter":[{"property":"concept","op":"is-a","value":"mid"}]}]}}),
        )],
    );
    assert_eq!(codes(&answer), ["mid", "leaf1", "leaf2"], "{answer}");
}

/// validate.js checkConceptSet: an abstract code with `abstract = false` is refused with
/// `ABSTRACT_CODE_NOT_ALLOWED` only when an include actually locates it (including when a
/// later exclude removes it), not when the include's filter never matches it.
#[test]
fn an_abstract_code_outside_the_value_set_is_refused_too() {
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                hierarchy(),
                value_set(
                    "urn:test:kids",
                    json!({"system":"urn:test:h",
                    "filter":[{"property":"concept","op":"descendent-of","value":"_abs"}]}),
                ),
                json!({"resourceType":"ValueSet","url":"urn:test:kids-excluded","version":"1",
                    "status":"active","compose":{
                    "include":[{"system":"urn:test:h",
                        "filter":[{"property":"concept","op":"is-a","value":"_abs"}]}],
                    "exclude":[{"system":"urn:test:h","concept":[{"code":"_abs"}]}]}}),
            ],
        )
        .unwrap(),
    );
    // Not matched by `descendent-of _abs`: only not-in-vs, no ABSTRACT_CODE_NOT_ALLOWED.
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:kids"),
            p("system", "valueUri", "urn:test:h"),
            p("code", "valueCode", "_abs"),
            p("abstract", "valueBoolean", false),
        ],
    );
    assert!(!result(&answer));
    assert_eq!(
        ids(&answer),
        ["None_of_the_provided_codes_are_in_the_value_set_one"],
        "{answer}"
    );
    // Matched by `is-a _abs` and then excluded: both ABSTRACT_CODE_NOT_ALLOWED and not-in-vs.
    let excluded = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:kids-excluded"),
            p("system", "valueUri", "urn:test:h"),
            p("code", "valueCode", "_abs"),
            p("abstract", "valueBoolean", false),
        ],
    );
    assert!(!result(&excluded));
    assert_eq!(
        ids(&excluded),
        [
            "ABSTRACT_CODE_NOT_ALLOWED",
            "None_of_the_provided_codes_are_in_the_value_set_one"
        ],
        "{excluded}"
    );
    assert!(
        text(&excluded, "message")
            .starts_with("Code 'urn:test:h#_abs' is abstract, and not allowed in this context; ")
    );
}

/// worker.js getParameterValue: a parameter with two values (not valid FHIR) is read as its
/// first of FHIRsmith's list of types, valueString before valueCode.
#[test]
fn a_parameter_with_two_values_is_read_as_fhirsmith_reads_it() {
    let catalog = installed();
    let answer = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", GENDER),
            json!({"name":"code","valueCode":"male","valueString":"female"}),
        ],
    );
    assert_eq!(text(&answer, "code"), "female");
}

fn sct() -> Arc<Catalog> {
    edition_files::shared_catalog([edition("sct-intl-20260701-lo")])
}

/// sqlite-v2 orders.js: ECL `*` is every concept, inactive ones too, in concept id order; the
/// implicit value set of all of SNOMED CT stays in the edition's walk order.
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn ecl_wildcard_lists_concepts_in_id_order() {
    let catalog = sct();
    let star = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{
                "system":SCT,"filter":[{"property":"constraint","op":"=","value":"*"}]}]}}),
            ),
            p("count", "valueInteger", 4),
        ],
    );
    assert_eq!(
        codes(&star),
        ["100005", "101009", "102002", "103007"],
        "{star}"
    );
    let all = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p("url", "valueUri", "http://snomed.info/sct?fhir_vs"),
            p("count", "valueInteger", 1),
        ],
    );
    assert_eq!(codes(&all), ["138875005"]);
}

/// sqlite-v2 provider.js _designations: a SNOMED CT display in a requested language leaves
/// the edition's display a designation in its default language, listed first.
#[test]
#[ignore = "requires pinned SNOMED Netherlands edition"]
fn a_localized_snomed_display_lists_the_editions_display() {
    let catalog = edition_files::shared_catalog([edition("sct-nl-20260930-lo")]);
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{
                "system":SCT,"concept":[{"code":"22298006"}]}]}}),
            ),
            p("displayLanguage", "valueCode", "nl"),
            p("includeDesignations", "valueBoolean", true),
        ],
    );
    let concept = &answer["expansion"]["contains"][0];
    assert_ne!(concept["display"], "Myocardial infarction", "{answer}");
    let first = &concept["designation"][0];
    assert_eq!(first["value"], "Myocardial infarction", "{answer}");
    assert_eq!(first["language"], "en-US");
    assert_eq!(first["use"]["code"], "preferredForLanguage");
}
