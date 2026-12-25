//! The six version-rule parameters as FHIRsmith applies them: the -system-version and
//! -valueset-version forms of a rule are one list looked up by canonical URL
//! (tx/params.js rulesForSystem, tx/workers/worker.js determineVersionBase), except for the
//! checks: check-system-version chooses no version and checks the one chosen without it,
//! check-valueset-version chooses one when nothing else does and checks nothing
//! (worker.js determineVersionBase, checkVersion: December 2026).
//! The fixture versions are semantic versions so that the later one is the default: among
//! supplied versions that are not, FHIRsmith keeps the first (tests/supplied_versions.rs).
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn resources() -> Vec<Value> {
    let system = |version: &str, code: &str| {
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:t:cs",
            "version":version,"status":"active","content":"complete","concept":[{"code":code}]}})
    };
    let set = |url: &str, version: &str, include: Value| {
        json!({"name":"tx-resource","resource":{"resourceType":"ValueSet","url":url,
            "version":version,"status":"active","compose":{"include":[include]}}})
    };
    vec![
        system("1.0", "one"),
        system("2.0", "two"),
        set(
            "urn:t:vs",
            "1.0",
            json!({"system":"urn:t:cs","version":"1.0"}),
        ),
        set(
            "urn:t:vs",
            "2.0",
            json!({"system":"urn:t:cs","version":"2.0"}),
        ),
        set("urn:t:outer", "1.0", json!({"valueSet":["urn:t:vs"]})),
        set("urn:t:pinned", "1.0", json!({"valueSet":["urn:t:vs|1.0"]})),
        set("urn:t:cs-open", "1.0", json!({"system":"urn:t:cs"})),
        set(
            "urn:t:cs-pinned",
            "1.0",
            json!({"system":"urn:t:cs","version":"1.0"}),
        ),
    ]
}

fn run(operation: &str, extra: Vec<Value>) -> Result<Value, fhirsmith_next::TxError> {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut parameter = resources();
    parameter.extend(extra);
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), "ValueSet", operation, &p)
}

fn url(value: &str) -> Value {
    json!({"name":"url","valueUri":value})
}

fn rule(name: &str, value: &str) -> Value {
    json!({"name":name,"valueCanonical":value})
}

/// The codes of an expansion and the version rules it reports as applied.
fn expand(set: &str, rules: Vec<Value>) -> (Vec<String>, Vec<(String, String)>) {
    let mut extra = vec![url(set)];
    extra.extend(rules);
    let out = run("expand", extra).unwrap();
    let codes = out["expansion"]["contains"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| r["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default();
    let applied = out["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"].as_str().unwrap().ends_with("-version"))
        .map(|p| {
            (
                p["name"].as_str().unwrap().to_owned(),
                p["valueUri"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    (codes, applied)
}

const NAMES: [&str; 6] = [
    "system-version",
    "force-system-version",
    "check-system-version",
    "default-valueset-version",
    "force-valueset-version",
    "check-valueset-version",
];

#[test]
fn any_rule_but_a_system_check_selects_the_version_of_an_unpinned_import_and_none_touches_a_pinned_one()
 {
    for name in NAMES {
        let (codes, applied) = expand("urn:t:outer", vec![rule(name, "urn:t:vs|1.0")]);
        if name == "check-system-version" {
            assert_eq!(codes, ["two"], "{name}");
            assert!(applied.is_empty(), "{name}: {applied:?}");
        } else {
            assert_eq!(codes, ["one"], "{name}");
            assert_eq!(
                applied,
                [(name.to_owned(), "urn:t:vs|1.0".to_owned())],
                "{name}"
            );
        }
        let (codes, applied) = expand("urn:t:pinned", vec![rule(name, "urn:t:vs|2.0")]);
        assert_eq!(codes, ["one"], "{name}");
        assert!(applied.is_empty(), "{name}: {applied:?}");
    }
    assert_eq!(expand("urn:t:outer", vec![]).0, ["two"]);
}

#[test]
fn the_valueset_forms_apply_to_a_code_system_as_the_system_forms_do_but_the_checks() {
    let refused = |set: &str, name: &str, canonical: &str| {
        let err = run("expand", vec![url(set), rule(name, canonical)]).unwrap_err();
        (err.status, err.message)
    };
    for name in NAMES {
        if name == "check-system-version" {
            // the default (2.0) is used, and fails the check
            assert_eq!(
                refused("urn:t:cs-open", name, "urn:t:cs|1.0"),
                (
                    400,
                    "The version '2.0' is not allowed for system 'urn:t:cs': required to be '1.0' by a version-check parameter".to_owned()
                )
            );
            continue;
        }
        let (codes, applied) = expand("urn:t:cs-open", vec![rule(name, "urn:t:cs|1.0")]);
        assert_eq!(codes, ["one"], "{name}");
        assert_eq!(
            applied,
            [(name.to_owned(), "urn:t:cs|1.0".to_owned())],
            "{name}"
        );
    }
    for name in ["force-system-version", "force-valueset-version"] {
        let (codes, applied) = expand("urn:t:cs-pinned", vec![rule(name, "urn:t:cs|2.0")]);
        assert_eq!(codes, ["two"], "{name}");
        assert_eq!(
            applied,
            [(name.to_owned(), "urn:t:cs|2.0".to_owned())],
            "{name}"
        );
    }
    for name in [
        "system-version",
        "default-valueset-version",
        "check-valueset-version",
    ] {
        let (codes, applied) = expand("urn:t:cs-pinned", vec![rule(name, "urn:t:cs|2.0")]);
        assert_eq!(codes, ["one"], "{name}");
        assert!(applied.is_empty(), "{name}: {applied:?}");
    }
    assert_eq!(
        refused("urn:t:cs-pinned", "check-system-version", "urn:t:cs|2.0"),
        (
            400,
            "The version '1.0' is not allowed for system 'urn:t:cs': required to be '2.0' by a version-check parameter".to_owned()
        )
    );
}

/// Two different versions from one kind of rule for one canonical are the client's error
/// (worker.js determineVersionBase, FHIRsmith #456); the same version twice is not, nor two
/// defaults where an override or the include decides the version.
#[test]
fn two_different_versions_from_one_kind_of_rule_are_refused() {
    let refused = |set: &str, rules: Vec<Value>| {
        let mut extra = vec![url(set)];
        extra.extend(rules);
        let err = run("expand", extra).unwrap_err();
        (err.status, err.code, err.message)
    };
    assert_eq!(
        refused(
            "urn:t:cs-open",
            vec![
                rule("system-version", "urn:t:cs|1.0"),
                rule("default-valueset-version", "urn:t:cs|2.0")
            ]
        ),
        (
            400,
            "exception".to_owned(),
            "Multiple default versions found for system urn:t:cs: '1.0', '2.0'".to_owned()
        )
    );
    assert_eq!(
        refused(
            "urn:t:cs-pinned",
            vec![
                rule("force-valueset-version", "urn:t:cs|2.0"),
                rule("force-system-version", "urn:t:cs|1.0")
            ]
        ),
        (
            400,
            "exception".to_owned(),
            "Multiple version overrides found for system urn:t:cs: '2.0', '1.0'".to_owned()
        )
    );
    let same = vec![
        rule("system-version", "urn:t:cs|1.0"),
        rule("system-version", "urn:t:cs|1.0"),
    ];
    assert_eq!(expand("urn:t:cs-open", same).0, ["one"]);
    let decided = |set: &str, mut rules: Vec<Value>| {
        rules.push(rule("system-version", "urn:t:cs|1.0"));
        rules.push(rule("system-version", "urn:t:cs|2.0"));
        expand(set, rules).0
    };
    assert_eq!(decided("urn:t:cs-pinned", vec![]), ["one"]);
    assert_eq!(
        decided(
            "urn:t:cs-open",
            vec![rule("force-system-version", "urn:t:cs|2.0")]
        ),
        ["two"]
    );
    // a rule for a code system the request does not use refuses nothing
    let unused = vec![
        rule("force-system-version", "urn:t:other|1"),
        rule("force-system-version", "urn:t:other|2"),
    ];
    assert_eq!(expand("urn:t:cs-pinned", unused).0, ["one"]);
}

#[test]
fn a_rule_selects_the_value_set_a_validation_names_but_not_the_one_an_expansion_names() {
    let validate = |extra: Vec<Value>| {
        let mut p = vec![
            url("urn:t:vs"),
            json!({"name":"code","valueCode":"one"}),
            json!({"name":"system","valueUri":"urn:t:cs"}),
            json!({"name":"systemVersion","valueString":"1.0"}),
        ];
        p.extend(extra);
        let out = run("validate-code", p).unwrap();
        out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            .as_bool()
            .unwrap()
    };
    assert!(!validate(vec![]));
    for name in NAMES {
        // (check-system-version chooses no version, and checks no value set's)
        assert_eq!(
            validate(vec![rule(name, "urn:t:vs|1.0")]),
            name != "check-system-version",
            "{name}"
        );
        let (codes, applied) = expand("urn:t:vs", vec![rule(name, "urn:t:vs|1.0")]);
        assert_eq!(codes, ["two"], "{name}");
        assert!(applied.is_empty(), "{name}: {applied:?}");
    }
    let stated = json!({"name":"valueSetVersion","valueString":"2.0"});
    // an override replaces a stated version; a default or a check yields to it
    assert!(validate(vec![
        stated.clone(),
        rule("force-valueset-version", "urn:t:vs|1.0")
    ]));
    assert!(!validate(vec![
        stated.clone(),
        rule("default-valueset-version", "urn:t:vs|1.0")
    ]));
    assert!(!validate(vec![
        stated,
        rule("check-valueset-version", "urn:t:vs|1.0")
    ]));
}
