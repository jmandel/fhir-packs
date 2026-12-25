//! Answers that differed from FHIRsmith's (#405 merged with upstream 44164678, and from task
//! 126 upstream 4c4faac0) on the same content: code system resource hierarchies, lookups and
//! property filters, `$validate-code` issue order and
//! activeOnly, SNOMED CT implicit value sets, LOINC deprecated codes and TerminologyCapabilities
//! version order. The edition tests run against the pinned editions with
//! cargo test --test answers_as_fhirsmith -- --ignored
use crate::common::editions as edition_files;
use crate::common::fhir::{params_named as param, run};
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";

fn edition_path(file: &str) -> PathBuf {
    let dir = edition_files::fixtures_dir();
    dir.join(format!("{file}.db"))
}

fn property_codes(answer: &Value) -> Vec<String> {
    param(answer, "property")
        .iter()
        .map(|p| p["part"][0]["valueCode"].as_str().unwrap().to_owned())
        .collect()
}

fn issue_ids(answer: &Value) -> Vec<String> {
    param(answer, "issues")[0]["resource"]["issue"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            i["details"]["coding"][0]["code"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// A code system in the shape of the THO v3 ones: a flat concept list whose hierarchy is the
/// `subsumedBy` property, an abstract root.
fn subsumed_by() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:v3","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[{"code":"subsumedBy","type":"code"},{"code":"notSelectable","type":"boolean"}],
        "concept":[
            {"code":"_Root","display":"Root","property":[{"code":"notSelectable","valueBoolean":true}]},
            {"code":"A","display":"Alpha","property":[{"code":"subsumedBy","valueCode":"_Root"}],
                "designation":[{"language":"de","value":"Alfa"}]},
            {"code":"A1","display":"Alpha one","property":[{"code":"subsumedBy","valueCode":"A"}]},
            {"code":"B","display":"Beta","property":[{"code":"subsumedBy","valueCode":"_Root"}]},
            {"code":"Old","display":"Old","property":[{"code":"status","valueCode":"retired"}]}]})
}

fn expand_compose(catalog: &Arc<Catalog>, include: Value) -> Value {
    run(
        catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[include]}}}),
        ],
    )
}

/// An is-a filter walks the hierarchy and nests each code under its parent, a `subsumedBy`
/// one too (tx/cs/cs-cs.js getParents); a whole-system include lists the concepts as the
/// resource has them, here flat.
#[test]
fn subsumed_by_hierarchy_nests_an_is_a_expansion_only() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let walked = expand_compose(
        &catalog,
        json!({"system":"urn:test:v3","filter":[{"property":"concept","op":"is-a","value":"_Root"}]}),
    );
    let root = &walked["expansion"]["contains"];
    assert_eq!(root.as_array().unwrap().len(), 1);
    assert_eq!(root[0]["code"], "_Root");
    assert_eq!(root[0]["contains"][0]["code"], "A");
    assert_eq!(root[0]["contains"][0]["contains"][0]["code"], "A1");
    assert_eq!(root[0]["contains"][1]["code"], "B");
    let whole = expand_compose(&catalog, json!({"system":"urn:test:v3"}));
    let rows = whole["expansion"]["contains"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|r| r.get("contains").is_none()));
}

/// `$lookup` on a code system resource: the display is the first designation (cs-cs.js
/// designations()), a notSelectable that was not asked for comes after the children
/// (lookup.js reconciles it once the provider's properties are in), and a code system with
/// neither title nor name has an empty name (cs-cs.js name()).
#[test]
fn code_system_lookup_as_fhirsmith_lists_it() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let lookup = |code: &str, properties: &[&str]| {
        let mut params = vec![
            json!({"name":"system","valueUri":"urn:test:v3"}),
            json!({"name":"code","valueCode":code}),
        ];
        params.extend(
            properties
                .iter()
                .map(|p| json!({"name":"property","valueCode":p})),
        );
        run(&catalog, "CodeSystem", "lookup", params)
    };
    let a = lookup("A", &[]);
    assert_eq!(param(&a, "name")[0]["valueString"], "");
    let designations = param(&a, "designation");
    let value = |d: &Value| {
        d["part"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "value")
            .unwrap()["valueString"]
            .clone()
    };
    assert_eq!(value(designations[0]), "Alpha");
    assert_eq!(value(designations[1]), "Alfa");
    let root = lookup("_Root", &["child"]);
    assert_eq!(property_codes(&root), ["child", "child", "notSelectable"]);
    // asked for, it is where the concept has it
    let root = lookup("_Root", &["notSelectable", "child"]);
    assert_eq!(property_codes(&root), ["notSelectable", "child", "child"]);
}

/// A code outside the value set with a wrong display: the display issue first, then the
/// membership summary FHIRsmith adds after checking the coding (validate.js).
#[test]
fn not_in_value_set_follows_the_display_issue() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:vs",
                "status":"active","compose":{"include":[{"system":"urn:test:v3",
                "concept":[{"code":"B"}]}]}}}),
            json!({"name":"system","valueUri":"urn:test:v3"}),
            json!({"name":"code","valueCode":"A"}),
            json!({"name":"display","valueString":"Wrong"}),
        ],
    );
    assert_eq!(issue_ids(&answer), ["invalid-display", "not-in-vs"]);
}

/// CodeSystem `$validate-code` with activeOnly: the code system's own value set leaves the
/// inactive code out, "valid but is not active" (validate.js makeVsForCS).
#[test]
fn code_system_validation_with_active_only_reports_the_inactive_code() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"system","valueUri":"urn:test:v3"}),
            json!({"name":"code","valueCode":"Old"}),
            json!({"name":"activeOnly","valueBoolean":true}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert!(issue_ids(&answer).contains(&"code-rule".to_owned()));
}

/// The implicit value set of all of SNOMED CT is the whole system: too costly without paging,
/// with the selection's count (expand.js processCodes).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn implicit_whole_snomed_refusal_counts_the_codes() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":format!("{SCT}?fhir_vs")}]});
    let refused = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
    assert_eq!(refused.code, "too-costly");
    assert!(
        refused
            .message
            .contains("has 383345 codes, which is too many to display (10000)"),
        "{}",
        refused.message
    );
}

/// An edition without a release in an implicit value set's URL is the latest release of it
/// loaded, whatever the load order (sqlite-v2/snomed.js buildKnownValueSet); the generic form
/// follows a system-version, and a check-system-version only checks the release it is drawn
/// from (worker.js findValueSet: params.requestedSystemVersion).
#[test]
#[ignore = "requires pinned SNOMED US editions"]
fn implicit_snomed_value_sets_pick_their_release() {
    let catalog = Arc::new(
        Catalog::load(
            vec![
                edition_path("sct-us-20250901-lo"),
                edition_path("sct-us-20230301-lo"),
            ],
            vec![],
        )
        .unwrap(),
    );
    let used = |params: Vec<Value>| {
        let answer = run(&catalog, "ValueSet", "expand", params);
        answer["expansion"]["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "used-codesystem")
            .unwrap()["valueUri"]
            .clone()
    };
    assert_eq!(
        used(vec![
            json!({"name":"url","valueUri":"http://snomed.info/sct/731000124108?fhir_vs=isa/73211009"}),
            json!({"name":"count","valueInteger":1}),
        ]),
        format!("{SCT}|http://snomed.info/sct/731000124108/version/20250901")
    );
    let old = "http://snomed.info/sct/731000124108/version/20230301";
    let generic = |rule: &str| {
        vec![
            json!({"name":"url","valueUri":format!("{SCT}?fhir_vs=isa/73211009")}),
            json!({"name":"count","valueInteger":1}),
            json!({"name":rule,"valueCanonical":format!("{SCT}|{old}")}),
        ]
    };
    assert_eq!(used(generic("system-version")), format!("{SCT}|{old}"));
    let p = json!({"resourceType":"Parameters","parameter":generic("check-system-version")});
    let checked = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
    assert_eq!(checked.status, 400, "{}", checked.message);
    assert!(
        checked.message.contains("required to be"),
        "{}",
        checked.message
    );
}

/// TerminologyCapabilities lists a system's versions as FHIRsmith's maps hold them: the
/// default first, then each edition, with the edition loaded last of a SNOMED CT module after
/// the module's first (tx/library.js registerProvider: the partial version key).
#[test]
#[ignore = "requires pinned SNOMED US editions"]
fn terminology_capabilities_versions_in_registration_order() {
    let catalog = Arc::new(
        Catalog::load(
            vec![
                edition_path("sct-us-20230301-lo"),
                edition_path("sct-us-20240301-lo"),
                edition_path("sct-us-20250901-lo"),
            ],
            vec![],
        )
        .unwrap(),
    );
    let view = catalog.view(vec![], &Value::Null);
    let default = view.version(SCT, None).unwrap();
    let entry = view
        .systems()
        .into_iter()
        .find(|s| s["uri"] == SCT)
        .unwrap();
    let listed: Vec<&str> = entry["version"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["code"].as_str().unwrap())
        .collect();
    let us = |date: &str| format!("http://snomed.info/sct/731000124108/version/{date}");
    let mut expected = vec![default.clone()];
    for v in [us("20230301"), us("20250901"), us("20240301")] {
        if !expected.contains(&v) {
            expected.push(v);
        }
    }
    assert_eq!(listed, expected);
}

/// A LOINC code whose STATUS is DEPRECATED is active and reported as deprecated
/// (sqlite-v2/provider.js getStatus; validate.js DEPRECATED_CONCEPT_FOUND).
#[test]
#[ignore = "requires the pinned LOINC 2.82 edition file"]
fn deprecated_loinc_code_is_reported() {
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.82")]);
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"system","valueUri":LOINC}),
            json!({"name":"code","valueCode":"1009-0"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], true);
    assert_eq!(param(&answer, "status")[0]["valueCode"], "deprecated");
    assert_eq!(issue_ids(&answer), ["code-comment"]);
}

/// Code system resources: the url's place in FHIRsmith's map holds the most recent version
/// loaded (tx/provider.js addCodeSystem, canonical-resource.js isMoreRecent), listed there,
/// then each version in load order.
#[test]
fn terminology_capabilities_lists_the_most_recent_resource_first() {
    let version = |v: &str| {
        json!({"resourceType":"CodeSystem","url":"urn:test:iso","version":v,"status":"active",
            "content":"complete","concept":[{"code":"a"}]})
    };
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![version("2018"), version("20210120"), version("2019")],
        )
        .unwrap(),
    );
    let view = catalog.view(vec![], &Value::Null);
    let entry = view
        .systems()
        .into_iter()
        .find(|s| s["uri"] == "urn:test:iso")
        .unwrap();
    let listed: Vec<&str> = entry["version"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["code"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["20210120", "2018", "2019"]);
}

/// An abstract code refused with abstract=false is not in the value set: its version comes
/// first, added while the code system was consulted (validate.js).
#[test]
fn refused_abstract_code_lists_its_version_first() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:all",
                "status":"active","compose":{"include":[{"system":"urn:test:v3"}]}}}),
            json!({"name":"system","valueUri":"urn:test:v3"}),
            json!({"name":"code","valueCode":"_Root"}),
            json!({"name":"abstract","valueBoolean":false}),
        ],
    );
    assert_eq!(answer["parameter"][0]["name"], "version");
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
}

/// A value set's own ECL `*` is a filter, not the whole system: refused without a count
/// (only the implicit value set of all of SNOMED CT is the system alone).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn an_ecl_star_value_set_is_refused_without_a_count() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let p = json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{
        "resourceType":"ValueSet","url":"urn:test:star","status":"active","compose":{"include":[
        {"system":SCT,"filter":[{"property":"constraint","op":"=","value":"*"}]}]}}}]});
    let refused = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
    assert_eq!(
        refused.message,
        "The value set 'urn:test:star' expansion has too many codes to produce (>10000)"
    );
}

/// A code system resource whose concept repeats its display as a designation, declares a
/// `child` of its own, and whose hierarchy reaches one descendant through an earlier parent
/// outside the anchor's branch.
fn task125_system() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:t125","version":"1","status":"active",
        "content":"complete","language":"en",
        "property":[{"code":"subsumedBy","type":"code",
            "uri":"http://hl7.org/fhir/concept-properties#parent"},{"code":"child","type":"code"}],
        "concept":[
            {"code":"other","display":"Other root"},
            {"code":"shared","display":"Shared","property":[
                {"code":"subsumedBy","valueCode":"other"},{"code":"subsumedBy","valueCode":"b"}]},
            {"code":"root","display":"Root"},
            {"code":"a","display":"A","property":[{"code":"subsumedBy","valueCode":"root"}],
                "designation":[{"language":"en","value":"A"},{"language":"en","value":"Alpha"}]},
            {"code":"b","display":"B","property":[{"code":"subsumedBy","valueCode":"root"}]},
            {"code":"c","display":"C","property":[{"code":"subsumedBy","valueCode":"root"},
                {"code":"child","valueCode":"a"}]}]})
}

fn designation_values(answer: &Value) -> Vec<String> {
    param(answer, "designation")
        .iter()
        .map(|d| {
            d["part"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == "value")
                .unwrap()["valueString"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// The display is listed even when a designation of the concept repeats it, in `$lookup`
/// and among a wrong display's choices (cs-cs.js designations(), designations.js present()).
#[test]
fn a_repeated_display_is_listed_twice() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task125_system()]).unwrap());
    let lookup = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:t125"}),
            json!({"name":"code","valueCode":"a"}),
        ],
    );
    assert_eq!(designation_values(&lookup), ["A", "A", "Alpha"]);
    let checked = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:t125"}),
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"display","valueString":"Wrong"}),
        ],
    );
    let message = param(&checked, "message")[0]["valueString"]
        .as_str()
        .unwrap();
    assert!(
        message.contains("one of 3 choices: 'A' (en), 'A' (en) or 'Alpha' (en)"),
        "{message}"
    );
}

/// A concept's own `child` property is listed as it is, and the hierarchy's child after it
/// with its description (cs-cs.js extendLookup).
#[test]
fn an_own_child_property_and_the_hierarchy_child_are_both_listed() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task125_system()]).unwrap());
    let lookup = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:t125"}),
            json!({"name":"code","valueCode":"c"}),
            json!({"name":"property","valueCode":"child"}),
        ],
    );
    let children: Vec<usize> = param(&lookup, "property")
        .iter()
        .filter(|p| p["part"][0]["valueCode"] == "child")
        .map(|p| p["part"].as_array().unwrap().len())
        .collect();
    assert_eq!(children, [2, 3]);
}

/// An is-a selection is the anchor's own walk, depth first, even for a descendant that an
/// earlier parent elsewhere would list first in the whole system's walk
/// (codesystem.js getDescendants); the excluded anchor leaves its descendants in place.
#[test]
fn is_a_with_the_root_excluded_walks_from_the_anchor() {
    let vs = json!({"resourceType":"ValueSet","url":"urn:test:t125-isa","status":"active",
        "compose":{"include":[{"system":"urn:test:t125",
            "filter":[{"property":"concept","op":"is-a","value":"root"}]}],
        "exclude":[{"system":"urn:test:t125","concept":[{"code":"root"}]}]}});
    let catalog = Arc::new(
        Catalog::load(vec![], vec![task125_system(), vs])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name":"url","valueUri":"urn:test:t125-isa"})],
    );
    let mut codes = vec![];
    fn walk(rows: &Value, out: &mut Vec<String>) {
        for r in rows.as_array().into_iter().flatten() {
            out.push(r["code"].as_str().unwrap().to_owned());
            walk(&r["contains"], out);
        }
    }
    walk(&answer["expansion"]["contains"], &mut codes);
    assert_eq!(codes, ["a", "b", "shared", "c"]);
}

/// CodeSystem `$validate-code` of a code with inferSystem and no system: a coding with no
/// system, answered with the warning (validate.js handleCodeSystemInner).
#[test]
fn code_system_validation_of_a_code_to_infer_has_no_system() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task125_system()]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"inferSystem","valueBoolean":true}),
        ],
    );
    let names: Vec<_> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["issues", "result", "message", "code"]);
    assert_eq!(issue_ids(&answer), ["invalid-data"]);
}

/// A system that is a value set's url on CodeSystem `$validate-code` too: the coding
/// references a value set (validate.js checkCoding).
#[test]
fn code_system_validation_of_a_value_set_url_as_system() {
    let vs = json!({"resourceType":"ValueSet","url":"urn:test:t125-vs","status":"active",
        "compose":{"include":[{"system":"urn:test:t125"}]}});
    let catalog = Arc::new(Catalog::load(vec![], vec![task125_system(), vs]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"system","valueUri":"urn:test:t125-vs"}),
            json!({"name":"code","valueCode":"a"}),
        ],
    );
    let issues = &param(&answer, "issues")[0]["resource"]["issue"];
    assert_eq!(
        issues[0]["extension"][0]["valueString"],
        "Terminology_TX_System_ValueSet2"
    );
    assert!(param(&answer, "x-caused-by-unknown-system").is_empty());
}

/// An inactive code that activeOnly leaves out of a CodeSystem validation is echoed in the
/// CodeableConcept with its code system's version, as a code outside the value set is.
#[test]
fn an_excluded_inactive_code_is_echoed_with_its_version() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"codeableConcept","valueCodeableConcept":{"coding":[
                {"system":"urn:test:v3","code":"Old"}]}}),
            json!({"name":"activeOnly","valueBoolean":true}),
        ],
    );
    assert_eq!(
        param(&answer, "codeableConcept")[0]["valueCodeableConcept"]["coding"][0]["version"],
        "1"
    );
}

/// A CodeableConcept with no coding: the message before the echo (validate.js).
#[test]
fn an_empty_codeable_concept_lists_the_message_first() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:all",
                "status":"active","compose":{"include":[{"system":"urn:test:v3"}]}}}),
            json!({"name":"codeableConcept","valueCodeableConcept":{"text":"x"}}),
        ],
    );
    let names: Vec<_> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["result", "message", "codeableConcept", "issues"]);
}

/// A conceptMapVersion no installed map has falls back to the map at the url
/// (cm-package.js fetchConceptMap: url|version, url|major.minor, then url).
#[test]
fn an_unknown_concept_map_version_uses_the_map_at_the_url() {
    let map = json!({"resourceType":"ConceptMap","url":"urn:test:cm","version":"1.0.0",
        "status":"active","group":[{"source":"urn:test:t125","target":"urn:test:other",
        "element":[{"code":"a","target":[{"code":"x","equivalence":"equivalent"}]}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![task125_system(), map]).unwrap());
    let answer = run(
        &catalog,
        "ConceptMap",
        "translate",
        vec![
            json!({"name":"url","valueUri":"urn:test:cm"}),
            json!({"name":"conceptMapVersion","valueString":"9.9"}),
            json!({"name":"system","valueUri":"urn:test:t125"}),
            json!({"name":"code","valueCode":"a"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], true);
}

/// ECL that does not parse, in a value set a validation checks: both classic cs-snomed.js
/// and sqlite-v2/snomed.js accept `constraint =` in doesFilter and report 400 INVALID_ECL.
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn invalid_ecl_in_a_validation_is_invalid_ecl() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":format!("{SCT}?fhir_vs=ecl/<<<")},
        {"name":"system","valueUri":SCT},{"name":"code","valueCode":"22298006"}]});
    let refused = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap_err();
    assert_eq!(refused.status, 400);
    assert!(refused.outcome().to_string().contains("INVALID_ECL"));
}

/// `?fhir_vs=refset` lists the edition's reference sets with members, by code as text
/// (sqlite-v2/snomed.js _knownValueSet).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn the_snomed_reference_set_list() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name":"url","valueUri":format!("{SCT}?fhir_vs=refset")})],
    );
    assert_eq!(answer["name"], "SNOMEDCTReferenceSetList");
    let codes: Vec<&str> = answer["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert!(!codes.is_empty());
    let mut sorted = codes.clone();
    sorted.sort();
    assert_eq!(codes, sorted);
}

fn names(answer: &Value) -> Vec<String> {
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect()
}

/// A CodeableConcept whose first coding is in the value set with a wrong display reports
/// that coding, not a later valid one (validate.js: the display goes with the first coding
/// that is in the value set).
#[test]
fn the_first_member_coding_is_reported_with_its_display_error() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:all",
                "status":"active","compose":{"include":[{"system":"urn:test:v3"}]}}}),
            json!({"name":"codeableConcept","valueCodeableConcept":{"coding":[
                {"system":"urn:test:v3","code":"A","display":"Wrong"},
                {"system":"urn:test:v3","code":"B"}]}}),
        ],
    );
    assert_eq!(param(&answer, "code")[0]["valueCode"], "A");
}

/// A membership-only check of a CodeableConcept echoes a coding outside the value set as
/// sent: no code system was consulted for its version.
#[test]
fn a_membership_only_check_echoes_codings_as_sent() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:b",
                "status":"active","compose":{"include":[{"system":"urn:test:v3",
                "concept":[{"code":"B"}]}]}}}),
            json!({"name":"codeableConcept","valueCodeableConcept":{"coding":[
                {"system":"urn:test:v3","code":"A"},{"system":"urn:test:v3","code":"B"}]}}),
            json!({"name":"valueset-membership-only","valueBoolean":true}),
        ],
    );
    let echo = &param(&answer, "codeableConcept")[0]["valueCodeableConcept"]["coding"][0];
    assert!(echo.get("version").is_none(), "{echo}");
}

/// A value set that cannot be read: the issue first, then result and message, then the
/// coding's system, version and code (validate.js handlePrepareError).
#[test]
fn an_unreadable_import_answers_in_the_prepare_error_order() {
    let catalog = Arc::new(Catalog::load(vec![], vec![subsumed_by()]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"valueSet":["urn:test:none|9"]}]}}}),
            json!({"name":"coding","valueCoding":{"system":"urn:test:v3","code":"A"}}),
        ],
    );
    assert_eq!(
        names(&answer),
        ["issues", "result", "message", "system", "version", "code"]
    );
}

/// With no version asked, a check-system-version rule does not choose the version a `$lookup`
/// reads: the server's default is read (worker.js determineVersionBase, December 2026), and a
/// lookup does not check it (lookup.js: findCodeSystem without `checkVer`).
#[test]
fn a_version_check_does_not_choose_the_version_when_none_is_asked() {
    let v1 = json!({"resourceType":"CodeSystem","url":"urn:test:vv","version":"1","status":"active",
        "content":"complete","concept":[{"code":"a","display":"A one"}]});
    let v2 = json!({"resourceType":"CodeSystem","url":"urn:test:vv","version":"2","status":"active",
        "content":"complete","concept":[{"code":"a","display":"A two"}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![v1, v2]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:vv"}),
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"check-system-version","valueCanonical":"urn:test:vv|1"}),
        ],
    );
    assert_eq!(param(&answer, "version")[0]["valueString"], "2");
}

/// A code system supplied with the request as an example, or with no concepts, is no
/// provider (worker.js findCodeSystem asks for complete or fragment content).
#[test]
fn a_supplied_example_code_system_is_not_used() {
    let catalog = edition_files::empty_catalog();
    for content in ["example", "not-present"] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":"urn:test:ex"},{"name":"code","valueCode":"a"},
            {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:ex",
                "status":"active","content":content,"concept":[{"code":"a"}]}}]});
        let refused = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap_err();
        assert!(refused.message.contains("not found"), "{}", refused.message);
    }
}

/// A whole fragment is nested as its concepts are and is not closed, a listed code too
/// (expand.js).
#[test]
fn a_fragment_expansion_nests_and_is_open() {
    let fragment = json!({"resourceType":"CodeSystem","url":"urn:test:fr","version":"1",
        "status":"active","content":"fragment","concept":[
            {"code":"a","display":"A","concept":[{"code":"a1","display":"A1"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![fragment]).unwrap());
    let whole = expand_compose(&catalog, json!({"system":"urn:test:fr"}));
    assert_eq!(
        whole["expansion"]["contains"][0]["contains"][0]["code"],
        "a1"
    );
    let listed = expand_compose(
        &catalog,
        json!({"system":"urn:test:fr","concept":[{"code":"a"}]}),
    );
    assert!(
        listed["expansion"]["extension"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed"),
        "{listed}"
    );
}

/// A supplement's designation shown as the display leaves the code system's own display among
/// the designations, in no language when the code system has none (cs-cs.js designations()).
#[test]
fn a_supplemented_display_keeps_the_base_display_as_a_designation() {
    let base = json!({"resourceType":"CodeSystem","url":"urn:test:sb","version":"1","status":"active",
        "content":"complete","concept":[{"code":"a","display":"Alpha"}]});
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:sb-fr","version":"1",
        "status":"active","content":"supplement","supplements":"urn:test:sb|1",
        "concept":[{"code":"a","designation":[{"language":"fr","value":"Alpha (fr)"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![base, supplement]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:sb"}]}}}),
            json!({"name":"useSupplement","valueCanonical":"urn:test:sb-fr"}),
            json!({"name":"displayLanguage","valueCode":"fr"}),
            json!({"name":"includeDesignations","valueBoolean":true}),
        ],
    );
    let row = &answer["expansion"]["contains"][0];
    assert_eq!(row["display"], "Alpha (fr)");
    let base = row["designation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["value"] == "Alpha")
        .expect("the base display");
    assert!(base.get("language").is_none());
}

/// LOINC in a display language it has no names in: the display is valid for the default
/// language, an information issue (validate.js checkDisplays NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK).
#[test]
#[ignore = "requires pinned LOINC edition"]
fn loinc_display_in_a_language_it_lacks_is_noted() {
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.82")]);
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":LOINC}),
            json!({"name":"code","valueCode":"2345-7"}),
            json!({"name":"display","valueString":"Glucose [Mass/volume] in Serum or Plasma"}),
            json!({"name":"displayLanguage","valueCode":"ru"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], true);
    assert_eq!(
        param(&answer, "issues")[0]["resource"]["issue"][0]["extension"][0]["valueString"],
        "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK"
    );
}

/// The implicit value set of all of SNOMED CT includes the whole system: a CodeableConcept's
/// unknown code is reported before its not-in-value-set note (validate.js checkConceptSet).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn implicit_whole_snomed_reports_the_unknown_code_first() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":format!("{SCT}?fhir_vs")}),
            json!({"name":"codeableConcept","valueCodeableConcept":{"coding":[
                {"system":SCT,"code":"999999999"},{"system":SCT,"code":"22298006"}]}}),
        ],
    );
    assert_eq!(
        issue_ids(&answer)[..2],
        ["invalid-code", "this-code-not-in-vs"]
    );
}

/// A supplement's designation in no language is one choice, not two, among a wrong display's
/// choices (tx-ecosystem extensions/validate-supplement-nolang-other-lang).
#[test]
fn a_neutral_supplement_designation_is_one_choice() {
    let base = json!({"resourceType":"CodeSystem","url":"urn:test:nl","version":"1","status":"active",
        "content":"complete","language":"en","concept":[{"code":"c","display":"Child"}]});
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:nl-s","version":"1",
        "status":"active","content":"supplement","supplements":"urn:test:nl|1",
        "concept":[{"code":"c","designation":[{"value":"Youngster"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![base, supplement]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:nl"}),
            json!({"name":"code","valueCode":"c"}),
            json!({"name":"display","valueString":"Wrong"}),
            json!({"name":"useSupplement","valueCanonical":"urn:test:nl-s"}),
        ],
    );
    let message = param(&answer, "message")[0]["valueString"]
        .as_str()
        .unwrap();
    assert_eq!(message.matches("'Youngster'").count(), 1, "{message}");
}

/// A code system resource with declared properties, as task 126 probed it: concepts with no
/// `property` element, an empty one, other properties only, several values, an undeclared one.
fn task126_system() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:t126","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[{"code":"color","type":"code"},{"code":"size","type":"integer"},
            {"code":"note","type":"string"}],
        "concept":[
            {"code":"a","display":"A"},
            {"code":"b","display":"B","property":[{"code":"color","valueCode":"red"}],
                "concept":[{"code":"b1","display":"B1"}]},
            {"code":"c","display":"C","property":[{"code":"color","valueCode":"red"},
                {"code":"color","valueCode":"blue"}]},
            {"code":"d","display":"D","property":[{"code":"size","valueInteger":3}]},
            {"code":"e","display":"E","property":[]},
            {"code":"f","display":"F","property":[{"code":"color","valueCode":"green"},
                {"code":"size","valueInteger":5}]},
            {"code":"g","display":"G","property":[{"code":"shape","valueCode":"round"}]}]})
}

fn expanded_codes(answer: &Value) -> Vec<String> {
    fn walk(rows: &Value, out: &mut Vec<String>) {
        for r in rows.as_array().into_iter().flatten() {
            out.push(r["code"].as_str().unwrap().to_owned());
            walk(&r["contains"], out);
        }
    }
    let mut out = vec![];
    walk(&answer["expansion"]["contains"], &mut out);
    out
}

/// On a property the resource declares, a concept with no value of it (no `property`
/// element at all included) passes `not-in` and `exists = false`, and `exists` is understood
/// (FHIRsmith 4c4faac0, PR #440, cs-cs.js `_conceptMatchesPropertyFilter`, `doesFilter`):
/// `true` has a value, `false` has none, anything else selects nothing.
#[test]
fn declared_property_not_in_and_exists_as_fhirsmith_4c4faac0() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task126_system()]).unwrap());
    let expand = |filters: Value| {
        expanded_codes(&expand_compose(
            &catalog,
            json!({"system":"urn:test:t126","filter":filters}),
        ))
    };
    let f = |p: &str, op: &str, v: &str| json!({"property":p,"op":op,"value":v});
    assert_eq!(
        expand(json!([f("color", "not-in", "red")])),
        ["a", "b1", "d", "e", "f", "g"]
    );
    assert_eq!(
        expand(json!([f("color", "exists", "true")])),
        ["b", "c", "f"]
    );
    assert_eq!(
        expand(json!([f("color", "exists", "false")])),
        ["a", "b1", "d", "e", "g"]
    );
    assert!(expand(json!([f("color", "exists", "maybe")])).is_empty());
    assert_eq!(
        expand(json!([f("note", "exists", "false")])),
        ["a", "b", "b1", "c", "d", "e", "f", "g"]
    );
    assert_eq!(
        expand(json!([
            f("color", "exists", "false"),
            f("size", "exists", "true")
        ])),
        ["d"]
    );
    let validate = |code: &str, filter: Value| {
        let answer = run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[{"system":"urn:test:t126","filter":[filter]}]}}}),
                json!({"name":"system","valueUri":"urn:test:t126"}),
                json!({"name":"code","valueCode":code}),
            ],
        );
        param(&answer, "result")[0]["valueBoolean"]
            .as_bool()
            .unwrap()
    };
    assert!(validate("a", f("color", "not-in", "red")));
    assert!(validate("b1", f("color", "not-in", "red")));
    assert!(validate("a", f("color", "exists", "false")));
    assert!(!validate("a", f("color", "exists", "true")));
    assert!(!validate("a", f("color", "exists", "maybe")));
    assert!(validate("c", f("color", "exists", "true")));
    assert!(!validate("c", f("color", "exists", "false")));
}

fn run_err(catalog: &Arc<Catalog>, kind: &str, operation: &str, params: Vec<Value>) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":params});
    execute(&catalog.view(vec![], &p), kind, operation, &p)
        .unwrap_err()
        .outcome()
}

/// A `$validate-code` refuses a value set whose filter names a property the code system
/// resource does not declare before it looks at the code, at that include's filter
/// (validate.js `prepareConceptSet`: FILTER_NOT_UNDERSTOOD at
/// `ValueSet.compose.include[i].filter[j]`, cs-cs.js `doesFilter`).
#[test]
fn undeclared_property_filter_is_refused_at_its_include_and_filter() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task126_system()]).unwrap());
    let f = |p: &str, op: &str, v: &str| json!({"property":p,"op":op,"value":v});
    let outcome = |code: &str| {
        run_err(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[
                        {"system":"urn:test:t126","filter":[f("color","=","red")]},
                        {"system":"urn:test:t126","filter":[f("color","exists","true"),
                            f("shape","exists","true")]}]}}}),
                json!({"name":"system","valueUri":"urn:test:t126"}),
                json!({"name":"code","valueCode":code}),
            ],
        )
    };
    // (a code the first include has, and one no include has: refused alike)
    for code in ["b", "zz"] {
        let o = outcome(code);
        let issue = &o["issue"][0];
        assert_eq!(issue["code"], "not-supported", "{o}");
        assert_eq!(
            issue["expression"],
            json!(["ValueSet.compose.include[1].filter[1]"]),
            "{o}"
        );
        assert_eq!(
            issue["details"]["text"],
            "The filter \"shape exists true\" is not understood or supported"
        );
    }
}

/// Filters all on supplement properties that select by what the supplement does not say
/// (`not-in`, `exists = false`) are refused at the include's filters (tx/workers/expand.js
/// `#supplementFilterConcepts`: `ValueSet.compose.include[i].filter`).
#[test]
fn supplement_only_not_in_is_refused_at_the_include_filters() {
    let base = task126_system();
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:t126-supp","version":"1",
        "status":"active","content":"supplement","supplements":"urn:test:t126|1",
        "property":[{"code":"weight","type":"code"}],
        "concept":[{"code":"d","property":[{"code":"weight","valueCode":"heavy"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![base, supplement]).unwrap());
    for (op, value) in [("not-in", "heavy"), ("exists", "false")] {
        let o = run_err(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:t126","filter":[
                    {"property":"color","op":"=","value":"red"}]},
                    {"system":"urn:test:t126","filter":[
                    {"property":"weight","op":op,"value":value}]}]}}}),
                json!({"name":"useSupplement","valueCanonical":"urn:test:t126-supp"}),
            ],
        );
        let issue = &o["issue"][0];
        assert_eq!(issue["code"], "not-supported", "{o}");
        assert_eq!(
            issue["expression"],
            json!(["ValueSet.compose.include[1].filter"]),
            "{o}"
        );
    }
}

/// A code selected by a filter other than is-a nests under its first parent when that parent
/// is in the expansion already, and only that one (tx/workers/expand.js includeCodes
/// `cs.parent(c)`, cs-cs.js `parent`: getParents()[0]), as THO's v3-ContextControl `subsumedBy
/// not-in` lists ON under _ContextControlNonPropagating, not also under _ContextControlOverriding.
#[test]
fn a_filtered_code_nests_under_its_first_parent_only() {
    let cs = json!({"resourceType":"CodeSystem","url":"urn:test:cc","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[{"code":"subsumedBy","type":"code"},{"code":"notSelectable","type":"boolean"}],
        "concept":[
            {"code":"_A","display":"A","property":[{"code":"notSelectable","valueBoolean":true}]},
            {"code":"_N","display":"N","property":[{"code":"notSelectable","valueBoolean":true}]},
            {"code":"_O","display":"O","property":[{"code":"notSelectable","valueBoolean":true}]},
            {"code":"AN","display":"AN","property":[{"code":"subsumedBy","valueCode":"_A"},
                {"code":"subsumedBy","valueCode":"_N"}]},
            {"code":"ON","display":"ON","property":[{"code":"subsumedBy","valueCode":"_N"},
                {"code":"subsumedBy","valueCode":"_O"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    let answer = expand_compose(
        &catalog,
        json!({"system":"urn:test:cc","filter":[{"property":"subsumedBy","op":"not-in","value":"_A"}]}),
    );
    let rows = &answer["expansion"]["contains"];
    let top: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["code"].as_str().unwrap())
        .collect();
    assert_eq!(top, ["_A", "_N", "_O"], "{answer}");
    assert_eq!(rows[1]["contains"][0]["code"], "ON");
    assert!(rows[2].get("contains").is_none());
}

// ---------- task 128

fn run_release(
    catalog: &Arc<Catalog>,
    release: fhirsmith_next::release::Release,
    kind: &str,
    operation: &str,
    params: Vec<Value>,
) -> Result<Value, Value> {
    let p = json!({"resourceType":"Parameters","parameter":params});
    fhirsmith_next::engine::execute_release(release, &catalog.view(vec![], &p), kind, operation, &p)
        .map_err(|e| e.outcome())
}

/// A code system resource whose hierarchy is partly a property declared with the standard
/// parent uri: `navy` is written at the top level and `subsumedBy blue`.
fn task128_system() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:t128","version":"2","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[
            {"code":"subsumedBy","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"},
            {"code":"colour","type":"string"},{"code":"weight","type":"decimal"},
            {"code":"status","uri":"http://hl7.org/fhir/concept-properties#status","type":"code"},
            {"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"}],
        "concept":[
            {"code":"root","display":"Root","concept":[
                {"code":"red","display":"Red","definition":"Something red",
                    "designation":[{"language":"fr","use":{"system":SCT,"code":"900000000000013009"},
                        "additionalUse":[{"system":"urn:test:uses","code":"short"}],"value":"Rouge"}],
                    "property":[{"code":"colour","valueString":"r"},{"code":"weight","valueDecimal":1.5}]},
                {"code":"blue","display":"Blue","property":[{"code":"weight","valueDecimal":2}]}]},
            {"code":"old","display":"Old","property":[{"code":"colour","valueString":"r"},
                {"code":"status","valueCode":"retired"},{"code":"inactive","valueBoolean":true}]},
            {"code":"navy","display":"Navy","property":[{"code":"subsumedBy","valueCode":"blue"},
                {"code":"colour","valueString":"r"}]},
            {"code":"dep","display":"Dep","property":[{"code":"status","valueCode":"deprecated"}]}]})
}

fn codes(rows: &Value) -> Vec<String> {
    rows.as_array()
        .map(|a| {
            a.iter()
                .map(|r| r["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// A whole code system resource is listed from its roots down `getChildren`, parent
/// properties with the standard uri among them, each code under the first parent the walk
/// reaches it from (tx/workers/expand.js includeCodeAndDescendants, codesystem.js buildMaps).
#[test]
fn a_whole_system_nests_down_parent_properties() {
    let catalog = Arc::new(
        Catalog::load(vec![], vec![task128_system()])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let answer = expand_compose(&catalog, json!({"system":"urn:test:t128"}));
    let rows = &answer["expansion"]["contains"];
    assert_eq!(codes(rows), ["root", "old", "dep"], "{answer}");
    assert_eq!(codes(&rows[0]["contains"]), ["red", "blue"]);
    assert_eq!(codes(&rows[0]["contains"][1]["contains"]), ["navy"]);
}

/// A property filter reads the concepts as they are written (cs-cs.js getAllCodes), not down
/// the hierarchy; `descendent-leaf` selects the descendants without children of their own.
#[test]
fn property_filters_read_the_written_order_and_descendent_leaf_the_leaves() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task128_system()]).unwrap());
    let answer = expand_compose(
        &catalog,
        json!({"system":"urn:test:t128","filter":[{"property":"colour","op":"=","value":"r"}]}),
    );
    assert_eq!(
        codes(&answer["expansion"]["contains"]),
        ["red", "old", "navy"],
        "{answer}"
    );
    let leaves = expand_compose(
        &catalog,
        json!({"system":"urn:test:t128","filter":[{"property":"concept","op":"descendent-leaf","value":"root"}]}),
    );
    let mut found = Vec::new();
    fn walk(rows: &Value, out: &mut Vec<String>) {
        for r in rows.as_array().into_iter().flatten() {
            out.push(r["code"].as_str().unwrap().to_owned());
            walk(&r["contains"], out);
        }
    }
    walk(&leaves["expansion"]["contains"], &mut found);
    found.sort();
    assert_eq!(found, ["navy", "red"], "{leaves}");
}

/// `property=*` lists a concept's own properties, not its place in the concept tree; a
/// declared property without a uri keeps none (expand.js getPropUrl); `definition` comes in
/// the order the request names it.
#[test]
fn expansion_properties_are_the_concepts_own() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task128_system()]).unwrap());
    let vs = json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
        "compose":{"include":[{"system":"urn:test:t128"}]}}});
    let all = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![vs.clone(), json!({"name":"property","valueCode":"*"})],
    );
    // (R4: the declarations are extensions) no `parent`, and `weight` without a uri
    let declared: Vec<String> = all["expansion"]["extension"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["extension"].to_string())
        .collect();
    assert!(!declared.iter().any(|d| d.contains("\"parent\"")), "{all}");
    assert!(
        declared
            .iter()
            .any(|d| d == r#"[{"url":"code","valueCode":"weight"}]"#),
        "{all}"
    );
    let ordered = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            vs,
            json!({"name":"property","valueCode":"weight"}),
            json!({"name":"property","valueCode":"definition"}),
        ],
    );
    let red = &ordered["expansion"]["contains"][0]["contains"][0];
    assert_eq!(red["code"], "red");
    let names: Vec<&str> = red["extension"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["extension"][0]["valueCode"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["weight", "definition"], "{red}");
}

/// FHIRsmith writes a designation's language, use and value (designations.js asObject) and
/// a `$lookup` designation without R5's `additionalUse`; a concept's own `inactive` property is
/// listed after the one lookup.js always gives (cs-cs.js extendLookup).
#[test]
fn r5_designations_and_own_inactive_as_fhirsmith() {
    use fhirsmith_next::release::Release;
    let catalog = edition_files::empty_catalog();
    let cs = json!({"name":"tx-resource","resource":task128_system()});
    let expanded = run_release(
        &catalog,
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:test:t128","concept":[{"code":"red"}]}]}}}),
            json!({"name":"includeDesignations","valueBoolean":true}),
            cs.clone(),
        ],
    )
    .unwrap();
    assert!(
        !expanded.to_string().contains("additionalUse"),
        "{expanded}"
    );
    let looked = run_release(
        &catalog,
        Release::R5,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:t128"}),
            json!({"name":"code","valueCode":"red"}),
            cs.clone(),
        ],
    )
    .unwrap();
    assert!(!looked.to_string().contains("additionalUse"), "{looked}");
    let old = run_release(
        &catalog,
        Release::R5,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:t128"}),
            json!({"name":"code","valueCode":"old"}),
            cs,
        ],
    )
    .unwrap();
    let props: Vec<String> = property_codes(&old);
    assert_eq!(props, ["inactive", "colour", "status", "inactive"], "{old}");
}

/// The display-language warning of a `$lookup` counts only display designations: none with
/// another use, whatever the code system (designations.js isDisplay with no source).
#[test]
fn lookup_warns_when_the_language_has_only_a_synonym() {
    let catalog = edition_files::empty_catalog();
    let mut cs = task128_system();
    cs["language"] = "en".into();
    let answer = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:t128"}),
            json!({"name":"code","valueCode":"red"}),
            json!({"name":"displayLanguage","valueCode":"fr"}),
            json!({"name":"tx-resource","resource":cs}),
        ],
    );
    assert_eq!(param(&answer, "warning").len(), 1, "{answer}");
}

/// A required supplement that is not there is a 400 for `$lookup` (lookup.js handleAsOO(400)).
#[test]
fn lookup_with_a_missing_supplement_is_a_400() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task128_system()]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"system","valueUri":"urn:test:t128"},{"name":"code","valueCode":"red"},
        {"name":"useSupplement","valueCanonical":"urn:test:nope-sup"}]});
    let error = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap_err();
    assert_eq!(error.status, 400);
}

/// CodeSystem/$validate-code: a concept whose status is deprecated is reported (cs-cs.js
/// getStatus); a check-system-version rule does not choose the version when none is asked: it
/// checks the one chosen (worker.js determineVersionBase, checkVersion); a value set named as the code system is answered as a
/// prepare error (validate.js handlePrepareError); the display of a code system resource in
/// no language is valid in any language asked for.
#[test]
fn code_system_validation_as_fhirsmith() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task128_system(), subsumed_by()]).unwrap());
    let dep = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:t128"}),
            json!({"name":"code","valueCode":"dep"}),
        ],
    );
    assert_eq!(param(&dep, "status")[0]["valueCode"], "deprecated", "{dep}");
    let checked = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:t128"}),
            json!({"name":"code","valueCode":"red"}),
            json!({"name":"check-system-version","valueCanonical":"urn:test:t128|9"}),
        ],
    );
    // the version is the code system's own, and fails the check
    assert_eq!(param(&checked, "result")[0]["valueBoolean"], false);
    assert!(
        param(&checked, "x-caused-by-unknown-system").is_empty(),
        "{checked}"
    );
    let issues = &param(&checked, "issues")[0]["resource"]["issue"];
    assert_eq!(
        issues[0]["extension"][0]["valueString"], "VALUESET_VERSION_CHECK",
        "{checked}"
    );
    let vs = json!({"resourceType":"ValueSet","url":"urn:test:vs128","status":"active",
        "compose":{"include":[{"system":"urn:test:t128"}]}});
    let catalog2 = Arc::new(Catalog::load(vec![], vec![task128_system(), vs]).unwrap());
    let named = run(
        &catalog2,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:vs128"}),
            json!({"name":"code","valueCode":"red"}),
        ],
    );
    let names: Vec<&str> = named["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["issues", "result", "message", "system", "code"],
        "{named}"
    );
    let display = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:v3"}),
            json!({"name":"code","valueCode":"A"}),
            json!({"name":"display","valueString":"Alpha"}),
            json!({"name":"displayLanguage","valueCode":"de"}),
        ],
    );
    assert_eq!(
        param(&display, "result")[0]["valueBoolean"],
        true,
        "{display}"
    );
}

/// A `$validate-code` needs a code with a system (a code system's url, or inferSystem):
/// a code alone, or an empty one, is not something to validate (validate.js extractCodedValue).
#[test]
fn a_code_without_a_system_is_nothing_to_validate() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task128_system()]).unwrap());
    for params in [
        vec![
            json!({"name":"code","valueCode":"red"}),
            json!({"name":"version","valueString":"2"}),
        ],
        vec![
            json!({"name":"url","valueUri":"urn:test:t128"}),
            json!({"name":"code","valueCode":""}),
        ],
        vec![
            json!({"name":"code","valueCode":"red"}),
            json!({"name":"codeSystem","resource":task128_system()}),
        ],
    ] {
        let p = json!({"resourceType":"Parameters","parameter":params});
        let error =
            execute(&catalog.view(vec![], &p), "CodeSystem", "validate-code", &p).unwrap_err();
        assert_eq!(error.status, 400, "{p}");
    }
}

/// `$translate` with a url carrying a version and a conceptMapVersion: the url's version, and
/// no other (translate.js findConceptMapByUrl keeps the url whole); R5 refuses `reverse` once the
/// concept has been read, so a missing targetSystem is reported first.
#[test]
fn translate_url_version_and_r5_reverse_as_fhirsmith() {
    use fhirsmith_next::release::Release;
    let map = |version: &str, target: &str| {
        json!({"resourceType":"ConceptMap","url":"urn:test:cm128",
        "version":version,"status":"active","group":[{"source":"urn:test:a","target":"urn:test:b",
        "element":[{"code":"x","target":[{"code":target,"equivalence":"equivalent"}]}]}]})
    };
    let catalog = Arc::new(Catalog::load(vec![], vec![map("1", "one"), map("2", "two")]).unwrap());
    let ask = |url: &str, version: &str| {
        run(
            &catalog,
            "ConceptMap",
            "translate",
            vec![
                json!({"name":"url","valueUri":url}),
                json!({"name":"conceptMapVersion","valueString":version}),
                json!({"name":"system","valueUri":"urn:test:a"}),
                json!({"name":"code","valueCode":"x"}),
            ],
        )
    };
    let answer = ask("urn:test:cm128|1", "2");
    assert!(answer.to_string().contains("\"one\""), "{answer}");
    let r5 = run_release(
        &catalog,
        Release::R5,
        "ConceptMap",
        "translate",
        vec![
            json!({"name":"url","valueUri":"urn:test:cm128"}),
            json!({"name":"targetCode","valueCode":"one"}),
            json!({"name":"reverse","valueBoolean":true}),
        ],
    )
    .unwrap_err();
    assert!(
        r5.to_string()
            .contains("targetSystem parameter is required"),
        "{r5}"
    );
}

/// A code system resource whose concepts have a declared parent beside their nesting, and
/// `e` two parents: the walk reaches `e` twice, so a whole-system expansion is flat
/// (expand.js: canBeHierarchy = false); a filtered code nests under its first parent, the
/// declared one before the nesting (codesystem.js buildMaps), as `$lookup` names it, and
/// children come by property before nesting.
fn task128_poly() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:p128","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a",
        "property":[{"code":"subsumedBy","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"}],
        "concept":[
            {"code":"a","display":"A","concept":[{"code":"a1","display":"A1"}]},
            {"code":"b","display":"B"},
            {"code":"e","display":"E","property":[{"code":"subsumedBy","valueCode":"b"},
                {"code":"subsumedBy","valueCode":"a"}]},
            {"code":"f","display":"F","concept":[{"code":"f1","display":"F1",
                "property":[{"code":"subsumedBy","valueCode":"b"}]}]}]})
}

#[test]
fn several_parents_flatten_a_whole_system_and_order_the_first_parent() {
    let catalog = Arc::new(
        Catalog::load(vec![], vec![task128_poly()])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let whole = expand_compose(&catalog, json!({"system":"urn:test:p128"}));
    let rows = &whole["expansion"]["contains"];
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("contains").is_none()),
        "{whole}"
    );
    assert_eq!(codes(rows), ["a", "e", "a1", "b", "f1", "f"], "{whole}");
    let isa = expand_compose(
        &catalog,
        json!({"system":"urn:test:p128","filter":[{"property":"concept","op":"is-a","value":"b"}]}),
    );
    assert_eq!(
        codes(&isa["expansion"]["contains"][0]["contains"]),
        ["e", "f1"],
        "{isa}"
    );
    let f1 = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:p128"}),
            json!({"name":"code","valueCode":"f1"}),
        ],
    );
    let parent = param(&f1, "property")
        .into_iter()
        .find(|p| p["part"][0]["valueCode"] == "parent")
        .unwrap();
    assert_eq!(parent["part"][1]["valueCode"], "b", "{f1}");
    let a = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":"urn:test:p128"}),
            json!({"name":"code","valueCode":"a"}),
        ],
    );
    let children: Vec<&str> = param(&a, "property")
        .into_iter()
        .filter(|p| p["part"][0]["valueCode"] == "child")
        .map(|p| p["part"][1]["valueCode"].as_str().unwrap())
        .collect();
    assert_eq!(children, ["e", "a1"], "{a}");
}

/// An installed code system answers its exact version only (provider.js
/// getCodeSystemProvider: url|version); a supplied one takes a semver pattern
/// (worker.js findInAdditionalResources, versionMatchesByAlgorithm).
#[test]
fn version_patterns_select_supplied_code_systems_only() {
    let installed = json!({"resourceType":"CodeSystem","url":"urn:test:v128","version":"4.0.1",
        "status":"active","content":"complete","concept":[{"code":"a"}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![installed.clone()]).unwrap());
    let refused = run_err(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:test:v128","version":"4.0.x"}]}}}),
        ],
    );
    assert_eq!(refused["issue"][0]["code"], "not-found", "{refused}");
    let empty = edition_files::empty_catalog();
    let found = run(
        &empty,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:test:v128","version":"4.0.x"}]}}}),
            json!({"name":"tx-resource","resource":installed}),
        ],
    );
    assert_eq!(codes(&found["expansion"]["contains"]), ["a"], "{found}");
}

/// An include's display of a code system resource's code, in the code system's language, is
/// the expansion's display; the code system's display is returned as a designation (SNOMED CT
/// acceptable, its language: none here) and the include's display is not listed again; asked
/// for a language the code system has no display in, an include designation in it is the
/// display (expand.js includeCode, FHIRsmith d7681bf9/fd98355a/d634e342; designations.js
/// preferredDesignation).
#[test]
fn an_include_display_is_a_designation_of_a_code_system_resource() {
    let catalog = Arc::new(Catalog::load(vec![], vec![task128_system()]).unwrap());
    let vs = |extra: Vec<Value>| {
        let mut params = vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
            "status":"active","language":"en","compose":{"include":[{"system":"urn:test:t128",
            "concept":[{"code":"red","display":"Crimson",
                "designation":[{"language":"de","value":"Rot"}]}]}]}}}),
        ];
        params.extend(extra);
        run(&catalog, "ValueSet", "expand", params)
    };
    let plain = vs(vec![
        json!({"name":"includeDesignations","valueBoolean":true}),
    ]);
    let row = &plain["expansion"]["contains"][0];
    assert_eq!(row["display"], "Crimson", "{plain}");
    let designations = row["designation"].as_array().unwrap();
    assert_eq!(
        designations[0],
        json!({"value":"Red","use":{"system":"http://snomed.info/sct","code":"900000000000549004"}}),
        "{plain}"
    );
    assert!(
        !designations.iter().any(|d| d["value"] == "Crimson"),
        "{plain}"
    );
    let german = vs(vec![json!({"name":"displayLanguage","valueCode":"de"})]);
    assert_eq!(
        german["expansion"]["contains"][0]["display"], "Rot",
        "{german}"
    );
}
