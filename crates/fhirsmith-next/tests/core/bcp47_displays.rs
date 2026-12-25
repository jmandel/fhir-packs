//! BCP 47 displays in other languages, as FHIRsmith's language provider gives them
//! (tx/cs/cs-lang.js `display` and `designations`, from its `languages.csv` and
//! `regions.csv`): every tag has its English display and its translations as
//! designations, and a requested display language picks the translation.
use crate::common::fhir::run;
use fhirsmith_next::Catalog;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;

const LANG: &str = "urn:ietf:bcp:47";

fn catalog() -> (tempfile::NamedTempFile, Arc<Catalog>) {
    let mut registry = tempfile::NamedTempFile::new().unwrap();
    write!(
        registry,
        "Type: language\nSubtag: en\nDescription: English\n%%\n\
         Type: language\nSubtag: es\nDescription: Spanish\nDescription: Castilian\n%%\n\
         Type: language\nSubtag: de\nDescription: German\n%%\n\
         Type: language\nSubtag: fr\nDescription: French\n%%\n\
         Type: language\nSubtag: it\nDescription: Italian\n%%\n\
         Type: language\nSubtag: ja\nDescription: Japanese\n%%\n\
         Type: region\nSubtag: CA\nDescription: Canada\n%%\n\
         Type: script\nSubtag: Latn\nDescription: Latin\n%%\n\
         Type: region\nSubtag: US\nDescription: United States\n%%\n\
         Type: region\nSubtag: 419\nDescription: Latin America and the Caribbean\n"
    )
    .unwrap();
    let catalog = Catalog::load(vec![], vec![])
        .unwrap()
        .with_registry_files(Some(registry.path()), None, None)
        .unwrap();
    (registry, Arc::new(catalog))
}

fn lookup(catalog: &Arc<Catalog>, code: &str, language: Option<&str>) -> Vec<Value> {
    let mut parameter = vec![
        json!({"name":"system","valueUri":LANG}),
        json!({"name":"code","valueCode":code}),
    ];
    if let Some(language) = language {
        parameter.push(json!({"name":"displayLanguage","valueCode":language}));
    }
    run(catalog, "CodeSystem", "lookup", parameter)["parameter"]
        .as_array()
        .unwrap()
        .clone()
}

fn display(parameters: &[Value]) -> &str {
    parameters.iter().find(|p| p["name"] == "display").unwrap()["valueString"]
        .as_str()
        .unwrap()
}

/// (language, value) of each designation part of a `$lookup` answer.
fn designations(parameters: &[Value]) -> Vec<(String, String)> {
    parameters
        .iter()
        .filter(|p| p["name"] == "designation")
        .map(|p| {
            let part = |name: &str| {
                p["part"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == name)
                    .map(|x| {
                        x["valueCode"]
                            .as_str()
                            .or(x["valueString"].as_str())
                            .unwrap()
                            .to_owned()
                    })
                    .unwrap()
            };
            (part("language"), part("value"))
        })
        .collect()
}

#[test]
fn lookup_lists_the_english_forms_and_translations_and_picks_the_requested_language() {
    let (_registry, catalog) = catalog();
    let es = designations(&lookup(&catalog, "es-419", None));
    let region = "Latin America and the Caribbean";
    let expected_start = [
        ("en", format!("Spanish ({region})")),
        ("en", format!("Spanish (Region={region})")),
        ("en", format!("Spanish-{region}")),
        ("en", format!("Spanish-{}", region.to_uppercase())),
        ("en", format!("Spanish ({region})")),
        ("en", format!("Castilian ({region})")),
        ("en", format!("Castilian ({region})")),
        // regions.csv has no row for 419: the English name stands in
        ("fr", format!("Espagnol ({region})")),
    ]
    .map(|(l, v)| (l.to_owned(), v));
    assert_eq!(es[..8], expected_start);
    // fr, de, es, ru and sw in four forms; ar, zh and ja without the upper-case one
    assert_eq!(es.len(), 7 + 5 * 4 + 3 * 3);
    // FHIRsmith has no Japanese column under `ja` (it is `jp`): the English name
    assert!(es.contains(&("ja".to_owned(), format!("Spanish ({region})"))));

    for (language, expected) in [
        (None, "English (United States)"),
        (Some("fr"), "Anglais (États-Unis)"),
        (Some("fr-CA"), "Anglais (États-Unis)"),
        (Some("de"), "Englisch (Vereinigte Staaten)"),
        (Some("ja"), "English (United States)"),
        (Some("it"), "English (United States)"),
        (Some("de;q=0.5,fr"), "Anglais (États-Unis)"),
    ] {
        assert_eq!(
            display(&lookup(&catalog, "en-US", language)),
            expected,
            "{language:?}"
        );
    }
    // Only a tag of a language and a region has its region translated.
    assert_eq!(
        display(&lookup(&catalog, "de-Latn", Some("fr"))),
        "Allemand"
    );
    assert_eq!(
        display(&lookup(&catalog, "de-Latn", None)),
        "German (Script=Latin)"
    );
    // A display in one of the requested languages is no fallback.
    assert!(
        !lookup(&catalog, "en-US", Some("it,fr"))
            .iter()
            .any(|p| p["name"] == "warning")
    );
    assert!(
        lookup(&catalog, "en-US", Some("it"))
            .iter()
            .any(|p| p["name"] == "warning")
    );
}

#[test]
fn expansion_and_validation_use_the_translations() {
    let (_registry, catalog) = catalog();
    let value_set = json!({"resourceType":"ValueSet","status":"active",
        "compose":{"include":[{"system":LANG,"concept":[{"code":"en-US"}]}]}});
    let row = |language: Option<&str>| {
        let mut parameter = vec![
            json!({"name":"valueSet","resource":value_set}),
            json!({"name":"includeDesignations","valueBoolean":true}),
        ];
        if let Some(language) = language {
            parameter.push(json!({"name":"displayLanguage","valueCode":language}));
        }
        run(&catalog, "ValueSet", "expand", parameter)["expansion"]["contains"][0].clone()
    };
    let values = |row: &Value| -> Vec<(String, Option<String>)> {
        row["designation"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                (
                    d["value"].as_str().unwrap().to_owned(),
                    d["use"]["code"].as_str().map(str::to_owned),
                )
            })
            .collect()
    };
    // The displayed designation is left out; in French the English preferred one stays.
    let plain = row(None);
    assert_eq!(plain["display"], "English (United States)");
    assert_eq!(values(&plain).len(), 33);
    assert!(!values(&plain).iter().any(|(_, use_)| use_.is_some()));
    let french = row(Some("fr"));
    assert_eq!(french["display"], "Anglais (États-Unis)");
    let french = values(&french);
    assert_eq!(french.len(), 33);
    assert_eq!(
        french[0],
        (
            "English (United States)".to_owned(),
            Some("preferredForLanguage".to_owned())
        )
    );
    assert!(!french.iter().any(|(v, _)| v == "Anglais (États-Unis)"));

    // Any of the designations is a valid display.
    let validate = |display: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"url","valueUri":LANG}),
                json!({"name":"code","valueCode":"en-US"}),
                json!({"name":"display","valueString":display}),
            ],
        )["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            .as_bool()
            .unwrap()
    };
    assert!(validate("Englisch (Vereinigte Staaten)"));
    assert!(validate("Anglais-ÉTATS-UNIS"));
    assert!(!validate("Anglais"));
}
