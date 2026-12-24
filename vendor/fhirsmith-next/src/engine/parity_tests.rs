//! Each FHIRsmith bug the parity profile can switch off (`crate::parity::Bug`): reproduced by
//! default, the specification's answer with the `spec` preset.
use super::*;
use crate::Catalog;
use crate::parity::Parity;
use std::sync::Arc;

fn run(
    parity: Parity,
    resources: Vec<Value>,
    supplied: Vec<Value>,
    kind: &str,
    op: &str,
    params: Vec<Value>,
) -> Tx<Value> {
    let cat = Arc::new(Catalog::load(vec![], resources)?.with_parity(parity));
    let params = parameters(params);
    execute(&cat.view(supplied, &params), kind, op, &params)
}

fn code_system(url: &str, content: &str, hierarchy_meaning: Option<&str>) -> Value {
    let mut cs = json!({"resourceType":"CodeSystem","url":url,"version":"1","content":content,
        "caseSensitive":true,"concept":[
            {"code":"a","display":"Apple","concept":[{"code":"b","display":"Banana"}]},
            {"code":"d","display":"Date"}]});
    if let Some(meaning) = hierarchy_meaning {
        cs["hierarchyMeaning"] = meaning.into();
    }
    cs
}

fn message(r: &Value) -> String {
    list(r, "parameter")
        .iter()
        .find(|p| p["name"] == "message")
        .and_then(|p| p["valueString"].as_str())
        .unwrap_or_default()
        .to_owned()
}

fn subsumes(parity: Parity, cs: Value) -> Tx<Value> {
    run(
        parity,
        vec![cs],
        vec![],
        "CodeSystem",
        "subsumes",
        vec![
            part("system", "valueUri", "urn:cs"),
            part("codeA", "valueCode", "a"),
            part("codeB", "valueCode", "b"),
        ],
    )
}

fn outcome(r: &Value) -> &str {
    list(r, "parameter")
        .iter()
        .find(|p| p["name"] == "outcome")
        .and_then(|p| p["valueCode"].as_str())
        .unwrap_or_default()
}

/// One `valueset-unclosed` and one `valueset-unclosed-reason`, the reasons joined, for
/// fragment code systems named by several clauses, whatever the profile (expand.js
/// #singleUnclosed, upstream 66b25c2e; formerly UPSTREAM-BUG-002).
#[test]
fn fragment_unclosed_extension() {
    let vs = json!({"resourceType":"ValueSet","url":"urn:vs","status":"active","compose":{"include":[
        {"system":"urn:cs","concept":[{"code":"a"}]},
        {"system":"urn:cs","concept":[{"code":"d"}]},
        {"system":"urn:cs2","concept":[{"code":"a"}]}]}});
    for parity in [Parity::default(), Parity::SPEC] {
        let r = run(
            parity,
            vec![
                code_system("urn:cs", "fragment", None),
                code_system("urn:cs2", "fragment", None),
                vs.clone(),
            ],
            vec![],
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:vs")],
        )
        .unwrap();
        let extensions = list(&r["expansion"], "extension");
        let of = |suffix: &str| -> Vec<&Value> {
            extensions
                .iter()
                .filter(|e| field(e, "url").is_some_and(|u| u.ends_with(suffix)))
                .collect()
        };
        assert_eq!(of("/valueset-unclosed").len(), 1);
        let reasons = of("/valueset-unclosed-reason");
        assert_eq!(reasons.len(), 1);
        assert_eq!(
            reasons[0]["valueString"],
            "This extension is based on a fragment of the code system urn:cs; \
             This extension is based on a fragment of the code system urn:cs2"
        );
    }
}

/// An `example` code system version is listed, as known but unusable, whatever the profile
/// (worker.js listVersions / presentVersionList, upstream 66b25c2e; formerly
/// UPSTREAM-BUG-003).
#[test]
fn rejected_example_version_is_listed_as_unusable() {
    let example = {
        let mut cs = code_system("urn:cs", "example", None);
        cs["version"] = "2".into();
        cs
    };
    let vs = json!({"resourceType":"ValueSet","url":"urn:vs","status":"active","compose":{"include":[
        {"system":"urn:cs","version":"9"}]}});
    for parity in [Parity::default(), Parity::SPEC] {
        let message = run(
            parity,
            vec![code_system("urn:cs", "complete", None), vs.clone()],
            vec![example.clone()],
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:vs")],
        )
        .unwrap_err()
        .message;
        assert!(
            message.ends_with(
                "Valid versions: 1 or 2 (known, but its content is example, so it can't be used)"
            ),
            "{message}"
        );
    }
}

/// UPSTREAM-BUG-004: `$subsumes` refuses a code system whose hierarchy is `part-of` whatever
/// the profile (FHIRsmith main 66b25c2e); the bug is left in `subsumesTest` alone.
#[test]
fn part_of_hierarchy_is_not_subsumption() {
    let cs = code_system("urn:cs", "complete", Some("part-of"));
    for parity in [Parity::default(), Parity::SPEC] {
        let e = subsumes(parity, cs.clone()).unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (422, "not-supported"));
    }
}

/// UPSTREAM-BUG-005: `$subsumes` answers from a fragment code system.
#[test]
fn subsumes_reads_a_fragment() {
    let cs = code_system("urn:cs", "fragment", None);
    assert!(subsumes(Parity::default(), cs.clone()).is_err());
    assert_eq!(outcome(&subsumes(Parity::SPEC, cs).unwrap()), "subsumes");
}

/// A `designation-usage#display` designation is offered as a valid display in a
/// wrong-display message, whatever the profile (designations.js isDisplay, upstream
/// 66b25c2e; formerly UPSTREAM-BUG-012).
#[test]
fn display_use_designation_is_offered() {
    let mut cs = code_system("urn:cs", "complete", None);
    cs["concept"][1]["designation"] = json!([{"use":{
        "system":"http://terminology.hl7.org/CodeSystem/designation-usage","code":"display"},
        "value":"Dried date"}]);
    for parity in [Parity::default(), Parity::SPEC] {
        let text = message(
            &run(
                parity,
                vec![cs.clone()],
                vec![],
                "CodeSystem",
                "validate-code",
                vec![
                    part("url", "valueUri", "urn:cs"),
                    part("code", "valueCode", "d"),
                    part("display", "valueString", "Fig"),
                ],
            )
            .unwrap(),
        );
        assert!(
            text.contains("one of 2 choices") && text.contains("'Dried date'"),
            "{text}"
        );
    }
}
