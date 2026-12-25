//! `designation` selectors pushed into the fact read (task 190): for every fixture edition an
//! `$expand` with `includeDesignations` and selectors gives what it gives when the read takes
//! every designation. A selector that names a use system and no code (`urn:test:all|`) matches
//! no designation and keeps the read whole, so the two requests differ only in what is read.
//!
//! cargo test --release --test designation_selectors -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const WHOLE_READ: &str = "urn:test:all|";
const USAGE: &str = "http://terminology.hl7.org/CodeSystem/designation-usage";

fn fixture(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}
fn edition(file: &str) -> PathBuf {
    edition_files::edition_dir().join(format!("{file}.db"))
}

/// What one request varies.
struct Case<'a> {
    include: Value,
    selectors: &'a [&'a str],
    display_language: Option<&'a str>,
    properties: &'a [&'a str],
}

fn expand(catalog: &Arc<Catalog>, case: &Case, selectors: &[&str]) -> (Value, Vec<Value>) {
    let mut parameter = vec![
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[case.include.clone()]}}}),
        json!({"name":"includeDesignations","valueBoolean":true}),
        json!({"name":"count","valueInteger":60}),
    ];
    for s in selectors {
        parameter.push(json!({"name":"designation","valueString":s}));
    }
    if let Some(language) = case.display_language {
        parameter.push(json!({"name":"displayLanguage","valueCode":language}));
    }
    for p in case.properties {
        parameter.push(json!({"name":"property","valueString":p}));
    }
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
        .unwrap_or_else(|e| panic!("{}: {e:?}", case.include));
    let mut parameters: Vec<Value> = out["expansion"]["parameter"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p["name"] != "designation")
        .collect();
    parameters.sort_by_key(|p| p.to_string());
    (out["expansion"]["contains"].clone(), parameters)
}

/// Compares each case's selected read with the whole read; returns the designations listed.
fn compare(catalog: &Arc<Catalog>, label: &str, cases: &[Case]) -> usize {
    let mut listed = 0;
    let mut failures = vec![];
    for case in cases {
        let (rows, parameters) = expand(catalog, case, case.selectors);
        let mut whole: Vec<&str> = case.selectors.to_vec();
        whole.push(WHOLE_READ);
        let (expected, expected_parameters) = expand(catalog, case, &whole);
        let what = format!(
            "{label} include={} designation={:?} displayLanguage={:?} property={:?}",
            case.include, case.selectors, case.display_language, case.properties
        );
        if rows != expected || parameters != expected_parameters {
            let diff = rows
                .as_array()
                .into_iter()
                .flatten()
                .zip(expected.as_array().into_iter().flatten())
                .find(|(a, b)| a != b)
                .map(|(a, b)| format!("\n  selected: {a}\n  whole:    {b}"))
                .unwrap_or_else(|| {
                    format!("\n  parameters {parameters:?}\n  whole {expected_parameters:?}")
                });
            failures.push(format!("{what}{diff}"));
        }
        listed += rows
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r["designation"].as_array().map_or(0, Vec::len))
            .sum::<usize>();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    listed
}

/// Each selector list with no display language, and the first ones with display languages.
fn cases<'a>(
    includes: &[Value],
    selectors: &'a [&'a [&'a str]],
    display_languages: &'a [&'a str],
    properties: &'a [&'a str],
) -> Vec<Case<'a>> {
    let mut out = vec![];
    for include in includes {
        for s in selectors {
            out.push(Case {
                include: include.clone(),
                selectors: s,
                display_language: None,
                properties: &[],
            });
        }
        for language in display_languages {
            for s in selectors.iter().take(3) {
                out.push(Case {
                    include: include.clone(),
                    selectors: s,
                    display_language: Some(language),
                    properties: &[],
                });
            }
        }
        if !properties.is_empty() {
            for s in selectors {
                out.push(Case {
                    include: include.clone(),
                    selectors: s,
                    display_language: None,
                    properties,
                });
            }
        }
    }
    out
}

/// Two global supplements of `system`: one in `language` with a display and a new
/// designation, one with no language repeating the first rows' own designations.
fn supplements(catalog: &Arc<Catalog>, system: &str, codes: &[&str], language: &str) -> Vec<Value> {
    let include = json!({"system":system,"concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()});
    let (rows, _) = expand(
        catalog,
        &Case {
            include,
            selectors: &[],
            display_language: None,
            properties: &[],
        },
        &[],
    );
    let mut copies = vec![];
    let mut added = vec![];
    for row in rows.as_array().unwrap() {
        let mut designations: Vec<Value> = row["designation"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .take(3)
            .collect();
        if let Some(display) = row["display"].as_str() {
            designations.push(json!({"language":"en","value":display}));
        }
        copies.push(json!({"code":row["code"],"designation":designations}));
        added.push(json!({"code":row["code"],"display":format!("{} (t190)", row["display"].as_str().unwrap_or("")),
            "designation":[{"language":language,"value":"t190 added"},
                {"language":language,"use":{"system":USAGE,"code":"preferredForLanguage"},
                 "value":row["display"]}]}));
    }
    vec![
        json!({"resourceType":"CodeSystem","url":"urn:test:t190-copies","version":"1",
            "status":"active","content":"supplement","supplements":system,"concept":copies}),
        json!({"resourceType":"CodeSystem","url":"urn:test:t190-added","version":"1",
            "language":language,"status":"active","content":"supplement","supplements":system,
            "concept":added}),
    ]
}

/// Runs the cases without supplements, then with both supplements global.
fn edition_cases(
    path: PathBuf,
    system: &str,
    codes: &[&str],
    selectors: &[&[&str]],
    display_languages: &[&str],
    properties: &[&str],
    supplement_language: &str,
) {
    let listed = json!({"system":system,"concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()});
    let includes = [listed, json!({"system":system})];
    let catalog = Arc::new(Catalog::load(vec![path.clone()], vec![]).unwrap());
    let n = compare(
        &catalog,
        system,
        &cases(&includes, selectors, display_languages, properties),
    );
    let layers = supplements(&catalog, system, codes, supplement_language);
    drop(catalog);
    let catalog = Arc::new(
        Catalog::load(vec![path], layers)
            .unwrap()
            .with_global_supplements(&[
                "urn:test:t190-copies|1".into(),
                "urn:test:t190-added|1".into(),
            ])
            .unwrap(),
    );
    let label = format!("{system} with supplements");
    let with_layers = compare(
        &catalog,
        &label,
        &cases(&includes, selectors, display_languages, properties),
    );
    // (an NDC row's one name is its display: it lists designations only from supplements)
    assert!(n + with_layers > 0, "{system}: no designation listed");
    eprintln!("{system}: {n} designations listed, {with_layers} with supplements");
}

#[test]
#[ignore = "requires the converted ICD-11 editions"]
fn icd11_designation_selectors_read_what_the_whole_read_lists() {
    let pfl = format!("{USAGE}|preferredForLanguage");
    let selectors: Vec<Vec<&str>> = vec![
        vec!["es"],
        vec!["en"],
        vec!["fr"],
        vec!["de"],
        vec!["urn:ietf:bcp:47|es"],
        vec!["indexTerm"],
        vec!["http://id.who.int/icd/schema|indexTerm"],
        vec!["preferredForLanguage"],
        vec![&pfl],
        vec!["es", "indexTerm"],
        vec!["fr", &pfl],
        vec!["http://id.who.int/icd/schema|inclusion"],
    ];
    let selectors: Vec<&[&str]> = selectors.iter().map(Vec::as_slice).collect();
    for (file, system, codes) in [
        (
            "icd11-mms-2026-01-t1",
            "http://id.who.int/icd/release/11/mms",
            &["433310499", "2072728114", "1025169562", "1A00"][..],
        ),
        (
            "icd11-icf-2026-01-t1",
            "http://id.who.int/icd/release/11/icf",
            &["567313968", "1363559646", "1060289548"][..],
        ),
        (
            "icd11-foundation-2026-01-t1",
            "http://id.who.int/icd/entity",
            &[
                "http://id.who.int/icd/entity/433310499",
                "http://id.who.int/icd/entity/2072728114",
            ][..],
        ),
    ] {
        edition_cases(
            edition(file),
            system,
            codes,
            &selectors,
            &["es", "en", "fr"],
            &[],
            "es",
        );
    }
}

#[test]
#[ignore = "requires the LOINC fixture with its language packs"]
fn loinc_designation_selectors_read_what_the_whole_read_lists() {
    let selectors: &[&[&str]] = &[
        &["de-DE"],
        &["en-US"],
        &["ko-KR"],
        &["xx-XX"],
        &["urn:ietf:bcp:47|es-ES"],
        &["http://loinc.org|LONG_COMMON_NAME"],
        &["SHORTNAME"],
        &["RELATEDNAMES2"],
        &["http://loinc.org|RELATEDNAMES2"],
        &["de-DE", "SHORTNAME"],
        &["preferredForLanguage"],
    ];
    edition_cases(
        fixture("loinc-2.83-ko"),
        "http://loinc.org",
        &["1963-8", "2345-7", "718-7", "8480-6"],
        selectors,
        &["de-DE", "en-US"],
        &["RELATEDNAMES2", "*"],
        "de-DE",
    );
}

#[test]
#[ignore = "requires the RxNorm fixture"]
fn rxnorm_designation_selectors_read_what_the_whole_read_lists() {
    let rxn = "http://www.nlm.nih.gov/research/umls/rxnorm";
    let scd = format!("{rxn}|SCD");
    let selectors: Vec<Vec<&str>> = vec![
        vec!["en-US"],
        vec!["en"],
        vec!["SY"],
        vec![&scd],
        vec!["en-US", "SY"],
    ];
    let selectors: Vec<&[&str]> = selectors.iter().map(Vec::as_slice).collect();
    edition_cases(
        fixture("rxnorm-03022026-disp"),
        rxn,
        &["161", "1191", "197361", "313782"],
        &selectors,
        &["en"],
        &[],
        "es",
    );
}

#[test]
#[ignore = "requires the converted NDC edition"]
fn ndc_designation_selectors_read_what_the_whole_read_lists() {
    let pfl = format!("{USAGE}|preferredForLanguage");
    let selectors: Vec<Vec<&str>> = vec![
        vec!["en"],
        vec!["es"],
        vec!["preferredForLanguage"],
        vec![&pfl],
        vec!["en", &pfl],
    ];
    let selectors: Vec<&[&str]> = selectors.iter().map(Vec::as_slice).collect();
    edition_cases(
        edition("ndc-20261117-t1"),
        "http://hl7.org/fhir/sid/ndc",
        &["0002-0800", "00002080001", "0002-0800-01"],
        &selectors,
        &["en"],
        &[],
        "es",
    );
}

#[test]
#[ignore = "requires the SNOMED CT fixtures"]
fn snomed_designation_selectors_read_what_the_whole_read_lists() {
    let sct = "http://snomed.info/sct";
    let synonym = format!("{sct}|900000000000013009");
    let fsn = format!("{sct}|900000000000003001");
    let pfl = format!("{USAGE}|preferredForLanguage");
    let selectors: Vec<Vec<&str>> = vec![
        vec!["en"],
        vec!["nl"],
        vec!["es"],
        vec![&synonym],
        vec![&fsn],
        vec!["900000000000013009"],
        vec!["preferredForLanguage"],
        vec![&pfl],
        vec!["en", &fsn],
        vec!["urn:ietf:bcp:47|nl"],
    ];
    let selectors: Vec<&[&str]> = selectors.iter().map(Vec::as_slice).collect();
    for file in ["sct-intl-20250201-lo", "sct-nl-20260930-lo"] {
        edition_cases(
            fixture(file),
            sct,
            &["22298006", "404684003", "73211009", "38341003"],
            &selectors,
            &["en", "nl"],
            &[],
            "es",
        );
    }
}
