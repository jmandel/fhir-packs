//! A CPT edition converted by `tx-import convert cpt` and served through the ordinary
//! tx-terminology/1 reader, answering as FHIRsmith's CPT provider does (tx/cs/cs-cpt.js):
//! the listing in source order, the `kind` / `modifier` / `modified` filters, codes with
//! modifiers (`behaviour.grammar` = `cpt`) and the rules that refuse some of them, and the
//! concept facts as the provider presents them. The database is synthetic (invented codes,
//! and the modifier codes the provider's rules name).
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CPT: &str = "http://www.ama-assn.org/go/cpt";

fn legacy(path: &std::path::Path) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE Information(name TEXT,value TEXT);
         CREATE TABLE Concepts(code TEXT UNIQUE,modifier INTEGER);
         CREATE TABLE Designations(code TEXT,type TEXT,sequence INTEGER,value TEXT);
         CREATE TABLE Properties(code TEXT,name TEXT,sequence INTEGER,value TEXT);
         INSERT INTO Information VALUES('version','2027');
         INSERT INTO Concepts VALUES('99202',0),('0001F',0),('25',1),('57',1),('0042T',0);
         INSERT INTO Designations VALUES
           ('99202','display',2,'Synthetic concept'),
           ('99202','med',1,'SYNTHETIC'),
           ('0001F','display',0,'Category II measure'),
           ('25','display',0,'Modifier twenty-five: Separate E/M'),
           ('57','display',0,'Decision for surgery'),
           ('0042T','display',0,'Category III procedure');
         INSERT INTO Properties VALUES
           ('99202','kind',2,'code'),
           ('25','kind',0,'general'),
           ('57','kind',0,'general');",
    )
    .unwrap();
}

fn catalog() -> (tempfile::TempDir, Arc<Catalog>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cpt.db");
    legacy(&path);
    let converted = dir.path().join("cpt-t1.db");
    tx_import::importers::cpt::convert(&path, &converted, None).unwrap();
    let catalog = Arc::new(Catalog::load(vec![converted], vec![]).unwrap());
    (dir, catalog)
}

fn run(catalog: &Arc<Catalog>, kind: &str, op: &str, parameter: Value) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    match execute(&catalog.view(vec![], &p), kind, op, &p) {
        Ok(v) => v,
        Err(e) => json!({"error": e.to_string()}),
    }
}

fn expand(catalog: &Arc<Catalog>, filters: Value, offset: i64, count: i64) -> (i64, Vec<String>) {
    let include = if filters.is_null() {
        json!({"system":CPT})
    } else {
        json!({"system":CPT,"filter":filters})
    };
    let vs = run(
        catalog,
        "ValueSet",
        "expand",
        json!([{"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[include]}}},
            {"name":"offset","valueInteger":offset},{"name":"count","valueInteger":count}]),
    );
    let e = &vs["expansion"];
    let codes = e["contains"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| c["code"].as_str().unwrap().to_owned())
        .collect();
    (e["total"].as_i64().unwrap_or(-1), codes)
}

fn lookup(catalog: &Arc<Catalog>, code: &str, extra: Value) -> Value {
    let mut parameter = vec![
        json!({"name":"system","valueUri":CPT}),
        json!({"name":"code","valueCode":code}),
    ];
    parameter.extend(extra.as_array().cloned().unwrap_or_default());
    run(catalog, "CodeSystem", "lookup", Value::Array(parameter))
}

/// The `(code, value)` pairs of the parameters named `name` with parts.
fn parts(p: &Value, name: &str) -> Vec<(String, String)> {
    p["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["name"] == name)
        .map(|x| {
            let part = |n: &str| {
                x["part"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|q| q["name"] == n)
                    .map(|q| {
                        q.as_object()
                            .unwrap()
                            .iter()
                            .find(|(k, _)| k.starts_with("value"))
                            .map(|(_, v)| v.as_str().unwrap_or_default().to_owned())
                            .unwrap_or_default()
                    })
                    .unwrap_or_default()
            };
            (part("code"), part("value"))
        })
        .collect()
}

fn param<'a>(p: &'a Value, name: &str) -> Option<&'a Value> {
    p["parameter"]
        .as_array()?
        .iter()
        .find(|x| x["name"] == name)
}

fn validate(catalog: &Arc<Catalog>, filters: Value, code: &str) -> Value {
    run(
        catalog,
        "ValueSet",
        "validate-code",
        json!([{"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "url":"urn:test:cpt","compose":{"include":[{"system":CPT,"filter":filters}]}}},
            {"name":"system","valueUri":CPT},{"name":"code","valueCode":code}]),
    )
}

#[test]
fn listing_and_filters_in_source_order() {
    let (_dir, catalog) = catalog();
    assert_eq!(
        expand(&catalog, Value::Null, 1, 2),
        (5, vec!["0001F".into(), "25".into()])
    );
    let modifiers = json!([{"property":"modifier","op":"=","value":"true"}]);
    assert_eq!(
        expand(&catalog, modifiers, 0, 3),
        (2, vec!["25".into(), "57".into()])
    );
    assert_eq!(
        expand(
            &catalog,
            json!([{"property":"modifier","op":"=","value":"false"}]),
            0,
            10
        ),
        (3, vec!["99202".into(), "0001F".into(), "0042T".into()])
    );
    assert_eq!(
        expand(
            &catalog,
            json!([{"property":"kind","op":"=","value":"cat-I"}]),
            0,
            10
        ),
        (1, vec!["99202".into()])
    );
    assert_eq!(
        expand(
            &catalog,
            json!([{"property":"modified","op":"=","value":"true"}]),
            0,
            10
        )
        .0,
        0
    );
    assert_eq!(
        expand(
            &catalog,
            json!([{"property":"modified","op":"=","value":"false"}]),
            0,
            10
        )
        .0,
        5
    );
}

#[test]
fn codes_with_modifiers_follow_the_providers_rules() {
    let (_dir, catalog) = catalog();
    let one = lookup(&catalog, "99202:25", json!([]));
    let props = parts(&one, "property");
    assert_eq!(
        param(&one, "display").unwrap()["valueString"],
        "Synthetic concept | Modifier twenty-five"
    );
    assert!(props.contains(&("kind".into(), "expression".into())), "{one}");
    assert!(props.contains(&("code".into(), "99202".into())), "{one}");
    assert!(props.contains(&("code-display".into(), "Synthetic concept".into())), "{one}");
    assert!(props.contains(&("modifier".into(), "25".into())), "{one}");
    assert!(props.contains(&("modifier-display".into(), "Modifier twenty-five".into())));
    assert_eq!(props.iter().filter(|(c, _)| c == "copyright").count(), 1);
    // a set of which only one modifier may be used
    let two = lookup(&catalog, "99202:25:57", json!([]));
    assert!(
        two.to_string()
            .contains("There can only be one modifier in the set 25, 57, 59"),
        "{two}"
    );
    let unknown = lookup(&catalog, "99999:25", json!([]));
    assert!(
        unknown.to_string().contains("Base CPT Code '99999' not found"),
        "{unknown}"
    );
    let modifiers = json!([{"property":"modifier","op":"=","value":"true"}]);
    let modified = json!([{"property":"modified","op":"=","value":"true"}]);
    assert_eq!(
        param(&validate(&catalog, modifiers, "99202:25"), "result").unwrap()["valueBoolean"],
        false
    );
    assert_eq!(
        param(&validate(&catalog, modified.clone(), "99202:25"), "result").unwrap()["valueBoolean"],
        true
    );
    assert_eq!(
        param(&validate(&catalog, modified, "99202"), "result").unwrap()["valueBoolean"],
        false
    );
    let subsumes = run(
        &catalog,
        "CodeSystem",
        "subsumes",
        json!([{"name":"system","valueUri":CPT},{"name":"codeA","valueCode":"99202"},
            {"name":"codeB","valueCode":"99202:25"}]),
    );
    assert_eq!(
        param(&subsumes, "outcome").unwrap()["valueCode"],
        "not-subsumed"
    );
}

#[test]
fn concepts_are_presented_as_the_cpt_provider_presents_them() {
    let (_dir, catalog) = catalog();
    let z = lookup(&catalog, "99202", json!([{"name":"property","valueCode":"*"}]));
    assert_eq!(
        param(&z, "display").unwrap()["valueString"],
        "Synthetic concept"
    );
    let props = parts(&z, "property");
    let kinds: Vec<_> = props
        .iter()
        .filter(|(c, _)| !matches!(c.as_str(), "inactive" | "copyright" | "notSelectable"))
        .collect();
    assert_eq!(kinds, [&("kind".to_owned(), "cat-I".to_owned())]);
    // modifier definition split from "Name: Description"
    let m25 = lookup(&catalog, "25", json!([]));
    assert_eq!(
        param(&m25, "display").unwrap()["valueString"],
        "Modifier twenty-five"
    );
    assert_eq!(
        param(&m25, "definition").unwrap()["valueString"],
        "Separate E/M"
    );
    // medium descriptor is kept as a designation under cpt-descriptor-type
    assert!(z.to_string().contains("SYNTHETIC"));
    assert!(z.to_string().contains("cpt-descriptor-type"));
}

#[test]
fn an_unsupported_filter_is_refused_at_the_filter() {
    let (_dir, catalog) = catalog();
    let refused = validate(
        &catalog,
        json!([{"property":"kind","op":"in","value":"code,general"}]),
        "99202",
    );
    let text = refused.to_string();
    assert!(
        text.contains("The filter \\\"kind in code,general\\\" is not understood or supported"),
        "{text}"
    );
}

#[test]
fn the_legacy_database_is_refused_with_a_hint_to_convert_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cpt.db");
    legacy(&path);
    let err = match Catalog::load(vec![path], vec![]) {
        Ok(_) => panic!("the legacy CPT database was opened"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("not a terminology file"), "{err}");
    assert!(err.contains("tx-import convert"), "{err}");
}
