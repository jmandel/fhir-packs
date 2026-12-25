//! Answers that differed from FHIRsmith (task126/js-merged: #405 with upstream 4c4faac0) in
//! task 132's probe: the filters each provider understands, ECL result order, NDC and ICD-11
//! `$lookup` property order, SNOMED CT association and LOINC maps, code systems named
//! `url|version`, display choices among designations with uses, SNOMED CT retired displays
//! by language, expression normal forms. The edition tests run against the pinned editions
//! with cargo test --test answers_task132 -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::Catalog;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";

fn scratch(file: &str) -> PathBuf {
    edition_files::edition_dir().join(file)
}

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

fn expression(e: &fhirsmith_next::TxError) -> Option<String> {
    e.outcome()["issue"][0]["expression"][0]
        .as_str()
        .map(str::to_owned)
}

fn result(answer: &Value) -> bool {
    param(answer, "result")[0]["valueBoolean"]
        .as_bool()
        .unwrap()
}

fn text(answer: &Value, name: &str) -> String {
    let p = param(answer, name)[0];
    p.get("valueString")
        .or_else(|| p.get("valueUri"))
        .or_else(|| p.get("valueCode"))
        .and_then(Value::as_str)
        .unwrap()
        .to_owned()
}

fn compose(include: Value) -> Value {
    json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[include]}}})
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    json!({"name":name,(kind):value.into()})
}

/// validate.js checkDisplays on a code system resource: a display is a designation with no
/// use, `preferredForLanguage`, `designation-usage#display` or SNOMED CT's preferred term; with
/// no display in the requested language but another designation there, there is no known
/// display (NO_KNOWN_DISPLAY, an error listing those designations: upstream 66b25c2e); with a
/// display there, an error listing those.
#[test]
fn a_wrong_display_among_designations_with_uses_is_judged_by_display_designations() {
    let use_of = |system: &str, code: &str| json!({"system":system,"code":code});
    let cs = json!({"resourceType":"CodeSystem","url":"urn:test:dl","version":"1","status":"active",
        "content":"complete","language":"en","concept":[
        {"code":"syn","display":"En-syn","designation":[{"language":"fr","use":use_of(SCT,"900000000000013009"),"value":"Fr-syn"}]},
        {"code":"pref","display":"En-pref","designation":[{"language":"fr","use":use_of(SCT,"900000000000548007"),"value":"Fr-pref"}]},
        {"code":"dusage","display":"En-dusage","designation":[{"language":"fr","use":use_of("http://terminology.hl7.org/CodeSystem/designation-usage","display"),"value":"Fr-dusage"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    let check = |code: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                p("url", "valueUri", "urn:test:dl"),
                p("code", "valueCode", code),
                p("display", "valueString", "Wrong"),
                p("displayLanguage", "valueCode", "fr"),
            ],
        )
    };
    let answer = check("syn");
    assert!(!result(&answer), "{answer}");
    assert_eq!(
        issues(&answer),
        [("error".into(), "NO_KNOWN_DISPLAY".into())]
    );
    assert_eq!(
        text(&answer, "message"),
        "Wrong Display Name 'Wrong' for urn:test:dl#syn. There is no known display for this code (for the language(s) 'fr'), only the designation 'Fr-syn' (fr)"
    );
    for code in ["pref", "dusage"] {
        let answer = check(code);
        assert!(!result(&answer));
        assert_eq!(
            issues(&answer),
            [(
                "error".into(),
                "Display_Name_for__should_be_one_of__instead_of".into()
            )]
        );
        let shown = format!("Fr-{code}");
        assert_eq!(
            text(&answer, "message"),
            format!(
                "Wrong Display Name 'Wrong' for urn:test:dl#{code}. Valid display is '{shown}' (fr) (for the language(s) 'fr')"
            )
        );
    }
}

/// provider.js getCodeSystemProvider: a system written `url|version` is that version of the
/// code system; the value set of the code system (makeVsForCS) includes it by its url, so a
/// code given with the piped url is not in it, a coding of the url is; a version beside it
/// that differs is refused.
#[test]
fn a_code_system_named_url_bar_version_is_that_version() {
    let cs = |version: &str, concepts: Value| {
        json!({"resourceType":"CodeSystem","url":"urn:test:piped",
        "version":version,"status":"active","content":"complete","concept":concepts})
    };
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                cs("1", json!([{"code":"A","display":"Alpha"}])),
                cs(
                    "2",
                    json!([{"code":"A","display":"Alpha 2"},{"code":"C","display":"Gamma"}]),
                ),
            ],
        )
        .unwrap(),
    );
    let coding = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:piped|2"),
            p(
                "coding",
                "valueCoding",
                json!({"system":"urn:test:piped","code":"C"}),
            ),
        ],
    );
    assert!(result(&coding), "{coding}");
    assert_eq!(text(&coding, "version"), "2");
    let code = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:piped|2"),
            p("code", "valueCode", "C"),
        ],
    );
    assert!(!result(&code));
    assert_eq!(names(&code)[..3], ["version", "result", "system"]);
    assert_eq!(text(&code, "system"), "urn:test:piped|2");
    assert_eq!(text(&code, "display"), "Gamma");
    assert!(
        text(&code, "message")
            .starts_with("The provided code 'urn:test:piped|2#C' is not in the value set")
    );
    let refused = execute_with(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:piped|2"),
            p("version", "valueString", "1"),
            p("code", "valueCode", "C"),
        ],
    )
    .unwrap_err();
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (422, "Version inconsistent in urn:test:piped|2: 2 vs 1")
    );
    // a url|version naming a version that is not there: the prepare error, reported with the
    // coding's system and its code system's version (handlePrepareError)
    let missing = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:piped|9"),
            p(
                "coding",
                "valueCoding",
                json!({"system":"urn:test:piped","code":"A"}),
            ),
        ],
    );
    assert_eq!(
        issues(&missing),
        [("error".into(), "UNKNOWN_CODESYSTEM".into())]
    );
    assert_eq!(text(&missing, "system"), "urn:test:piped");
    assert_eq!(text(&missing, "version"), "2");
    // in a value set validation the same: found, not a member
    let vs = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            compose(json!({"system":"urn:test:piped"})),
            p("system", "valueUri", "urn:test:piped|1"),
            p("code", "valueCode", "A"),
        ],
    );
    assert!(!result(&vs));
    assert_eq!(text(&vs, "version"), "1");
    assert_eq!(text(&vs, "display"), "Alpha");
    assert_eq!(
        issues(&vs),
        [(
            "error".into(),
            "None_of_the_provided_codes_are_in_the_value_set_one".into()
        )]
    );
}

/// checkCodeableConcept `lookupVersion`: a code the resolved version lacks, found in the
/// coding's own version, has its version reported first.
#[test]
fn a_code_found_only_in_the_codings_version_lists_the_version_first() {
    let cs = |version: &str, concepts: Value| {
        json!({"resourceType":"CodeSystem","url":"urn:test:v",
        "version":version,"status":"active","content":"complete","concept":concepts})
    };
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                cs("1", json!([{"code":"A","display":"Alpha"}])),
                cs(
                    "2",
                    json!([{"code":"A","display":"Alpha 2"},{"code":"C","display":"Gamma"}]),
                ),
            ],
        )
        .unwrap(),
    );
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "urn:test:v"),
            p("version", "valueString", "1"),
            p(
                "coding",
                "valueCoding",
                json!({"system":"urn:test:v","code":"C","version":"2"}),
            ),
        ],
    );
    assert_eq!(names(&answer)[..2], ["version", "result"], "{answer}");
}

/// cs-ucum.js, cs-lang.js `doesFilter`: a filter the provider does not take is
/// FILTER_NOT_UNDERSTOOD, before the codes are listed; a BCP-47 component that must be there
/// says so in a validation's message.
#[test]
fn special_providers_refuse_filters_they_do_not_take() {
    let catalog = edition_files::empty_catalog();
    for (system, property, op, value) in [
        ("http://unitsofmeasure.org", "canonical", "in", "g.m-3"),
        ("urn:ietf:bcp:47", "region", "in", "US,GB"),
        ("urn:ietf:bcp:47", "language", "regex", "e.*"),
    ] {
        let refused = execute_with(
            &catalog,
            "ValueSet",
            "expand",
            vec![compose(
                json!({"system":system,"filter":[{"property":property,"op":op,"value":value}]}),
            )],
        )
        .unwrap_err();
        assert_eq!(refused.status, 422);
        assert_eq!(
            refused.message,
            format!("The filter \"{property} {op} {value}\" is not understood or supported")
        );
        let refused = execute_with(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                compose(
                    json!({"system":system,"filter":[{"property":property,"op":op,"value":value}]}),
                ),
                p("system", "valueUri", system),
                p("code", "valueCode", "en-US"),
            ],
        )
        .unwrap_err();
        assert_eq!(
            expression(&refused).as_deref(),
            Some("ValueSet.compose.include[0].filter[0]")
        );
    }
}

#[test]
fn a_bcp47_component_that_must_be_there_is_the_reason() {
    let catalog = edition_files::empty_catalog();
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            compose(
                json!({"system":"urn:ietf:bcp:47","filter":[{"property":"variant","op":"exists","value":"true"}]}),
            ),
            p("system", "valueUri", "urn:ietf:bcp:47"),
            p("code", "valueCode", "sr-Latn-RS"),
        ],
    );
    assert!(
        text(&answer, "message").starts_with(
            "The language code sr-Latn-RS does not contain a variant, and it is required; "
        ),
        "{answer}"
    );
}

fn sct() -> Arc<Catalog> {
    edition_files::shared_catalog([edition("sct-intl-20260701-lo")])
}

fn ecl(catalog: &Arc<Catalog>, expression: &str, count: i64) -> Value {
    run(
        catalog,
        "ValueSet",
        "expand",
        vec![
            compose(
                json!({"system":SCT,"filter":[{"property":"constraint","op":"=","value":expression}]}),
            ),
            p("count", "valueInteger", count),
        ],
    )
}

/// sqlite-v2 dialects.js `snomed.filter`: a property neither the dialect nor the catalog has
/// (`parent`, `expression`) and an operator a property does not take is FILTER_NOT_UNDERSTOOD;
/// a validation reports it at the filter, and so for `concept regex` (validate.js
/// prepareConceptSet leaves only concept is-a and descendent-of to the evaluation).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn snomed_ct_refuses_the_filters_its_provider_does_not_take() {
    let catalog = sct();
    for (property, op, value) in [
        ("parent", "=", "73211009"),
        ("expression", "=", "<< 73211009"),
        ("concept", "regex", "7321.*"),
    ] {
        let refused = execute_with(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                compose(
                    json!({"system":SCT,"filter":[{"property":property,"op":op,"value":value}]}),
                ),
                p("system", "valueUri", SCT),
                p("code", "valueCode", "46635009"),
            ],
        )
        .unwrap_err();
        assert_eq!(
            refused.message,
            format!("The filter \"{property} {op} {value}\" is not understood or supported")
        );
        assert_eq!(
            expression(&refused).as_deref(),
            Some("ValueSet.compose.include[0].filter[0]")
        );
    }
}

/// engine.js `_eclOrdered`: an OR lists its left operand's codes first in its order, `<<! X`
/// X then its children in release order, `<! X` the children in release order, a filter,
/// refinement or history supplement its base's order (base before added history concepts).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn ecl_results_are_in_the_order_of_their_parts() {
    let catalog = sct();
    let or = codes(&ecl(&catalog, "<< 22298006 OR << 57054005", 3));
    assert_eq!(or[0], "22298006");
    assert_ne!(or[1], "57054005");
    let filtered = codes(&ecl(&catalog, "<< 73211009 {{ C active = true }}", 2));
    assert_eq!(filtered[0], "73211009");
    let refined = codes(&ecl(&catalog, "<< 73211009 : 363698007 = 113331007", 2));
    assert_eq!(refined[0], "73211009");
    let history = codes(&ecl(&catalog, "<< 22298006 {{ +HISTORY-MIN }}", 4));
    assert_eq!(history[0], "22298006");
    let children = codes(&ecl(&catalog, "<<! 73211009", 3));
    assert_eq!(children[0], "73211009");
    // (ECL 2 description type tokens)
    let typed = ecl(
        &catalog,
        "<< 73211009 {{ D term = \"diabetes\", type = syn }}",
        1,
    );
    assert_eq!(codes(&typed), ["73211009"]);
}

/// snomed.js getTranslations: an association map does not translate backwards, gives the
/// reference set's rows in their order, and is the edition the url names (the default for
/// the bare url) whatever the coding's version.
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn snomed_ct_association_maps_translate_forwards_in_row_order() {
    let catalog = sct();
    let url = format!("{SCT}?fhir_cm=900000000000530003");
    let forwards = run(
        &catalog,
        "ConceptMap",
        "translate",
        vec![
            p("url", "valueUri", url.clone()),
            json!({"name":"sourceCoding","valueCoding":{"system":SCT,"code":"109006"}}),
        ],
    );
    let targets: Vec<_> = param(&forwards, "match")
        .iter()
        .map(|m| {
            m["part"]
                .as_array()
                .unwrap()
                .iter()
                .find(|q| q["name"] == "concept")
                .unwrap()["valueCoding"]["code"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(targets, ["53467004", "37868008"]);
    let backwards = run(
        &catalog,
        "ConceptMap",
        "translate",
        vec![
            p(
                "url",
                "valueUri",
                format!("{SCT}?fhir_cm=900000000000526001"),
            ),
            json!({"name":"targetCoding","valueCoding":{"system":SCT,"code":"86323000"}}),
        ],
    );
    assert!(!result(&backwards), "{backwards}");
    assert!(param(&backwards, "match").is_empty());
}

/// SNOMED CT: a retired description is one of the requested languages only; a display in
/// another language is a wrong display. (sct-nl: 'suikerziekte' is an inactive Dutch term)
#[test]
#[ignore = "requires pinned SNOMED Netherlands edition"]
fn a_retired_snomed_ct_display_is_one_in_the_requested_language() {
    let catalog = edition_files::shared_catalog([edition("sct-nl-20260930-lo")]);
    let check = |display: &str, language: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                p("url", "valueUri", SCT),
                p(
                    "version",
                    "valueString",
                    "http://snomed.info/sct/11000146104",
                ),
                p("code", "valueCode", "73211009"),
                p("display", "valueString", display),
                p("displayLanguage", "valueCode", language),
            ],
        )
    };
    let retired = check("suikerziekte", "nl");
    assert_eq!(issues(&retired)[0].1, "INACTIVE_DISPLAY_FOUND");
    // every active description, in any language, once
    assert!(text(&retired, "message").ends_with("The correct display is one of Diabetes mellitus,diabetes mellitus,diabetes,DM - Diabetes mellitus,Diabetes mellitus (disorder),diabetes mellitus (aandoening)"), "{retired}");
    let other = check("suikerziekte", "en");
    assert_eq!(
        issues(&other)[0].1,
        "Display_Name_for__should_be_one_of__instead_of"
    );
}

/// sqlite-v2 snomed.js: the code as written is in its normal form only when it is the code
/// the expression renders to (a status prefix, spaces are not).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn an_expression_written_otherwise_reports_its_normal_form() {
    let catalog = sct();
    for (code, normal) in [
        ("=== 22298006", "22298006"),
        ("73211009 + 22298006", "73211009+22298006"),
    ] {
        let answer = run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![p("url", "valueUri", SCT), p("code", "valueCode", code)],
        );
        assert_eq!(text(&answer, "normalized-code"), normal);
        assert_eq!(issues(&answer)[0].1, "CODE_NOT_IN_NORMAL_FORM");
    }
    // an expression the concept model refuses: unknown, with the reason as diagnostics
    let refused = execute_with(
        &catalog,
        "CodeSystem",
        "subsumes",
        vec![
            p("system", "valueUri", SCT),
            p("codeA", "valueCode", "22298006:363698007=17621005"),
            p("codeB", "valueCode", "22298006"),
        ],
    )
    .unwrap_err();
    assert_eq!(refused.status, 404);
    assert!(
        refused
            .message
            .starts_with("Unknown code '22298006:363698007=17621005'"),
        "{}",
        refused.message
    );
    assert_eq!(expression(&refused).as_deref(), Some("codeA"));
    // in the implicit value set of all of SNOMED CT the reason is an information issue
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", format!("{SCT}?fhir_vs")),
            p("system", "valueUri", SCT),
            p("code", "valueCode", "22298006:363698007=17621005"),
        ],
    );
    assert_eq!(
        issues(&answer)
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<Vec<_>>(),
        ["error", "information", "error"]
    );
    assert!(!text(&answer, "message").contains("Not a valid expression"));
}

fn loinc() -> Arc<Catalog> {
    edition_files::shared_catalog([edition("loinc-2.83-ko"), edition("loinc-2.82")])
}

/// sqlite-v2 compile.js literalKeys: a property value matches whatever its case.
#[test]
#[ignore = "requires pinned LOINC and RxNorm editions"]
fn literal_filter_values_match_whatever_their_case() {
    let rx = edition_files::shared_catalog([edition("rxnorm-03022026-disp")]);
    let count = |catalog: &Arc<Catalog>, include: Value| {
        run(
            catalog,
            "ValueSet",
            "expand",
            vec![compose(include), p("count", "valueInteger", 0)],
        )["expansion"]["total"]
            .clone()
    };
    let upper = count(
        &rx,
        json!({"system":RXNORM,"filter":[{"property":"TTY","op":"=","value":"BN"}]}),
    );
    assert_eq!(
        count(
            &rx,
            json!({"system":RXNORM,"filter":[{"property":"tty","op":"=","value":"bn"}]})
        ),
        upper
    );
    // RxNorm: cs-rxnorm.js doesFilter
    for (property, op, value) in [
        ("TTY", "regex", "S.*"),
        ("TTY", "exists", "true"),
        ("has_ingredient", "=", "161"),
        ("concept", "is-a", "161"),
    ] {
        let refused = execute_with(
            &rx,
            "ValueSet",
            "expand",
            vec![compose(
                json!({"system":RXNORM,"filter":[{"property":property,"op":op,"value":value}]}),
            )],
        )
        .unwrap_err();
        assert_eq!(
            refused.message,
            format!("The filter \"{property} {op} {value}\" is not understood or supported")
        );
    }
    let ln = loinc();
    let exact = count(
        &ln,
        json!({"system":LOINC,"filter":[{"property":"EXAMPLE_UCUM_UNITS","op":"=","value":"mg/dL"}]}),
    );
    let folded = count(
        &ln,
        json!({"system":LOINC,"filter":[{"property":"EXAMPLE_UCUM_UNITS","op":"=","value":"MG/DL"}]}),
    );
    assert_eq!(exact, folded);
}

/// LOINC's maps (sqlite-v2 provider.js): answered by the code system, the translated concept
/// first in either direction; every release has them; an implicit value set of another
/// release names no version in its include (buildKnownValueSet).
#[test]
#[ignore = "requires pinned LOINC editions"]
fn loinc_maps_and_value_sets_are_as_the_provider_builds_them() {
    let catalog = loinc();
    let reverse = run(
        &catalog,
        "ConceptMap",
        "translate",
        vec![
            p("url", "valueUri", "http://loinc.org/cm/sct"),
            json!({"name":"targetCoding","valueCoding":{"system":SCT,"code":"84698008"}}),
        ],
    );
    let first = param(&reverse, "match")[0]["part"][0]["name"].clone();
    assert_eq!(first, "concept", "{reverse}");
    let older = run(
        &catalog,
        "ConceptMap",
        "translate",
        vec![
            p("url", "valueUri", "http://loinc.org/cm/sct"),
            p("conceptMapVersion", "valueString", "2.82"),
            p("system", "valueUri", LOINC),
            p("code", "valueCode", "LP100019-1"),
        ],
    );
    assert_eq!(text(&older, "used-system"), "http://loinc.org|2.82");
    assert!(!result(&older));
    let list = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p("url", "valueUri", "http://loinc.org/vs/LL360-9"),
            p("valueSetVersion", "valueString", "2.82"),
        ],
    );
    assert_eq!(
        list["expansion"]["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == "used-codesystem")
            .unwrap()["valueUri"],
        "http://loinc.org|2.83"
    );
}

/// cs-ndc.js extendLookup: its own properties in a fixed order, then a package's FDA rows
/// before its product's, in the order the importer adds them; cs-icd11.js: notSelectable
/// after the class kind; CODE_NOT_IN_NORMAL_FORM before the other issues (validate.js check);
/// cs-icd11.js doesFilter: only concept is-a and descendent-of.
#[test]
#[ignore = "requires the converted NDC and ICD-11 editions"]
fn ndc_and_icd11_answer_in_their_providers_order() {
    let ndc = edition_files::shared_catalog([scratch("ndc-20261117-t1.db")]);
    let lookup = run(
        &ndc,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", "http://hl7.org/fhir/sid/ndc"),
            p("code", "valueCode", "10006000101"),
        ],
    );
    let props: Vec<_> = param(&lookup, "property")
        .iter()
        .map(|q| q["part"][0]["valueCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        props,
        [
            "inactive",
            "code-type",
            "synonym",
            "description",
            "product",
            "active",
            "trade-name",
            "company",
            "category",
            "marketing_start_date",
            "marketing_end_date",
            "sample",
            "ndc_exclude_flag",
            "spl_id",
            "listing_expiration_date"
        ]
    );
    let icd = edition_files::shared_catalog([scratch("icd11-icf-2026-01-t1.db")]);
    let lookup = run(
        &icd,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", "http://id.who.int/icd/release/11/icf"),
            p("code", "valueCode", "567313968"),
        ],
    );
    let props: Vec<_> = param(&lookup, "property")
        .iter()
        .map(|q| q["part"][0]["valueCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        props[..4],
        ["inactive", "code", "classKind", "notSelectable"]
    );
    let mms = edition_files::shared_catalog([scratch("icd11-mms-2026-01-t1.db")]);
    let answer = run(
        &mms,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", "http://id.who.int/icd/release/11/mms"),
            p("code", "valueCode", "CA40.0"),
        ],
    );
    assert_eq!(issues(&answer)[0].1, "CODE_NOT_IN_NORMAL_FORM");
    let refused = execute_with(&mms, "ValueSet", "expand", vec![
        compose(json!({"system":"http://id.who.int/icd/release/11/mms","filter":[{"property":"parent","op":"=","value":"BA41"}]}))]).unwrap_err();
    assert_eq!(
        refused.message,
        "The filter \"parent = BA41\" is not understood or supported"
    );
}

/// A code an ICD-11 filter include does not select is named as the classification writes it;
/// an expression, which no filter selects, by its canonical code, the entity ids (cs-icd11.js
/// filterCheck: `this.code(concept)`; sqlite-v2/icd11.js _filterLocate).
#[test]
#[ignore = "requires the converted ICD-11 editions"]
fn icd11_filter_rejection_names_an_expression_by_its_entity_ids() {
    let mms = edition_files::shared_catalog([scratch("icd11-mms-2026-01-t1.db")]);
    let system = "http://id.who.int/icd/release/11/mms";
    let check = |code: &str| {
        run(
            &mms,
            "ValueSet",
            "validate-code",
            vec![
                compose(
                    json!({"system":system,"filter":[{"property":"concept","op":"is-a","value":"135352227"}]}),
                ),
                p("system", "valueUri", system),
                p("code", "valueCode", code),
            ],
        )
    };
    let plain = check("BA00");
    assert!(!result(&plain));
    assert!(
        text(&plain, "message").starts_with("'BA00' is not in the value set; "),
        "{plain}"
    );
    let expression = check("1A00&XN8P1");
    assert!(!result(&expression));
    assert!(
        text(&expression, "message").starts_with("'257068234&194483911' is not in the value set; "),
        "{expression}"
    );
}

/// A single concept written `<<< X` is the concept X for everything but its code `<<<X`: its
/// display, designations (retired ones too) and properties are X's (sqlite-v2 snomed.js, the
/// expression context's `answer`, upstream 4a524b60).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn a_subsumed_concept_answers_as_the_concept() {
    let catalog = sct();
    let lookup = |code: &str| {
        run(
            &catalog,
            "CodeSystem",
            "lookup",
            vec![p("system", "valueUri", SCT), p("code", "valueCode", code)],
        )
    };
    let (sub, plain) = (
        lookup("<<< 22298006 |Myocardial infarction|"),
        lookup("22298006"),
    );
    assert_eq!(text(&sub, "code"), "<<< 22298006 |Myocardial infarction|");
    assert_eq!(text(&sub, "display"), "Myocardial infarction");
    assert_eq!(param(&sub, "designation"), param(&plain, "designation"));
    assert!(
        param(&sub, "designation")
            .iter()
            .any(|d| d["part"].to_string().contains("\"inactive\""))
    );
    assert_eq!(param(&sub, "property"), param(&plain, "property"));
    let validate = |code: &str, display: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                p("url", "valueUri", SCT),
                p("code", "valueCode", code),
                p("display", "valueString", display),
            ],
        )
    };
    let right = validate("<<< 22298006 |Myocardial infarction|", "Heart attack");
    assert_eq!(param(&right, "result")[0]["valueBoolean"], true);
    assert_eq!(text(&right, "normalized-code"), "<<<22298006");
    assert_eq!(text(&right, "display"), "Myocardial infarction");
    assert_eq!(issues(&right)[0].1, "CODE_NOT_IN_NORMAL_FORM");
    // the rendered expression is not one of its displays
    let rendered = validate("<<<22298006", "<<<22298006|Myocardial infarction|");
    assert_eq!(param(&rendered, "result")[0]["valueBoolean"], false);
    assert!(text(&rendered, "message").contains("one of 12 choices"));
    // an expansion that lists it gives X's display
    let expansion = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![compose(
            json!({"system":SCT,"concept":[{"code":"<<<22298006"}]}),
        )],
    );
    assert_eq!(
        expansion["expansion"]["contains"][0]["display"],
        "Myocardial infarction"
    );
}

/// A refined expression in a value set: a listed code is the code as written or its normal
/// form, and an exclude that leaves it out leaves the include's normal-form report
/// (validate.js checkConceptSet, otherFormMatch); an expansion lists no properties of it
/// (sqlite-v2 snomed.js _nativeAnswer `properties`); `$lookup` gives the focus concept's own
/// attributes, then the refinement's (_nativeLookup).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn a_refined_expression_in_value_sets_and_lookup() {
    let catalog = sct();
    let written = "<<<22298006:363698007=74281007";
    let normal = "<<<22298006:{363698007=74281007}";
    let check = |vs: Value, code: &str| {
        run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":vs}}),
                json!({"name":"coding","valueCoding":{"system":SCT,"code":code}}),
            ],
        )
    };
    let listed = |code: &str| json!({"include":[{"system":SCT,"concept":[{"code":code}]}]});
    for (vs, code, result, normalized) in [
        (listed(written), written, true, false),
        (listed(normal), written, true, false),
        (listed(written), normal, false, false),
        (
            json!({"include":[{"system":SCT}],"exclude":[{"system":SCT,"concept":[{"code":normal}]}]}),
            written,
            false,
            true,
        ),
        (
            json!({"include":[{"system":SCT}],"exclude":[{"system":SCT,"concept":[{"code":written}]}]}),
            written,
            false,
            true,
        ),
    ] {
        let answer = check(vs.clone(), code);
        assert_eq!(
            param(&answer, "result")[0]["valueBoolean"],
            result,
            "{vs} {code}: {answer}"
        );
        assert_eq!(
            !param(&answer, "normalized-code").is_empty(),
            normalized,
            "{vs} {code}: {answer}"
        );
    }
    let expansion = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            compose(json!({"system":SCT,"concept":[{"code":written}]})),
            p("property", "valueString", "*"),
        ],
    );
    assert!(
        expansion["expansion"]["contains"][0]
            .get("extension")
            .is_none(),
        "{expansion}"
    );
    let lookup = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", "128241005:{363698007=181268008}"),
        ],
    );
    let attributes: Vec<(&str, &str)> = param(&lookup, "property")
        .iter()
        .filter_map(|p| {
            let code = p["part"][0]["valueCode"].as_str()?;
            code.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| (code, p["part"][1]["valueCode"].as_str().unwrap()))
        })
        .collect();
    assert_eq!(
        attributes,
        [
            ("363698007", "10200004"),
            ("116676008", "409774005"),
            ("363698007", "181268008")
        ]
    );
}

/// An ICD-11 expression's one designation is labelled with the language its text is in, the
/// display designation's (the file's default language), not the one asked for: a request for
/// `es` is answered in English, with the warning that there is no display in `es` (sqlite-v2
/// icd11.js `_expressionDisplayOf`, JS 61a8b4c6).
#[test]
#[ignore = "requires the converted ICD-11 editions"]
fn an_icd11_expression_is_labelled_with_the_language_of_its_text() {
    let mms = edition_files::shared_catalog([scratch("icd11-mms-2026-01-t1.db")]);
    let answer = run(
        &mms,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", "http://id.who.int/icd/release/11/mms"),
            p("code", "valueCode", "1A00&XN8P1"),
            p("displayLanguage", "valueCode", "es"),
        ],
    );
    assert_eq!(
        text(&answer, "display"),
        "Cholera [Vibrio cholerae O1, biovar cholerae]"
    );
    let designations = param(&answer, "designation");
    assert_eq!(designations.len(), 1, "{answer}");
    let language = designations[0]["part"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "language")
        .unwrap()["valueCode"]
        .clone();
    assert_eq!(language, "en");
    assert!(
        text(&answer, "warning").starts_with("There is no display in the language 'es'"),
        "{answer}"
    );
}

/// SNOMED CT `concept in R` (the test edition, 20250909): a reference set of concepts gives
/// its members; a language reference set, whose members are descriptions, is refused as the
/// request's fault (400 `invalid`), as ECL `^` refuses it; `concept = R` is R itself. A
/// validation reports such a filter as not understood (validate.js `doesFilter`; JS 70500b19).
#[test]
#[ignore = "requires the SNOMED CT test edition"]
fn concept_in_a_reference_set_of_descriptions_is_refused() {
    let catalog = edition_files::shared_catalog([scratch("sct-test-20250909.db")]);
    let expand = |filter: Value| {
        execute_with(
            &catalog,
            "ValueSet",
            "expand",
            vec![compose(json!({"system":SCT,"filter":[filter]}))],
        )
    };
    let codes = |answer: Value| -> Vec<String> {
        let mut out: Vec<String> = answer["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap().to_owned())
            .collect();
        out.sort();
        out
    };
    assert_eq!(
        codes(expand(json!({"property":"concept","op":"in","value":"1000901000003102"})).unwrap()),
        ["262797004", "262798009"]
    );
    assert_eq!(
        codes(expand(json!({"property":"concept","op":"=","value":"1000601000003105"})).unwrap()),
        ["1000601000003105"]
    );
    for (prop, value) in [
        ("concept", "1000601000003105"),
        ("concept", "1000901000003102,1000601000003105"),
        ("code", "1000601000003105"),
    ] {
        let refused = expand(json!({"property":prop,"op":"in","value":value})).unwrap_err();
        assert_eq!((refused.status, refused.code.as_str()), (422, "invalid"));
        assert_eq!(
            refused.message,
            "The members of reference set 1000601000003105 aren't concepts (a language reference set's members are descriptions), so concept in can't be evaluated for it"
        );
    }
    let ecl =
        expand(json!({"property":"constraint","op":"=","value":"^ 1000601000003105"})).unwrap_err();
    assert!(
        ecl.message.contains(
            "The members of reference set 1000601000003105 are descriptions, not concepts, so ^ cannot be evaluated for it"
        ),
        "{}",
        ecl.message
    );
    let validation = execute_with(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            compose(
                json!({"system":SCT,"filter":[{"property":"concept","op":"in","value":"1000601000003105"}]}),
            ),
            p("system", "valueUri", SCT),
            p("code", "valueCode", "1000601000003105"),
        ],
    )
    .unwrap_err();
    assert_eq!(validation.status, 422);
    assert_eq!(
        validation.message,
        "The members of reference set 1000601000003105 aren't concepts (a language reference set's members are descriptions), so concept in can't be evaluated for it"
    );
}
