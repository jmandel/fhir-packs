//! A text filter searches one language, as FHIRsmith (CodeSystemProvider.searchLanguage,
//! since FHIRsmith #335): the first requested language the code system or an applied
//! supplement has names in, so a supplement in a requested language the system has no
//! names in makes the search one of the supplement's names alone; for SNOMED CT the first
//! requested language the edition has (cs-snomed.js #filterLanguage), so such a supplement
//! adds no matches. Checked for every way of selecting concepts.
//!
//! The tests that are not ignored use an invented SNOMED CT edition and a code system
//! loaded as a resource. The ignored ones repeat the comparison on the pinned LOINC and
//! RxNorm edition files.
use crate::common::editions as edition_files;
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const SUPPLEMENT: &str = "urn:test:added-names";

/// A supplement giving each of `codes` one designation, "Zusatzname <n>", in `language`.
fn supplement(system: &str, language: &str, codes: &[&str]) -> Value {
    let concepts: Vec<Value> = codes
        .iter()
        .enumerate()
        .map(|(n, code)| {
            json!({"code":code,"designation":[{"language":language,"value":format!("Zusatzname {n}")}]})
        })
        .collect();
    json!({"resourceType":"CodeSystem","url":SUPPLEMENT,"version":"1","status":"active",
        "content":"supplement","supplements":system,"concept":concepts})
}

fn matches(
    catalog: &Arc<Catalog>,
    include: &Value,
    query: &str,
    language: &str,
    applied: Option<&Value>,
) -> Vec<String> {
    let mut parameter = vec![
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[include]}}}),
        json!({"name":"filter","valueString":query}),
        json!({"name":"displayLanguage","valueCode":language}),
        json!({"name":"count","valueInteger":1000}),
    ];
    if applied.is_some() {
        parameter.push(json!({"name":"useSupplement","valueCanonical":SUPPLEMENT}));
    }
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let answer = execute(
        &catalog.view(applied.cloned().into_iter().collect(), &p),
        "ValueSet",
        "expand",
        &p,
    )
    .unwrap_or_else(|e| panic!("{include} '{query}': {e:?}"));
    answer["expansion"]["contains"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| r["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn sorted(mut codes: Vec<String>) -> Vec<String> {
    codes.sort();
    codes
}

/// Checks the rule for one selection. `native` is a word of the system's own names that
/// matches inside the selection; `renamed` are selected codes the supplement names, and
/// `outside` a code it names that the selection does not hold.
fn check(
    catalog: &Arc<Catalog>,
    system: &str,
    language: &str,
    include: Value,
    native: &str,
    renamed: &[&str],
    outside: &str,
) {
    let what = include.to_string();
    let what = &what[..what.len().min(160)];
    let named: Vec<&str> = renamed.iter().copied().chain([outside]).collect();
    let supplement = supplement(system, language, &named);

    let without = matches(catalog, &include, native, language, None);
    assert!(!without.is_empty(), "{what}: '{native}' matches nothing");
    assert!(
        without.len() < 1000,
        "{what}: '{native}' fills the page, so sets cannot be compared"
    );
    assert_eq!(
        matches(catalog, &include, "zusatzname", language, None),
        Vec::<String>::new(),
        "{what}: the supplement's word, supplement not applied"
    );

    // SNOMED CT keeps searching the edition's language; any other system searches the
    // supplement's language, which its own names are not in. RxNorm's names are searched
    // in English whatever the language (as FHIRsmith main's cs-rxnorm.js; the sqlite-v2
    // engine of FHIRsmith #405 searches them in the requested language only).
    let snomed = system == "http://snomed.info/sct";
    let english_names = system == "http://www.nlm.nih.gov/research/umls/rxnorm";
    assert_eq!(
        sorted(matches(
            catalog,
            &include,
            native,
            language,
            Some(&supplement)
        )),
        if snomed || english_names {
            sorted(without)
        } else {
            vec![]
        },
        "{what}: '{native}' with the supplement applied"
    );
    // The supplement's names, inside the selection only.
    assert_eq!(
        sorted(matches(
            catalog,
            &include,
            "zusatzname",
            language,
            Some(&supplement)
        )),
        if snomed {
            vec![]
        } else {
            sorted(renamed.iter().map(|c| c.to_string()).collect())
        },
        "{what}: the supplement's word with the supplement applied"
    );
}

#[test]
fn snomed_text_filter_searches_the_editions_language_only() {
    use synthetic::{ROOTS, SCT, build, code};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invented-sct.db");
    build(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
    let (root, range) = &ROOTS[0];
    let inside = [code(*range.start()), code(*range.start() + 1)];
    let inside: Vec<&str> = inside.iter().map(String::as_str).collect();
    let outside = code(*range.end() + 5000);
    // "gammatron" names one concept in seven.
    check(
        &catalog,
        SCT,
        "de",
        json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":code(*root)}]}),
        "gammatron",
        &inside,
        &outside,
    );
    let listed: Vec<Value> = (*range.start()..*range.start() + 40)
        .map(|id| json!({"code":code(id)}))
        .collect();
    check(
        &catalog,
        SCT,
        "de",
        json!({"system":SCT,"concept":listed}),
        "gammatron",
        &inside,
        &outside,
    );
}

#[test]
fn package_code_system_text_filter_searches_the_supplements_language() {
    const SYSTEM: &str = "urn:test:colours";
    let children: Vec<Value> = (0..30)
        .map(|n| json!({"code":format!("warm-{n}"),"display":format!("Warm shade {n}")}))
        .collect();
    let code_system = json!({"resourceType":"CodeSystem","url":SYSTEM,"version":"1",
        "status":"active","content":"complete","language":"en","hierarchyMeaning":"is-a",
        "concept":[
            {"code":"warm","display":"Warm colours","concept":children},
            {"code":"cold","display":"Cold colours","concept":[
                {"code":"cold-0","display":"Cold shade 0"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![code_system]).unwrap());
    for include in [
        json!({"system":SYSTEM,"filter":[{"property":"concept","op":"is-a","value":"warm"}]}),
        json!({"system":SYSTEM,"concept":[
            {"code":"warm-3"},{"code":"warm-4"},{"code":"warm-5"},{"code":"warm"}]}),
    ] {
        check(
            &catalog,
            SYSTEM,
            "de",
            include,
            "shade",
            &["warm-3", "warm-4"],
            "cold-0",
        );
    }
    check(
        &catalog,
        SYSTEM,
        "de",
        json!({"system":SYSTEM}),
        "shade",
        &["warm-3", "warm-4", "cold-0"],
        "no-such-code",
    );
}

fn pinned(file: &str) -> Arc<Catalog> {
    let dir = edition_files::fixtures_dir();
    edition_files::shared_catalog([dir.join(format!("{file}.db"))])
}

#[test]
#[ignore = "requires pinned RxNorm edition"]
fn rxnorm_text_filter_searches_english_names_and_the_supplements_language() {
    const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
    let catalog = pinned("rxnorm-03022026-disp");
    // 161 acetaminophen and 1191 aspirin are ingredients; 198440 is a clinical drug.
    check(
        &catalog,
        RXNORM,
        "de",
        json!({"system":RXNORM,"filter":[{"property":"TTY","op":"=","value":"IN"}]}),
        "acetaminophen",
        &["161", "1191"],
        "198440",
    );
    check(
        &catalog,
        RXNORM,
        "de",
        json!({"system":RXNORM,"concept":[
            {"code":"161"},{"code":"1191"},{"code":"5640"},{"code":"198440"}]}),
        "acetaminophen",
        &["161", "1191"],
        "104884",
    );
}

#[test]
#[ignore = "requires pinned LOINC edition"]
fn loinc_text_filter_searches_the_supplements_language() {
    const LOINC: &str = "http://loinc.org";
    let catalog = pinned("loinc-2.83-ko");
    // Esperanto: a language the edition has no names in.
    // 718-7 and 4548-4 are quantitative; 5778-6 (urine colour) is nominal.
    check(
        &catalog,
        LOINC,
        "eo",
        json!({"system":LOINC,"filter":[
            {"property":"SCALE_TYP","op":"=","value":"Qn"},
            {"property":"COMPONENT","op":"=","value":"Hemoglobin"}]}),
        "hemoglobin",
        &["718-7"],
        "5778-6",
    );
    check(
        &catalog,
        LOINC,
        "eo",
        json!({"system":LOINC,"concept":[
            {"code":"718-7"},{"code":"4548-4"},{"code":"2345-7"}]}),
        "hemoglobin",
        &["718-7", "4548-4"],
        "5778-6",
    );
}
