//! `$expand` of CPT (FHIRsmith's CPT database, converted by `tx-import convert cpt`) as the
//! JS engine answers it (FHIRsmith fba0dcd3, cs-cpt.js and tx/workers/expand.js
//! `includeCodes`), on a synthetic database of 1,198 codes and 2 modifiers: an expansion lists and walks at most 1,000 CPT codes (`expandLimitation`),
//! with an expansion-issue when that leaves codes off the page asked for; the total is every
//! code for a whole-system include and what the capped walk counted otherwise; only a
//! whole-system include gives the grammar reason; a text filter is refused.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CPT: &str = "http://www.ama-assn.org/go/cpt";

fn catalog() -> (tempfile::TempDir, Arc<Catalog>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cpt-synthetic.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE Information(name TEXT,value TEXT);
         CREATE TABLE Concepts(code TEXT UNIQUE,modifier INTEGER);
         CREATE TABLE Designations(code TEXT,type TEXT,sequence INTEGER,value TEXT);
         CREATE TABLE Properties(code TEXT,name TEXT,sequence INTEGER,value TEXT);
         INSERT INTO Information VALUES('version','2025');
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1198)
         INSERT INTO Concepts SELECT printf('%05d',10000+i),0 FROM n;
         INSERT INTO Concepts VALUES('M1',1),('M2',1);
         INSERT INTO Designations SELECT code,'display',1,'Synthetic '||code FROM Concepts;",
    )
    .unwrap();
    drop(db);
    let converted = dir.path().join("cpt-synthetic-t1.db");
    tx_import::importers::cpt::convert(&path, &converted, None).unwrap();
    let catalog = Arc::new(Catalog::load(vec![converted], vec![]).unwrap());
    (dir, catalog)
}

fn answer(
    catalog: &Arc<Catalog>,
    include: Vec<Value>,
    extra: Vec<Value>,
) -> Result<Value, fhirsmith_next::TxError> {
    compose_answer(catalog, json!({"include":include}), extra)
}

/// Another code system of two codes, and value sets to import: `urn:test:cpt-all` (all of
/// CPT), `urn:test:cpt-two` (two CPT codes).
fn resources() -> Vec<Value> {
    vec![
        json!({"resourceType":"CodeSystem","url":OTHER,"status":"active","content":"complete",
            "concept":[{"code":"a"},{"code":"b"}]}),
        json!({"resourceType":"ValueSet","url":"urn:test:cpt-all","status":"active",
            "compose":{"include":[{"system":CPT}]}}),
        json!({"resourceType":"ValueSet","url":"urn:test:cpt-two","status":"active",
            "compose":{"include":[{"system":CPT,"concept":[{"code":"10001"},{"code":"10002"}]}]}}),
    ]
}

const OTHER: &str = "urn:test:other";

fn compose_answer(
    catalog: &Arc<Catalog>,
    compose: Value,
    extra: Vec<Value>,
) -> Result<Value, fhirsmith_next::TxError> {
    let mut parameter = vec![
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
        "status":"active","url":"urn:test:cpt","compose":compose}}),
    ];
    parameter.extend(extra);
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(resources(), &p), "ValueSet", "expand", &p)
}

fn compose_expand(catalog: &Arc<Catalog>, compose: Value, extra: Vec<Value>) -> Value {
    let mut vs = compose_answer(catalog, compose, extra).unwrap();
    let issues = vs["contained"].take();
    let mut expansion = vs["expansion"].take();
    expansion["_issues"] = issues;
    expansion
}

fn expand(catalog: &Arc<Catalog>, include: Vec<Value>, extra: Vec<Value>) -> Value {
    let mut vs = answer(catalog, include, extra).unwrap();
    let issues = vs["contained"].take();
    let mut expansion = vs["expansion"].take();
    expansion["_issues"] = issues;
    expansion
}

/// The listed codes, and the message ids of the expansion's issues.
fn listed(expansion: &Value) -> (usize, Vec<String>) {
    let ids = expansion["_issues"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|oo| oo["issue"].as_array().cloned().unwrap_or_default())
        .filter_map(|i| i["extension"][0]["valueString"].as_str().map(str::to_owned))
        .collect();
    (expansion["contains"].as_array().map_or(0, Vec::len), ids)
}

fn s(name: &str, value: &str) -> Value {
    json!({"name":name,"valueString":value})
}

fn n(name: &str, value: i64) -> Value {
    json!({"name":name,"valueInteger":value})
}

fn reasons(expansion: &Value) -> Vec<&str> {
    expansion["extension"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed-reason")
        .filter_map(|e| e["valueString"].as_str())
        .collect()
}

fn unclosed(expansion: &Value) -> bool {
    expansion["extension"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|e| {
            e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed"
                && e["valueBoolean"] == true
        })
}

#[test]
fn a_whole_cpt_include_reports_every_code_while_its_capped_walk_is_within_the_limit() {
    let (_dir, catalog) = catalog();
    let whole = || vec![json!({"system":CPT})];
    // 1,200 codes over a limit of 1,100: the walk sees 1,000 of them
    let e = expand(&catalog, whole(), vec![n("count", 5), n("limit", 1100)]);
    assert_eq!(
        (e["total"].as_u64(), e["contains"].as_array().unwrap().len()),
        (Some(1200), 5)
    );
    let modifiers =
        json!({"system":CPT,"filter":[{"property":"modifier","op":"=","value":"true"}]});
    let e = expand(
        &catalog,
        vec![json!({"system":CPT}), modifiers],
        vec![n("count", 5), n("limit", 1100)],
    );
    assert_eq!(e["total"].as_u64(), Some(1200));
    // a limit below the cap: the walk reaches the limit, and there is no total
    let e = expand(&catalog, whole(), vec![n("count", 5), n("limit", 900)]);
    assert_eq!(e["total"], Value::Null);
    // another include is counted by the capped walk
    let unmodified =
        json!({"system":CPT,"filter":[{"property":"modified","op":"=","value":"false"}]});
    let e = expand(
        &catalog,
        vec![unmodified.clone()],
        vec![n("count", 5), n("limit", 1100)],
    );
    assert_eq!(e["total"].as_u64(), Some(1000));
    let e = expand(&catalog, vec![unmodified], vec![n("count", 0)]);
    assert_eq!(e["total"].as_u64(), Some(1000));
    assert_eq!(listed(&e), (0, vec![LIMITED.to_owned()]));
    let e = expand(&catalog, whole(), vec![n("count", 0)]);
    assert_eq!((e["total"].as_u64(), listed(&e)), (Some(1200), (0, vec![])));
}

const LIMITED: &str = "VALUESET_EXPANSION_CODESYSTEM_LIMITED";

#[test]
fn at_most_1000_cpt_codes_are_listed() {
    let (_dir, catalog) = catalog();
    let whole = || vec![json!({"system":CPT})];
    let e = expand(&catalog, whole(), vec![n("count", 1500)]);
    assert_eq!(listed(&e), (1000, vec![LIMITED.to_owned()]));
    assert_eq!(e["contains"][999]["code"], "11000");
    let e = expand(&catalog, whole(), vec![n("count", 5), n("offset", 998)]);
    assert_eq!(listed(&e), (2, vec![LIMITED.to_owned()]));
    let e = expand(&catalog, whole(), vec![n("count", 5), n("offset", 1100)]);
    assert_eq!(listed(&e), (0, vec![LIMITED.to_owned()]));
    // a page within the cap
    let e = expand(&catalog, whole(), vec![n("count", 5), n("offset", 995)]);
    assert_eq!(listed(&e), (5, vec![]));
    // no count: the walk stops at the cap, within the response limit
    let unmodified =
        json!({"system":CPT,"filter":[{"property":"modified","op":"=","value":"false"}]});
    let e = expand(&catalog, vec![unmodified], vec![]);
    assert_eq!(e["total"].as_u64(), Some(1000));
    assert_eq!(listed(&e), (1000, vec![LIMITED.to_owned()]));
    // a text filter is refused
    let refused = answer(&catalog, whole(), vec![s("filter", "Synthetic")]).unwrap_err();
    assert_eq!(refused.status, 422);
    assert_eq!(
        refused.message,
        format!("Text search is not supported for the code system '{CPT}'")
    );
}

#[test]
fn only_a_whole_cpt_include_gives_the_grammar_reason() {
    let (_dir, catalog) = catalog();
    let grammar = format!("The code System '{CPT}' has a grammar and so has infinite members");
    let modified =
        |v: &str| json!({"system":CPT,"filter":[{"property":"modified","op":"=","value":v}]});
    let e = expand(&catalog, vec![json!({"system":CPT})], vec![n("count", 5)]);
    assert!(unclosed(&e));
    assert_eq!(reasons(&e), [grammar.as_str()]);
    let e = expand(&catalog, vec![modified("true")], vec![n("count", 5)]);
    assert!(unclosed(&e));
    assert!(reasons(&e).is_empty());
    assert_eq!(e["total"].as_u64(), Some(0));
    let e = expand(
        &catalog,
        vec![modified("false"), modified("true")],
        vec![n("count", 5)],
    );
    assert!(unclosed(&e));
    assert!(reasons(&e).is_empty());
    let e = expand(&catalog, vec![modified("false")], vec![n("count", 5)]);
    assert!(!unclosed(&e));
    // Per HL7 CPT v2 (#542, cpt.js filtersNotClosed), an include is open only when EVERY filter
    // admits expressions, so combining `modified = false` and `modified = true` is closed.
    let both = json!({"system":CPT,"filter":[
        {"property":"modified","op":"=","value":"false"},
        {"property":"modified","op":"=","value":"true"}]});
    assert!(!unclosed(&expand(&catalog, vec![both], vec![n("count", 5)])));
}

/// FHIRsmith counts every CPT code an include of CPT walks against the cap, in compose order,
/// also when the value set has other code systems, a repeated code, or excludes; the total
/// is what each include added, and for a whole-system include of CPT with no excludes every
/// code (counted without a walk for count = 0). Probed against the JS engine (sqlite-v2
/// `aeeadaa9`, tx/workers/expand.js) with the real CPT database.
#[test]
fn the_cap_counts_the_cpt_codes_of_the_whole_compose() {
    let (_dir, catalog) = catalog();
    let whole = || json!({"system":CPT});
    let other = || json!({"system":OTHER});
    let unmodified =
        || json!({"system":CPT,"filter":[{"property":"modified","op":"=","value":"false"}]});
    let two = || json!({"system":CPT,"concept":[{"code":"10001"},{"code":"10002"}]});
    let total = |e: &Value| e["total"].as_u64();
    let limited = || vec![LIMITED.to_owned()];
    let e = compose_expand(
        &catalog,
        json!({"include":[whole(), other()]}),
        vec![n("count", 1500)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1202), (1002, limited())));
    assert_eq!(e["contains"][1001]["code"], "b");
    let e = compose_expand(
        &catalog,
        json!({"include":[whole(), other()]}),
        vec![n("count", 5)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1202), (5, vec![])));
    let e = compose_expand(
        &catalog,
        json!({"include":[whole(), other()]}),
        vec![n("count", 5), n("offset", 998)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1202), (4, limited())));
    // a filtered include: what its capped walk added
    let e = compose_expand(
        &catalog,
        json!({"include":[other(), unmodified()]}),
        vec![n("count", 0)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1002), (0, limited())));
    let e = compose_expand(&catalog, json!({"include":[unmodified(), other()]}), vec![]);
    assert_eq!((total(&e), listed(&e)), (Some(1002), (1002, limited())));
    // repeated codes count against the cap; with count = 0 the whole system is counted
    // without a walk, and the codes before it are counted again
    let e = compose_expand(
        &catalog,
        json!({"include":[two(), whole()]}),
        vec![n("count", 1500)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1202), (998, limited())));
    let e = compose_expand(
        &catalog,
        json!({"include":[two(), whole()]}),
        vec![n("count", 0)],
    );
    assert_eq!(total(&e), Some(1202));
    let e = compose_expand(
        &catalog,
        json!({"include":[whole(), unmodified(), other()]}),
        vec![n("count", 0)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(2202), (0, limited())));
    // an exclude, of any system: the whole system is walked, and counted as walked
    let e = compose_expand(
        &catalog,
        json!({"include":[whole()],"exclude":[{"system":OTHER,"concept":[{"code":"a"}]}]}),
        vec![n("count", 0)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1000), (0, limited())));
}

/// An imported value set is expanded on its own: it lists at most 1,000 CPT codes, which do
/// not count against the importing expansion's cap and are listed without an issue. An
/// include of CPT with imports and no filters walks the whole code system and stops at the
/// cap; one with a filter tests the imports first. An exclude of value sets alone leaves the
/// expansion without a total.
#[test]
fn an_imported_value_set_lists_at_most_1000_cpt_codes() {
    let (_dir, catalog) = catalog();
    let all = || json!({"valueSet":["urn:test:cpt-all"]});
    let total = |e: &Value| e["total"].as_u64();
    let e = compose_expand(&catalog, json!({"include":[all()]}), vec![n("count", 1500)]);
    assert_eq!((total(&e), listed(&e)), (Some(1000), (1000, vec![])));
    let e = compose_expand(
        &catalog,
        json!({"include":[all(), {"system":CPT}]}),
        vec![n("count", 0)],
    );
    assert_eq!(total(&e), Some(2200));
    let e = compose_expand(
        &catalog,
        json!({"include":[{"valueSet":["urn:test:cpt-all"],"system":CPT}]}),
        vec![n("count", 1500)],
    );
    assert_eq!(
        (total(&e), listed(&e)),
        (Some(1000), (1000, vec![LIMITED.to_owned()]))
    );
    let e = compose_expand(
        &catalog,
        json!({"include":[{"valueSet":["urn:test:cpt-all"],"system":CPT,
            "filter":[{"property":"modified","op":"=","value":"false"}]}]}),
        vec![n("count", 1500)],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1000), (1000, vec![])));
    let e = compose_expand(
        &catalog,
        json!({"include":[{"system":CPT}],"exclude":[{"valueSet":["urn:test:cpt-two"]}]}),
        vec![n("count", 0)],
    );
    assert_eq!(e["total"], Value::Null);
    let e = compose_expand(
        &catalog,
        json!({"include":[{"system":CPT,"concept":[{"code":"10001"},{"code":"10003"}]}],
            "exclude":[{"system":CPT,"valueSet":["urn:test:cpt-two"]}]}),
        vec![],
    );
    assert_eq!((total(&e), listed(&e)), (Some(1), (1, vec![])));
}

/// FHIRsmith decides closedness by an include's own system and filters, never by what it
/// imports (tx/workers/expand.js expandValueSet; task 91 shapes vs JS f394a293 and fba0dcd3,
/// task 97): an import of all of CPT leaves the expansion closed without a reason; an include
/// of CPT with a value set and no filter walks the whole system, so it is open with the
/// grammar reason; one with `modified = true` among its filters is open without a reason.
#[test]
fn imports_do_not_open_the_importing_expansion() {
    let (_dir, catalog) = catalog();
    let expand =
        |include: Value| compose_expand(&catalog, json!({"include":include}), vec![n("count", 5)]);
    let grammar = format!("The code System '{CPT}' has a grammar and so has infinite members");
    for include in [
        json!([{"valueSet":["urn:test:cpt-all"]}]),
        json!([{"valueSet":["urn:test:cpt-all"]}, {"system":OTHER}]),
        json!([{"valueSet":["urn:test:cpt-two"]}]),
    ] {
        let e = expand(include.clone());
        assert!(!unclosed(&e) && reasons(&e).is_empty(), "{include} {e}");
    }
    let e = expand(json!([{"valueSet":["urn:test:cpt-two"],"system":CPT}]));
    assert!(unclosed(&e), "{e}");
    assert_eq!(reasons(&e), [grammar.as_str()]);
    let e = expand(json!([{"valueSet":["urn:test:cpt-two"],"system":CPT,
        "filter":[{"property":"modified","op":"=","value":"true"}]}]));
    assert!(unclosed(&e) && reasons(&e).is_empty(), "{e}");
    // the whole of CPT, not imported, is open with the reason, as before
    let e = expand(json!([{"system":CPT}]));
    assert!(unclosed(&e));
    assert_eq!(reasons(&e), [grammar.as_str()]);
}
