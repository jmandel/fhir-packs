//! Task 115: answers of the public demo's query catalog that differed from FHIRsmith's
//! sqlite-v2 engine on the same edition files. Run against the pinned editions with
//! cargo test --test catalog_findings -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const PREFERRED: &str = "preferredForLanguage";

fn edition_path(file: &str) -> PathBuf {
    let dir = edition_files::fixtures_dir();
    dir.join(format!("{file}.db"))
}

fn expand(catalog: &Arc<Catalog>, additional: Vec<Value>, params: Vec<Value>) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":params});
    let view = catalog.view(additional, &p);
    execute(&view, "ValueSet", "expand", &p).unwrap()
}

fn codes(answer: &Value) -> Vec<String> {
    let mut codes: Vec<String> = answer["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap().to_owned())
        .collect();
    codes.sort();
    codes
}

fn concept<'a>(answer: &'a Value, code: &str) -> &'a Value {
    answer["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == code)
        .unwrap()
}

fn designations(c: &Value) -> Vec<(String, String, String)> {
    c["designation"]
        .as_array()
        .map(|ds| {
            ds.iter()
                .map(|d| {
                    (
                        d["language"].as_str().unwrap_or("").to_owned(),
                        d["use"]["code"].as_str().unwrap_or("").to_owned(),
                        d["value"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn used_supplements(answer: &Value) -> Vec<Value> {
    answer["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "used-supplement")
        .cloned()
        .collect()
}

/// A compose's `inactive = false` leaves out the inactive codes it takes from a code system,
/// not those of a value set it imports, which FHIRsmith expands on its own with its own compose
/// (tx/workers/expand.js includeCodes / importValueSet; excludeInactives(source)).
#[test]
#[ignore = "requires pinned RxNorm edition"]
fn compose_inactive_false_does_not_reach_into_an_imported_value_set() {
    let catalog = edition_files::shared_catalog([edition_path("rxnorm-03022026-disp")]);
    // the branded drugs of one ingredient: 1037274 (active) and 1037263 (obsolete)
    let helper = json!({"resourceType":"ValueSet","url":"urn:test:sbd","status":"active",
        "compose":{"include":[{"system":RXNORM,"filter":[
            {"property":"TTY","op":"=","value":"SBD"},
            {"property":"has_ingredient","op":"=","value":"CUI:545880"}]}]}});
    let outer = |include: Value| {
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"inactive":false,"include":[include]}}})
    };
    let imported = expand(
        &catalog,
        vec![helper.clone()],
        vec![outer(json!({"valueSet":["urn:test:sbd"]}))],
    );
    assert_eq!(codes(&imported), ["1037263", "1037274"]);
    assert_eq!(concept(&imported, "1037263")["inactive"], true);
    // codes of the include's own code system, only tested against the import: left out
    let filtered = expand(
        &catalog,
        vec![helper],
        vec![outer(json!({"system":RXNORM,"valueSet":["urn:test:sbd"]}))],
    );
    assert_eq!(codes(&filtered), ["1037274"]);
}

/// SNOMED CT `concept generalizes X` is X's ancestors without X, as FHIRsmith's SNOMED CT
/// dialect (tx/sqlite-v2/dialects.js generalizesExcludesSelf; cs-snomed.js
/// filterGeneralizes(id, false)).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn snomed_generalizes_leaves_out_the_concept_itself() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20250201-lo")]);
    let answer = expand(
        &catalog,
        vec![],
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":SCT,"filter":[
                {"property":"concept","op":"generalizes","value":"44054006"}]}]}}}),
        ],
    );
    let codes = codes(&answer);
    assert!(!codes.contains(&"44054006".to_owned()));
    assert!(codes.contains(&"73211009".to_owned()));
    assert!(codes.contains(&"138875005".to_owned()));
}

/// A global LOINC language pack in the shape of the Uzbek one: its language is `en`, it
/// gives 14744-7 another English display and an Uzbek designation.
fn language_pack() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:loinc-pack","version":"1","status":"active",
        "content":"supplement","supplements":LOINC,"language":"en",
        "concept":[{"code":"14744-7","display":"Glucose [Moles/volume] in Cerebral spinal fluid",
            "designation":[{"language":"uz","value":"Likvorda glyukoza miqdori"}]}]})
}

/// The designation a display language chooses as the display is not listed again
/// (tx/workers/expand.js #addDetails, `t !== pref`); a supplement's display is a display
/// designation, `preferredForLanguage`, listed before the supplement's designations
/// (tx/cs/cs-api.js _listSupplementDesignations); `*` asks for no language, so a global
/// supplement whose designations are not listed is not reported as used.
#[test]
#[ignore = "requires pinned LOINC 2.83 edition"]
fn display_language_designations_and_supplement_displays_as_fhirsmith() {
    let catalog = Arc::new(
        Catalog::load(vec![edition_path("loinc-2.83-ko")], vec![language_pack()])
            .unwrap()
            .with_global_supplements(&["urn:test:loinc-pack".into()])
            .unwrap(),
    );
    let vs = |code: &str| {
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":LOINC,"concept":[{"code":code}]}]}}})
    };
    let ask = |code: &str, language: &str, designations: bool| {
        let mut p = vec![
            vs(code),
            json!({"name":"displayLanguage","valueCode":language}),
        ];
        if designations {
            p.push(json!({"name":"includeDesignations","valueBoolean":true}));
        }
        expand(&catalog, vec![], p)
    };

    // a LOINC part in Dutch: the Dutch part name is the display, and not a designation
    let part = ask("LP14635-4", "nl-NL,de-DE;q=0.8", true);
    let c = concept(&part, "LP14635-4");
    assert_eq!(c["display"], "glucose");
    let listed = designations(c);
    assert!(!listed.iter().any(|(l, _, _)| l == "nl-NL"));
    assert!(listed.contains(&("en-US".into(), PREFERRED.into(), "Glucose".into())));

    // en: the pack's English display; LOINC's own stays listed as en-US
    let en = ask("14744-7", "en", true);
    let c = concept(&en, "14744-7");
    assert_eq!(
        c["display"],
        "Glucose [Moles/volume] in Cerebral spinal fluid"
    );
    let listed = designations(c);
    assert!(!listed.iter().any(|(l, _, _)| l == "en"));
    assert!(listed.contains(&(
        "en-US".into(),
        PREFERRED.into(),
        "Glucose [Moles/volume] in Cerebrospinal Fluid".into()
    )));

    // en-US: LOINC's display; the pack's display listed as a preferredForLanguage designation
    // in the pack's language, before the pack's Uzbek designation
    let us = ask("14744-7", "en-US", true);
    let c = concept(&us, "14744-7");
    assert_eq!(
        c["display"],
        "Glucose [Moles/volume] in Cerebrospinal Fluid"
    );
    let listed = designations(c);
    let pack_display = (
        "en".to_owned(),
        PREFERRED.to_owned(),
        "Glucose [Moles/volume] in Cerebral spinal fluid".to_owned(),
    );
    let at = listed.iter().position(|d| *d == pack_display).unwrap();
    let uz = listed.iter().position(|(l, _, _)| l == "uz").unwrap();
    assert!(at < uz);

    // uz: the Uzbek designation is the display, and not listed
    let uz = ask("14744-7", "uz", true);
    let c = concept(&uz, "14744-7");
    assert_eq!(c["display"], "Likvorda glyukoza miqdori");
    assert!(!designations(c).iter().any(|(l, _, _)| l == "uz"));
    assert_eq!(used_supplements(&uz).len(), 1);

    // `*`, no designations: LOINC's display, and the pack is not reported
    let any = ask("14744-7", "*", false);
    assert_eq!(
        concept(&any, "14744-7")["display"],
        "Glucose [Moles/volume] in Cerebrospinal Fluid"
    );
    assert!(used_supplements(&any).is_empty());
}

/// An exclude of a whole edition is checked in bulk: the same codes are left out as one by
/// one (a concept of both editions, an inactive and an active US-only concept).
#[test]
#[ignore = "requires pinned SNOMED International and US editions"]
fn whole_edition_exclude_leaves_out_the_codes_it_has() {
    let catalog = edition_files::shared_catalog([
        edition_path("sct-intl-20250201-lo"),
        edition_path("sct-us-20250901-lo"),
    ]);
    let us = "http://snomed.info/sct/731000124108/version/20250901";
    let intl = "http://snomed.info/sct/900000000000207008/version/20250201";
    let listed = ["404684003", "101000124104", "1360036002", "73211009"];
    let exclude = |exclude: Value| {
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":SCT,"version":us,
                "concept":listed.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()}],
            "exclude":[exclude]}}})
    };
    let whole = expand(
        &catalog,
        vec![],
        vec![
            exclude(json!({"system":SCT,"version":intl})),
            json!({"name":"count","valueInteger":10}),
        ],
    );
    assert_eq!(codes(&whole), ["101000124104", "1360036002"]);
}
