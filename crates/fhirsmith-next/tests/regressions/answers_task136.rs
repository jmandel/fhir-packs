//! Task 136: recorded IG publisher calls that were slower than the JS engine, made cheaper
//! with the answers unchanged. A page of SNOMED CT or LOINC rows that shows displays only, in
//! a display language, reads of the designations only those its displays are chosen from; an
//! inline value set's listed codes are found in the edition once for the same codes. The
//! edition tests run against the pinned editions with
//! cargo test --test answers_task136 -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    json!({"name":name,(kind):value.into()})
}

fn run(catalog: &Arc<Catalog>, extra: Vec<Value>, params: Vec<Value>) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":params});
    execute(&catalog.view(extra, &p), "ValueSet", "expand", &p)
        .unwrap_or_else(|e| panic!("{p}: {e:?}"))
}

/// The rows of an expansion without their designations.
fn rows_without_designations(expansion: &Value) -> Vec<Value> {
    expansion["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.as_object_mut().unwrap().remove("designation");
            row
        })
        .collect()
}

/// A page in each display language, without designations, has the rows (display, status)
/// of the same page asked with `includeDesignations` (whose facts are read in full), less the
/// designations: for languages the edition has terms in, English dialects with and without a
/// language reference set, languages it has none in, lists of them and the wildcard.
fn same_rows_as_with_designations(
    catalog: &Arc<Catalog>,
    extra: &[Value],
    include: Value,
    languages: &[&str],
    more: &[Value],
) {
    for language in languages {
        for key in ["displayLanguage", "defaultDisplayLanguage"] {
            let expand = |designations: bool| {
                let mut params = vec![
                    p(
                        "valueSet",
                        "resource",
                        json!({"resourceType":"ValueSet","status":"active","compose":{"include":[include.clone()]}}),
                    ),
                    p("count", "valueInteger", 400),
                    p(key, "valueCode", *language),
                ];
                params.extend(more.iter().cloned());
                if designations {
                    params.push(p("includeDesignations", "valueBoolean", true));
                }
                run(catalog, extra.to_vec(), params)
            };
            let plain = expand(false);
            let full = expand(true);
            let rows = rows_without_designations(&plain);
            assert!(rows.len() > 100, "{language}: {}", rows.len());
            assert_eq!(rows, rows_without_designations(&full), "{key} {language}");
            assert!(
                rows.iter().all(|row| row["display"].is_string()),
                "{language}"
            );
        }
    }
}

#[test]
#[ignore = "requires the pinned SNOMED CT Netherlands edition"]
fn snomed_rows_in_a_display_language_have_the_displays_of_the_full_read() {
    let catalog = edition_files::shared_catalog([edition("sct-nl-20260930-lo")]);
    // clinical findings and procedures: Dutch and English terms, both English dialects
    for value in ["404684003", "71388002"] {
        same_rows_as_with_designations(
            &catalog,
            &[],
            json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":value}]}),
            &[
                "en",
                "en-US",
                "en-GB",
                "en-AU",
                "nl",
                "nl-NL",
                "nl-BE",
                "de",
                "fr,nl",
                "de;q=0.9,nl;q=0.5",
                "nl,en-GB",
                "en-US,nl",
                "*",
                "fr",
                "x-unknown",
            ],
            &[],
        );
    }
}

#[test]
#[ignore = "requires the pinned SNOMED CT International edition"]
fn snomed_international_rows_in_a_display_language_have_the_displays_of_the_full_read() {
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    same_rows_as_with_designations(
        &catalog,
        &[],
        json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":"404684003"}]}),
        &["en", "en-US", "en-GB", "nl", "es", "es,en-GB"],
        &[],
    );
    // a listed page with inactive codes among them
    let listed: Vec<Value> = [
        "22298006",
        "100005",
        "38341003",
        "105000",
        "74400008",
        "195967001",
    ]
    .iter()
    .map(|c| json!({"code":c}))
    .collect();
    for language in ["en-GB", "de"] {
        let expand = |designations: bool| {
            let mut params = vec![
                p(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":SCT,"concept":listed}]}}),
                ),
                p("displayLanguage", "valueCode", language),
            ];
            if designations {
                params.push(p("includeDesignations", "valueBoolean", true));
            }
            run(&catalog, vec![], params)
        };
        assert_eq!(
            rows_without_designations(&expand(false)),
            rows_without_designations(&expand(true)),
            "{language}"
        );
    }
}

/// The same with a supplement in force that has terms for some of the page's codes (those
/// codes' facts are read in full, for the supplement to be applied to).
#[test]
#[ignore = "requires the pinned SNOMED CT Netherlands edition"]
fn snomed_rows_with_a_supplement_in_force_have_the_displays_of_the_full_read() {
    let catalog = edition_files::shared_catalog([edition("sct-nl-20260930-lo")]);
    let url = "http://example.org/fhir/CodeSystem/sct-nl-terms";
    let supplement = json!({"resourceType":"CodeSystem","url":url,"version":"1","status":"active",
        "content":"supplement","supplements":SCT,"concept":[
            {"code":"404684003","designation":[{"language":"nl","value":"Bevinding (supplement)"}]},
            {"code":"64572001","designation":[{"language":"nl","value":"Ziekte (supplement)"},
                {"language":"de","value":"Krankheit (supplement)"}]}]});
    same_rows_as_with_designations(
        &catalog,
        std::slice::from_ref(&supplement),
        json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":"404684003"}]}),
        &["nl", "de", "en", "en-GB"],
        &[p("useSupplement", "valueCanonical", url)],
    );
}

#[test]
#[ignore = "requires the pinned LOINC edition with linguistic variants"]
fn loinc_rows_in_a_display_language_have_the_displays_of_the_full_read() {
    let catalog = edition_files::shared_catalog([edition("loinc-2.83-ko")]);
    same_rows_as_with_designations(
        &catalog,
        &[],
        json!({"system":LOINC}),
        &[
            "en",
            "en-US",
            "en-GB",
            "ko",
            "ko-KR",
            "zh-TW",
            "zh",
            "nl-NL",
            "de-AT",
            "fr,de",
            "pt-BR;q=0.5,ko;q=0.9",
            "*",
            "tlh",
        ],
        &[],
    );
}

/// An inline value set whose include lists codes the edition lacks: a validation names them
/// on every request, and another inline value set with another list names its own; as the
/// value set the view indexed (its listed codes kept by that index), and as one no index is
/// kept for (a view of the request without it: kept by the list's codes).
#[test]
#[ignore = "requires the pinned SNOMED CT International edition"]
fn an_inline_value_set_names_its_own_missing_codes_on_every_request() {
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    let inline = |codes: &[&str]| {
        json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
            {"system":SCT,"concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()}]}})
    };
    let indexed = std::cell::Cell::new(true);
    let validate = |vs: &Value, code: &str| {
        let mut params = vec![p("system", "valueUri", SCT), p("code", "valueCode", code)];
        let without = json!({"resourceType":"Parameters","parameter":params.clone()});
        params.push(p("valueSet", "resource", vs.clone()));
        let p = json!({"resourceType":"Parameters","parameter":params});
        let view = catalog.view(vec![], if indexed.get() { &p } else { &without });
        execute(&view, "ValueSet", "validate-code", &p)
            .unwrap()
            .to_string()
    };
    let says = |answer: &str, code: &str| answer.contains(&format!("includes the code '{code}'"));
    let one = inline(&["22298006", "38341003", "999999999999"]);
    let other = inline(&["22298006", "38341003", "777777777777"]);
    // the same codes with displays: the same list
    let described = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
        {"system":SCT,"concept":[{"code":"22298006","display":"Heart attack"},
            {"code":"38341003"},{"code":"999999999999"}]}]}});
    for round in 0..6 {
        indexed.set(round % 2 == 0);
        let a = validate(&one, "404684003");
        assert!(says(&a, "999999999999") && !says(&a, "777777777777"), "{a}");
        let b = validate(&other, "404684003");
        assert!(says(&b, "777777777777") && !says(&b, "999999999999"), "{b}");
        let c = validate(&described, "404684003");
        assert!(says(&c, "999999999999") && !says(&c, "777777777777"), "{c}");
        assert!(validate(&one, "22298006").contains(r#"{"name":"result","valueBoolean":true}"#));
    }
}
