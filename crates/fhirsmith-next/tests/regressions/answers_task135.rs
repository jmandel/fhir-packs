//! Task 135: what the recorded IG publisher traffic showed to be slow, made cheaper with the
//! answers unchanged. A compose's `inactive = false` reads only the listed codes' status (not
//! their designations and properties), whatever the display language; a validation finds the
//! listed codes an edition lacks once per installed value set and include; an ECL `[0..n]`
//! refinement `attr = *` reads only the concepts that have a link of the attribute. The edition
//! tests run against the pinned editions with cargo test --test answers_task135 -- --ignored
use crate::common::editions as edition_files;
use crate::common::fhir::{codes, run};
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    json!({"name":name,(kind):value.into()})
}

fn concepts(codes: &[&str]) -> Value {
    codes.iter().map(|c| json!({"code": c})).collect()
}

/// An inline value set listing active and inactive SNOMED CT concepts with `inactive =
/// false`: the inactive ones are left out and the rest listed as without the flag, with and
/// without a display language (the status is read on its own; the rows' displays,
/// designations and properties are those of the same expansion without `inactive`).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn inactive_false_leaves_out_the_inactive_listed_codes_in_any_display_language() {
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    // 100005 and 105000 are inactive in the edition, the others active
    let listed = [
        "22298006",
        "100005",
        "38341003",
        "105000",
        "74400008",
        "195967001",
    ];
    let active = ["22298006", "38341003", "74400008", "195967001"];
    for language in [None, Some("en"), Some("en-GB"), Some("de")] {
        for designations in [false, true] {
            let expand = |codes: &[&str], inactive: Option<bool>| {
                let mut compose = json!({"include": [{"system": SCT, "concept": concepts(codes)}]});
                if let Some(flag) = inactive {
                    compose["inactive"] = flag.into();
                }
                let mut params = vec![p(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active","compose":compose}),
                )];
                if let Some(language) = language {
                    params.push(p("displayLanguage", "valueCode", language));
                }
                if designations {
                    params.push(p("includeDesignations", "valueBoolean", true));
                }
                run(&catalog, "ValueSet", "expand", params)
            };
            let filtered = expand(&listed, Some(false));
            assert_eq!(codes(&filtered), active, "{language:?}: {filtered}");
            let plain = expand(&active, None);
            assert_eq!(
                filtered["expansion"]["contains"], plain["expansion"]["contains"],
                "{language:?} {designations}"
            );
            assert_eq!(
                filtered["expansion"]["total"], plain["expansion"]["total"],
                "{language:?} {designations}"
            );
            // without the flag the inactive codes stay
            assert_eq!(codes(&expand(&listed, None)), listed);
        }
    }
}

/// An installed value set with two includes of SNOMED CT, each listing codes: a validation
/// names the code the edition lacks in the include that lists it, on the first request and
/// again on the next (each include's list is found once and kept by the value set and the
/// include's place: the second include is not given the first's).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn a_validation_names_the_listed_codes_the_edition_lacks_in_each_include() {
    let url = "http://example.org/fhir/ValueSet/two-lists";
    let catalog = Arc::new(
        Catalog::load(
            vec![edition("sct-intl-20260701-lo")],
            vec![
                json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active",
                "compose":{"include":[
                    {"system":SCT,"concept":concepts(&["22298006","38341003"])},
                    {"system":SCT,"concept":concepts(&["74400008","999999999999"])},
                    {"system":SCT,"concept":concepts(&["195967001","888888888888"])}]}}),
            ],
        )
        .unwrap(),
    );
    let validate = |code: &str| {
        run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                p("url", "valueUri", url),
                p("system", "valueUri", SCT),
                p("code", "valueCode", code),
            ],
        )
        .to_string()
    };
    // (a code outside the value set: the result names why the value set is not valid)
    let first = validate("404684003");
    for missing in ["999999999999", "888888888888"] {
        assert!(
            first.contains(&format!("includes the code '{missing}'")),
            "{missing}: {first}"
        );
    }
    assert!(!first.contains("includes the code '74400008'"), "{first}");
    for code in ["73211009", "404684003"] {
        let again = validate(code);
        let found = |answer: &str, missing: &str| {
            answer.contains(&format!("includes the code '{missing}'"))
        };
        assert!(
            found(&again, "999999999999") && found(&again, "888888888888"),
            "{code}: {again}"
        );
    }
    assert_eq!(validate("404684003"), first);
    for member in ["22298006", "74400008", "195967001"] {
        assert!(
            validate(member).contains(r#"{"name":"result","valueBoolean":true}"#),
            "{member}"
        );
    }
}

/// The same for a value set the client supplies (`tx-resource`), which the next request
/// supplies again (the same content is the same indexed resource while the upload index
/// holds it), and for another supplied value set with other lists at that url.
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn a_supplied_value_set_names_its_own_missing_codes_on_every_request() {
    let url = "http://example.org/fhir/ValueSet/supplied-lists";
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    let supplied = |second: &[&str]| {
        json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active",
            "compose":{"include":[
                {"system":SCT,"concept":concepts(&["22298006","38341003"])},
                {"system":SCT,"concept":concepts(second)}]}})
    };
    let validate = |vs: &Value, code: &str| {
        let params = vec![
            p("url", "valueUri", url),
            p("system", "valueUri", SCT),
            p("code", "valueCode", code),
        ];
        let p = json!({"resourceType":"Parameters","parameter":params});
        execute(
            &catalog.view(vec![vs.clone()], &p),
            "ValueSet",
            "validate-code",
            &p,
        )
        .unwrap()
        .to_string()
    };
    let says = |answer: &str, code: &str| answer.contains(&format!("includes the code '{code}'"));
    let one = supplied(&["74400008", "999999999999"]);
    let other = supplied(&["74400008", "777777777777"]);
    for _ in 0..3 {
        let a = validate(&one, "404684003");
        assert!(says(&a, "999999999999") && !says(&a, "777777777777"), "{a}");
        let b = validate(&other, "404684003");
        assert!(says(&b, "777777777777") && !says(&b, "999999999999"), "{b}");
        assert!(validate(&one, "74400008").contains(r#"{"name":"result","valueBoolean":true}"#));
    }
}

/// ECL `[0..n] attribute = *`: the concepts with no link of the attribute are in, the others
/// counted as before (`[0..0]` is the base minus the concepts with the attribute; `[0..1]`
/// keeps those with one).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn ecl_zero_cardinality_with_any_value() {
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    let ecl = |expression: &str| {
        let answer = run(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                p(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{
                        "system":SCT,"filter":[{"property":"constraint","op":"=","value":expression}]}]}}),
                ),
                p("count", "valueInteger", 100000),
            ],
        );
        let mut found = codes(&answer);
        found.sort();
        found
    };
    let base = "< 195967001";
    let all = ecl(base);
    let mut split = 0;
    // finding site, causative agent, due to, clinical course, associated morphology
    for attribute in [
        "363698007",
        "246075003",
        "42752001",
        "263502005",
        "116676008",
    ] {
        let none = ecl(&format!("{base} : [0..0] {attribute} = *"));
        let with = ecl(&format!("{base} : {attribute} = *"));
        let minus: Vec<String> = all.iter().filter(|c| !with.contains(c)).cloned().collect();
        assert_eq!(none, minus, "{attribute}");
        assert_eq!(
            ecl(&format!("({base}) MINUS ({base} : {attribute} = *)")),
            none,
            "{attribute}"
        );
        if !none.is_empty() && !with.is_empty() {
            split += 1;
        }
        // [0..1]: those with no link and those with exactly one
        let at_most_one = ecl(&format!("{base} : [0..1] {attribute} = *"));
        let two_or_more = ecl(&format!("{base} : [2..*] {attribute} = *"));
        let rest: Vec<String> = all
            .iter()
            .filter(|c| !two_or_more.contains(c))
            .cloned()
            .collect();
        assert_eq!(at_most_one, rest, "{attribute}");
    }
    assert!(split > 0, "no attribute splits {base}");
}
