//! Request traces (src/trace.rs, docs/trace.md) on a real edition: the trace is well formed, counts
//! this engine's own statements and stored sets, reports reuse hits under `_trace=true`, and
//! `_trace=cold` bypasses every reuse layer. The answer is the same with and without a trace.
//! cargo test --release --test trace -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine::execute, trace};
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

fn edition_path(file: &str) -> PathBuf {
    let dir = edition_files::fixtures_dir();
    dir.join(format!("{file}.db"))
}

const SCT: &str = "http://snomed.info/sct";

fn expand_params(filters: Value, count: i64) -> Value {
    json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":SCT,"filter":filters}],
                "exclude":[{"system":SCT,"filter":[{"property":"concept","op":"is-a","value":"46635009"}]}]}}},
        {"name":"count","valueInteger":count}]})
}

/// Runs the expansion, traced when `mode` is given; returns the answer and the trace.
fn run(
    catalog: &Arc<Catalog>,
    params: &Value,
    mode: Option<trace::Mode>,
) -> (Value, Option<Value>) {
    let _scope = trace::scope();
    if let Some(mode) = mode {
        trace::begin(
            mode,
            Instant::now(),
            "POST",
            "/ValueSet/$expand",
            "/r4/ValueSet/$expand",
        );
    }
    let answer = {
        let view = catalog.view(vec![], params);
        execute(&view, "ValueSet", "expand", params).unwrap()
    };
    let t = trace::finish(trace::summarise(&answer, 200));
    (answer, t)
}

fn stamped(mut v: Value) -> Value {
    v["expansion"]["identifier"] = Value::Null;
    v["expansion"]["timestamp"] = Value::Null;
    // (an implicit value set is dated when it is made)
    if v.get("date").is_some() {
        v["date"] = Value::Null;
    }
    v
}

/// The fields the format requires, a well-formed span tree, and every span inside its parent.
fn check_shape(t: &Value) {
    assert_eq!(t["traceFormat"], trace::FORMAT);
    for key in [
        "startedAt",
        "request",
        "versions",
        "spans",
        "memory",
        "sources",
        "result",
        "summary",
    ] {
        assert!(t.get(key).is_some(), "missing {key}");
    }
    for key in [
        "wallUs",
        "sqlStatements",
        "sqlRows",
        "setsLoaded",
        "setBytes",
        "setLoadUs",
        "topLevelUsByKind",
        "longestSyncUs",
    ] {
        assert!(t["summary"].get(key).is_some(), "summary.{key}");
    }
    let spans = t["spans"].as_array().unwrap();
    let by: HashMap<&str, &Value> = spans
        .iter()
        .map(|s| (s["node"].as_str().unwrap(), s))
        .collect();
    assert_eq!(by.len(), spans.len(), "span ids are unique");
    let roots: Vec<_> = spans.iter().filter(|s| s["parent"].is_null()).collect();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0]["kind"], "op");
    let wall = t["summary"]["wallUs"].as_f64().unwrap();
    for s in spans {
        for key in [
            "label",
            "kind",
            "startUs",
            "durUs",
            "sqlStatements",
            "sqlRows",
            "setsLoaded",
            "setBytes",
            "setLoadUs",
        ] {
            assert!(s.get(key).is_some(), "{key} of {s}");
        }
        assert!(["op", "vs", "part", "sql", "set", "rows"].contains(&s["kind"].as_str().unwrap()));
        let (start, dur) = (s["startUs"].as_f64().unwrap(), s["durUs"].as_f64().unwrap());
        assert!(dur >= 0.0 && start + dur <= wall + 0.2, "{s}");
        if let Some(parent) = s["parent"].as_str() {
            let p = by
                .get(parent)
                .unwrap_or_else(|| panic!("no parent {parent}"));
            let (ps, pd) = (p["startUs"].as_f64().unwrap(), p["durUs"].as_f64().unwrap());
            // (times are rounded to 0.1 µs)
            assert!(
                start + 0.2 >= ps && start + dur <= ps + pd + 0.3,
                "{s} outside {p}"
            );
            for key in ["sqlStatements", "sqlRows"] {
                assert!(s[key].as_u64() <= p[key].as_u64(), "{key}: {s} > {p}");
            }
        }
        for r in s["reads"].as_array().into_iter().flatten() {
            assert!(t["sources"].get(r["src"].as_str().unwrap()).is_some());
        }
    }
    // every statement is listed on exactly one span
    let listed: u64 = spans
        .iter()
        .flat_map(|s| s["reads"].as_array().into_iter().flatten())
        .map(|r| r["n"].as_u64().unwrap())
        .sum();
    assert_eq!(listed, t["summary"]["sqlStatements"].as_u64().unwrap());
}

#[test]
#[ignore = "requires the SNOMED CT International 20260701 fixture"]
fn traced_expansion_is_true_of_this_engine_and_cold_bypasses_reuse() {
    let catalog =
        Arc::new(Catalog::load(vec![edition_path("sct-intl-20260701-lo")], vec![]).unwrap());
    let isa = expand_params(
        json!([{"property":"concept","op":"is-a","value":"73211009"}]),
        5,
    );
    let (plain, none) = run(&catalog, &isa, None);
    assert!(none.is_none(), "no trace unless asked");
    // the same answer with a trace being taken
    let (traced, t) = run(&catalog, &isa, Some(trace::Mode::Cold));
    assert_eq!(stamped(plain.clone()), stamped(traced));
    let t = t.unwrap();
    check_shape(&t);
    assert_eq!(t["request"]["trace"], "cold");
    assert!(t["request"]["cachesBypassed"].as_array().unwrap().len() == 3);
    assert_eq!(t["result"]["total"], plain["expansion"]["total"]);
    assert!(t["summary"]["sqlStatements"].as_u64().unwrap() > 0);
    assert!(t["summary"]["setsLoaded"].as_u64().unwrap() > 0);
    let spans = t["spans"].as_array().unwrap();
    let kinds: Vec<&str> = spans.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    for kind in ["op", "vs", "part", "sql", "set", "rows"] {
        assert!(kinds.contains(&kind), "a {kind} span");
    }
    let sets: Vec<&str> = spans
        .iter()
        .flat_map(|s| s["sets"].as_array().into_iter().flatten())
        .map(|x| x["key"].as_str().unwrap())
        .collect();
    assert!(sets.contains(&"descendants(73211009)"), "{sets:?}");
    assert!(
        spans.iter().all(|s| s["cache"] != "hit"),
        "cold reads no reuse layer"
    );
    let source = t["sources"].as_object().unwrap().values().next().unwrap();
    assert!(source["db"].as_str().unwrap().contains("20260701"));
    assert!(source["sql"].as_str().unwrap().starts_with("SELECT"));

    // `true` after an untraced run: the filter set comes from the reuse layer, and says so
    let hits = catalog.reuse().filter_sets.hits();
    let (_, warm) = run(&catalog, &isa, Some(trace::Mode::True));
    let warm = warm.unwrap();
    check_shape(&warm);
    assert!(catalog.reuse().filter_sets.hits() > hits);
    assert!(
        warm["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["cache"] == "hit" && s["reuseLayer"] == "filter_sets"),
        "{warm}"
    );
    // `cold` again: no layer is read
    let hits = catalog.reuse().filter_sets.hits();
    let (_, cold) = run(&catalog, &isa, Some(trace::Mode::Cold));
    assert_eq!(catalog.reuse().filter_sets.hits(), hits);
    assert!(
        cold.unwrap()["spans"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["cache"] != "hit")
    );

    // a deep page of a broad hierarchy and a text filter: well formed, same answers
    let deep = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":format!("{SCT}?fhir_vs=ecl/<<404684003")},
        {"name":"offset","valueInteger":50000},{"name":"count","valueInteger":10}]});
    let text = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":format!("{SCT}?fhir_vs")},
        {"name":"filter","valueString":"diabetes"},{"name":"count","valueInteger":5}]});
    for params in [deep, text] {
        let (plain, _) = run(&catalog, &params, None);
        let (traced, t) = run(&catalog, &params, Some(trace::Mode::Cold));
        assert_eq!(stamped(plain), stamped(traced));
        check_shape(&t.unwrap());
    }
}
