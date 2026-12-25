//! Task 155: behaviours fixed after task 149's adversarial requests. A search parameter given
//! more than once is read as FHIR reads it (AND); JSON nested beyond serde_json's 128 levels
//! is read, up to `json_deep::MAX_DEPTH`, and a deeper body is a clean 400; a supplied code
//! system nested more than 100 concept levels deep is refused as FHIRsmith refuses it; a UCUM
//! unit of more than 100 terms and brackets is refused as FHIRsmith refuses it; one status
//! warning for the codings of a CodeableConcept, as FHIRsmith gives.
use crate::common::fhir::{param, run};
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn issues(answer: &Value) -> Vec<(String, String)> {
    param(answer, "issues")
        .map(|p| {
            p["resource"]["issue"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    (
                        i["severity"].as_str().unwrap().to_owned(),
                        i["details"]["text"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A code system whose concepts nest `depth` levels deep, `c1` at the top and `c<depth>` the
/// deepest.
fn nested(depth: usize) -> Value {
    let mut concept = json!({"code":format!("c{depth}")});
    for level in (1..depth).rev() {
        concept = json!({"code":format!("c{level}"),"concept":[concept]});
    }
    json!({"resourceType":"CodeSystem","url":"urn:test:nested","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a","concept":[concept]})
}

#[test]
fn a_code_system_nested_up_to_100_levels_is_read_and_one_deeper_is_refused_as_fhirsmith_refuses_it()
{
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let subsumes = |depth: usize| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"tx-resource","resource":nested(depth)},
            {"name":"system","valueUri":"urn:test:nested"},
            {"name":"codeA","valueCode":"c1"},
            {"name":"codeB","valueCode":format!("c{depth}")}]});
        // read from its text, as a request is: deeper than serde_json's own limit
        let text = serde_json::to_string(&p).unwrap();
        assert!(depth != 100 || serde_json::from_str::<Value>(&text).is_err());
        let p: Value = fhirsmith_next::json_deep::from_str(&text).unwrap();
        execute(&catalog.view(vec![], &p), "CodeSystem", "subsumes", &p)
    };
    for depth in [60, 100] {
        let answer = subsumes(depth).unwrap();
        assert_eq!(param(&answer, "outcome").unwrap()["valueCode"], "subsumes");
    }
    let refused = subsumes(101).unwrap_err();
    assert_eq!((refused.status, refused.code.as_str()), (400, "structure"));
    assert_eq!(
        refused.message,
        "Invalid CodeSystem: concept is nested more than 100 levels deep, which is not supported (in urn:test:nested|1)"
    );
}

/// A unit FHIRsmith's UCUM parser refuses (tx/library/ucum-parsers.js: more than 20
/// components, brackets nested more than 10 deep, a signed number, a stray ')', two
/// annotations together) is not valid, with its message.
#[test]
fn a_ucum_unit_fhirsmith_cannot_parse_is_refused_as_fhirsmith_refuses_it() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let validate = |code: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"system","valueUri":"http://unitsofmeasure.org"}),
                json!({"name":"code","valueCode":code}),
            ],
        )
    };
    let product = |n: usize| vec!["m"; n].join(".");
    let brackets = |n: usize| format!("{}m{}", "(".repeat(n), ")".repeat(n));
    for code in [product(20), brackets(10), "m{a}.{b}".to_owned()] {
        assert_eq!(
            param(&validate(&code), "result").unwrap()["valueBoolean"],
            true,
            "{code}"
        );
    }
    for (code, reason) in [
        (
            product(21),
            "Too many components in the unit expression (limit is 20) at character 41",
        ),
        (
            brackets(11),
            "Brackets are nested too deeply (limit is 10) at character 11",
        ),
        (
            "m)".to_owned(),
            "Unexpected ')': the unit was not parsed completely at character 2",
        ),
        (
            "m.-2".to_owned(),
            "A number can't have a sign (only an exponent can) at character 3",
        ),
        (
            "m{a}{b}".to_owned(),
            "An annotation can't follow another annotation at character 5",
        ),
    ] {
        let answer = validate(&code);
        assert_eq!(param(&answer, "result").unwrap()["valueBoolean"], false);
        let reason = format!("Error processing unit '{code}': {reason}");
        assert!(
            issues(&answer).iter().any(|(_, text)| *text == reason),
            "{:?}",
            issues(&answer)
        );
    }
}

/// A server on a manifest of `resources` (written to `dir`).
struct Server(crate::common::server::TestServer);
impl Server {
    fn start(dir: &Path, resources: &[Value]) -> Self {
        let mut names = vec![];
        for (i, r) in resources.iter().enumerate() {
            let name = format!("r{i}.json");
            std::fs::write(dir.join(&name), serde_json::to_vec(r).unwrap()).unwrap();
            names.push(name);
        }
        let manifest = dir.join("manifest.json");
        std::fs::write(
            &manifest,
            serde_json::to_vec(
                &json!({"listen":"127.0.0.1:0","session_db":"sessions.sqlite",
                "resources":names,"supplement_index_dir":"supplements"}),
            )
            .unwrap(),
        )
        .unwrap();
        let store = dir.join("store");
        Self(
            crate::common::server::TestServer::builder(&manifest)
                .package_store(store.to_str().unwrap())
                .ready_needle("http://")
                .start(),
        )
    }
    /// The status and JSON body of a request.
    fn send(&self, method: &str, path: &str, body: Option<&[u8]>) -> (u16, Value) {
        let (status, _, bytes) = self.0.send_raw(
            method,
            &format!("/r4/{path}"),
            &[],
            body.map(|b| ("application/fhir+json", b)),
        );
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }
}

fn ids(bundle: &Value) -> Vec<String> {
    let mut ids: Vec<String> = bundle["entry"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|e| e["resource"]["url"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

#[test]
fn a_repeated_search_parameter_matches_what_every_value_matches_and_json_nests_to_a_bound() {
    let dir = tempfile::tempdir().unwrap();
    let vs = |url: &str, name: &str| {
        json!({"resourceType":"ValueSet","url":url,"version":"1","name":name,"status":"active",
            "compose":{"include":[{"system":"urn:test:cs"}]}})
    };
    let cs = |url: &str, name: &str| {
        json!({"resourceType":"CodeSystem","url":url,"version":"1","name":name,"status":"active",
            "content":"complete","concept":[{"code":"a"}]})
    };
    let server = Server::start(
        dir.path(),
        &[
            vs("urn:test:vs1", "AlphaBeta"),
            vs("urn:test:vs2", "Alpha"),
            vs("urn:test:vs3", "Beta"),
            cs("urn:test:cs", "AlphaBeta"),
            cs("urn:test:cs2", "Alpha"),
        ],
    );
    // FHIR search: a parameter given twice is AND
    let (status, bundle) = server.send("GET", "ValueSet?name=alpha&name=beta", None);
    assert_eq!(status, 200, "{bundle}");
    assert_eq!(ids(&bundle), ["urn:test:vs1"]);
    assert_eq!(bundle["total"], 1);
    let (status, bundle) = server.send("GET", "ValueSet?name=alpha&name=alpha", None);
    assert_eq!(status, 200);
    assert_eq!(ids(&bundle), ["urn:test:vs1", "urn:test:vs2"]);
    let (status, bundle) = server.send("GET", "CodeSystem?name=alpha&name=beta", None);
    assert_eq!(status, 200, "{bundle}");
    assert_eq!(ids(&bundle), ["urn:test:cs"]);
    // the links give the parameter as it was given
    let link = bundle["link"][0]["url"].as_str().unwrap();
    assert!(link.contains("name=alpha&name=beta"), "{link}");

    // JSON nested past serde_json's 128 levels, up to the bound, is read; deeper is a 400
    let deep = |levels: usize| {
        format!(
            r#"{{"resourceType":"Parameters","extension":{}{},"parameter":[{{"name":"system","valueUri":"urn:test:cs"}},{{"name":"code","valueCode":"a"}}]}}"#,
            "[".repeat(levels - 1),
            "]".repeat(levels - 1)
        )
    };
    let (status, answer) = server.send(
        "POST",
        "CodeSystem/$validate-code",
        Some(deep(fhirsmith_next::json_deep::MAX_DEPTH).as_bytes()),
    );
    assert_eq!(status, 200, "{answer}");
    for levels in [fhirsmith_next::json_deep::MAX_DEPTH + 1, 10_000, 200_000] {
        let (status, answer) = server.send(
            "POST",
            "CodeSystem/$validate-code",
            Some(deep(levels).as_bytes()),
        );
        assert_eq!(status, 400, "{answer}");
        assert_eq!(answer["resourceType"], "OperationOutcome");
        let text = answer["issue"][0]["details"]["text"].as_str().unwrap();
        assert!(
            text.starts_with("Invalid JSON: nested more than 512 levels deep at line 1 column"),
            "{text}"
        );
    }
    // a code system whose concepts nest 100 levels deep, as a request's text
    let body = json!({"resourceType":"Parameters","parameter":[
        {"name":"tx-resource","resource":nested(100)},
        {"name":"url","valueUri":"urn:test:nested"},
        {"name":"code","valueCode":"c100"}]});
    let (status, answer) = server.send(
        "POST",
        "CodeSystem/$validate-code",
        Some(&serde_json::to_vec(&body).unwrap()),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(param(&answer, "result").unwrap()["valueBoolean"], true);
    // and the server is still up
    assert_eq!(server.send("GET", "metadata", None).0, 200);
}

#[test]
fn the_codings_of_a_codeable_concept_have_one_inactive_warning_the_first_inactive_codings() {
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":"urn:test:status","version":"1",
                "status":"active","content":"complete",
                "property":[{"code":"inactive","type":"boolean"}],
                "concept":[{"code":"a"},
                    {"code":"b","property":[{"code":"inactive","valueBoolean":true}]},
                    {"code":"c","property":[{"code":"inactive","valueBoolean":true}]}]}),
            ],
        )
        .unwrap(),
    );
    let coding = |code: &str| json!({"system":"urn:test:status","code":code});
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![json!({"name":"codeableConcept","valueCodeableConcept":
            {"coding":[coding("a"),coding("c"),coding("b")]}})],
    );
    let inactive: Vec<String> = issues(&answer)
        .into_iter()
        .filter(|(_, text)| text.contains("has a status of"))
        .map(|(_, text)| text)
        .collect();
    assert_eq!(inactive.len(), 1, "{inactive:?}");
    assert!(inactive[0].starts_with("The concept 'c' "), "{inactive:?}");
    let message = param(&answer, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(!message.contains("'b'"), "{message}");
}
