//! Task 157: the adversarial request shapes of tasks 149, 150 and 155 scale linearly. Each
//! is run at two sizes, n and 4n, and the allocations the request makes on its thread are
//! counted (deterministic, unlike its time): four times the input may take no more than
//! about four times the allocations (a quadratic step would take sixteen).
use fhirsmith_next::{Catalog, Indexed, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

/// The allocations `f` makes on this thread.
fn allocations<T>(f: impl FnOnce() -> T) -> u64 {
    let before = crate::allocation_count();
    let out = f();
    let made = crate::allocation_count() - before;
    drop(out);
    made
}

/// The request `make(n)` makes at n and at 4n takes at most `bound` times the allocations at
/// 4n (each request built before it is counted).
fn linear(what: &str, n: usize, bound: f64, make: impl Fn(usize) -> Value, run: impl Fn(&Value)) {
    let (small, large) = (make(n), make(4 * n));
    // (a first run of each, not counted: what is made once per process)
    run(&small);
    let a = allocations(|| run(&small));
    let b = allocations(|| run(&large));
    let ratio = b as f64 / a as f64;
    eprintln!(
        "{what}: {a} allocations at {n}, {b} at {} ({ratio:.2}x)",
        4 * n
    );
    assert!(ratio <= bound, "{what}: {a} at {n}, {b} at {}", 4 * n);
}

/// A catalog that keeps no upload index: each request indexes its uploads afresh.
fn catalog() -> Arc<Catalog> {
    Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_upload_cache_bytes(0),
    )
}
fn parameters(entries: Vec<Value>) -> Value {
    json!({"resourceType":"Parameters","parameter":entries})
}
fn run(catalog: &Arc<Catalog>, kind: &str, operation: &str, p: &Value) -> Value {
    execute(&catalog.view(vec![], p), kind, operation, p).unwrap()
}

fn flat(url: &str, n: usize) -> Value {
    let concepts: Vec<Value> = (0..n)
        .map(|i| json!({"code":format!("C{i}"),"display":format!("Concept {i} display")}))
        .collect();
    json!({"resourceType":"CodeSystem","url":url,"version":"1","status":"active",
        "content":"complete","caseSensitive":true,"hierarchyMeaning":"is-a","concept":concepts})
}
/// task 149's `chainN`: each concept the parent of the next, by a `parent` property.
fn chain(n: usize) -> Value {
    let concepts: Vec<Value> = (0..n)
        .map(|i| match i {
            0 => json!({"code":"C0","display":"Concept 0"}),
            _ => json!({"code":format!("C{i}"),"display":format!("Concept {i}"),
                "property":[{"code":"parent","valueCode":format!("C{}", i - 1)}]}),
        })
        .collect();
    json!({"resourceType":"CodeSystem","url":"urn:test:chain","version":"1","status":"active",
        "content":"complete","caseSensitive":true,"hierarchyMeaning":"is-a",
        "property":[{"code":"parent","type":"code","uri":"http://hl7.org/fhir/concept-properties#parent"}],
        "concept":concepts})
}
/// task 149's `nestN`: concepts nested `depth` levels deep, two children at each level.
fn nest(depth: usize) -> Value {
    let mut concept = json!({"code":format!("N{depth}")});
    for level in (1..depth).rev() {
        concept = json!({"code":format!("N{level}"),
            "concept":[{"code":format!("L{level}")}, concept]});
    }
    json!({"resourceType":"CodeSystem","url":"urn:test:nest","version":"1","status":"active",
        "content":"complete","caseSensitive":true,"hierarchyMeaning":"is-a","concept":[concept]})
}

#[test]
fn an_upload_is_indexed_in_linear_work() {
    linear(
        "upload of n concepts",
        20_000,
        4.4,
        |n| flat("urn:test:flat", n),
        |r| drop(Indexed::upload(r.clone())),
    );
    linear("upload of a chain", 5_000, 4.4, chain, |r| {
        drop(Indexed::upload(r.clone()))
    });
}

#[test]
fn validation_against_an_upload_is_linear_in_its_size() {
    let catalog = catalog();
    let validate = |n: usize| {
        parameters(vec![
            json!({"name":"tx-resource","resource":flat("urn:test:flat", n)}),
            json!({"name":"url","valueUri":"urn:test:flat"}),
            json!({"name":"code","valueCode":"C7"}),
        ])
    };
    linear("validate-code in an upload", 20_000, 4.4, validate, |p| {
        let answer = run(&catalog, "CodeSystem", "validate-code", p);
        assert_eq!(answer["parameter"][0]["valueBoolean"], true);
    });
    // a value set of the whole upload (task 149's `vv-whole`)
    let whole = |n: usize| {
        parameters(vec![
            json!({"name":"tx-resource","resource":flat("urn:test:flat", n)}),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:flat"}]}}}),
            json!({"name":"system","valueUri":"urn:test:flat"}),
            json!({"name":"code","valueCode":"C7"}),
        ])
    };
    linear("validate-code in a whole upload", 20_000, 4.4, whole, |p| {
        let answer = run(&catalog, "ValueSet", "validate-code", p);
        assert_eq!(answer["parameter"][0]["valueBoolean"], true);
    });
}

#[test]
fn hierarchies_of_an_upload_are_walked_in_linear_work() {
    let catalog = catalog();
    let subsumes = |n: usize| {
        parameters(vec![
            json!({"name":"tx-resource","resource":chain(n)}),
            json!({"name":"system","valueUri":"urn:test:chain"}),
            json!({"name":"codeA","valueCode":"C0"}),
            json!({"name":"codeB","valueCode":format!("C{}", n - 1)}),
        ])
    };
    linear("subsumes along a chain", 2_000, 4.4, subsumes, |p| {
        let answer = run(&catalog, "CodeSystem", "subsumes", p);
        assert_eq!(answer["parameter"][0]["valueCode"], "subsumes");
    });
    // is-a from the root of a chain (task 149's `vv-isa`)
    let is_a = |n: usize| {
        parameters(vec![
            json!({"name":"tx-resource","resource":chain(n)}),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:chain",
                    "filter":[{"property":"concept","op":"is-a","value":"C0"}]}]}}}),
            json!({"name":"system","valueUri":"urn:test:chain"}),
            json!({"name":"code","valueCode":format!("C{}", n - 1)}),
        ])
    };
    linear("is-a along a chain", 2_000, 4.4, is_a, |p| {
        let answer = run(&catalog, "ValueSet", "validate-code", p);
        assert_eq!(answer["parameter"][0]["valueBoolean"], true);
    });
    let nested = |depth: usize| {
        parameters(vec![
            json!({"name":"tx-resource","resource":nest(depth)}),
            json!({"name":"system","valueUri":"urn:test:nest"}),
            json!({"name":"codeA","valueCode":"N1"}),
            json!({"name":"codeB","valueCode":format!("N{depth}")}),
        ])
    };
    // (the nesting FHIRsmith allows is 100 levels)
    linear("subsumes in a nest", 25, 4.6, nested, |p| {
        let answer = run(&catalog, "CodeSystem", "subsumes", p);
        assert_eq!(answer["parameter"][0]["valueCode"], "subsumes");
    });
}

#[test]
fn repeated_parameters_and_resources_cost_linear_work() {
    let catalog = catalog();
    let lookup = |extra: Vec<Value>| {
        let mut entries = vec![
            json!({"name":"tx-resource","resource":flat("urn:test:flat", 100)}),
            json!({"name":"system","valueUri":"urn:test:flat"}),
            json!({"name":"code","valueCode":"C7"}),
        ];
        entries.extend(extra);
        parameters(entries)
    };
    linear(
        "lookup with n property parameters",
        2_000,
        4.4,
        |n| lookup(vec![json!({"name":"property","valueCode":"display"}); n]),
        |p| drop(run(&catalog, "CodeSystem", "lookup", p)),
    );
    linear(
        "lookup with n unknown parameters",
        2_000,
        4.4,
        |n| lookup(vec![json!({"name":"x-unknown","valueString":"x"}); n]),
        |p| drop(run(&catalog, "CodeSystem", "lookup", p)),
    );
    // task 149's `rep-tx-resource`: many small code systems, a code of the last validated
    let many = |n: usize| {
        let mut entries: Vec<Value> = (0..n)
            .map(|i| json!({"name":"tx-resource","resource":flat(&format!("urn:test:cs{i}"), 3)}))
            .collect();
        entries.push(json!({"name":"url","valueUri":format!("urn:test:cs{}", n - 1)}));
        entries.push(json!({"name":"code","valueCode":"C1"}));
        parameters(entries)
    };
    linear("n tx-resources", 500, 4.4, many, |p| {
        let answer = run(&catalog, "CodeSystem", "validate-code", p);
        assert_eq!(answer["parameter"][0]["valueBoolean"], true);
    });
}

/// Uploads kept by the upload index store (its default bound): each stored costs the same
/// however many are kept.
#[test]
fn the_upload_store_keeps_many_uploads_in_linear_work() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let many = |tag: &str, n: usize| {
        let mut entries: Vec<Value> = (0..n)
            .map(
                |i| json!({"name":"tx-resource","resource":flat(&format!("urn:test:{tag}{i}"), 3)}),
            )
            .collect();
        entries.push(json!({"name":"url","valueUri":format!("urn:test:{tag}{}", n - 1)}));
        entries.push(json!({"name":"code","valueCode":"C1"}));
        parameters(entries)
    };
    let (warm, small, large) = (many("w", 500), many("s", 500), many("l", 2000));
    run(&catalog, "CodeSystem", "validate-code", &warm);
    let a = allocations(|| run(&catalog, "CodeSystem", "validate-code", &small));
    let b = allocations(|| run(&catalog, "CodeSystem", "validate-code", &large));
    let ratio = b as f64 / a as f64;
    eprintln!("n tx-resources stored: {a} allocations at 500, {b} at 2000 ({ratio:.2}x)");
    assert!(ratio <= 4.4, "{a} at 500, {b} at 2000");
    // (and the indexes kept are counted again a few times per index stored, not each time)
    let before = catalog.upload_index_countings();
    run(&catalog, "CodeSystem", "validate-code", &many("m", 2000));
    let countings = catalog.upload_index_countings() - before;
    eprintln!("{countings} countings for 2000 stored with 3000 kept");
    assert!(
        countings <= 8 * 2000,
        "{countings} countings for 2000 stored"
    );
}

#[test]
fn batches_and_comparisons_cost_linear_work() {
    let catalog = catalog();
    let batch = |n: usize| {
        let mut entries =
            vec![json!({"name":"tx-resource","resource":flat("urn:test:flat", 1000)})];
        entries.extend((0..n).map(|i| {
            json!({"name":"validation","resource":{"resourceType":"Parameters","parameter":[
                {"name":"url","valueUri":"urn:test:flat"},
                {"name":"code","valueCode":format!("C{}", (i * 7) % 1500)}]}})
        }));
        parameters(entries)
    };
    linear("batch of n validations", 250, 4.4, batch, |p| {
        drop(run(&catalog, "CodeSystem", "batch-validate-code", p))
    });
    let listed = |codes: Vec<String>| {
        json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
            {"system":"urn:test:flat","concept":codes.into_iter().map(|c| json!({"code":c})).collect::<Vec<_>>()}]}})
    };
    let compare = |n: usize| {
        parameters(vec![
            json!({"name":"tx-resource","resource":flat("urn:test:flat", 4 * n)}),
            json!({"name":"thisValueSet","resource":listed((0..n).map(|i| format!("C{}", (i * 13) % n)).collect())}),
            json!({"name":"otherValueSet","resource":listed((0..n).rev().map(|i| format!("C{i}")).collect())}),
        ])
    };
    linear("compare of n listed codes", 2_000, 4.4, compare, |p| {
        drop(run(&catalog, "ValueSet", "compare", p))
    });
}

#[test]
fn first_version_check_does_not_rebuild_uploaded_concepts() {
    let catalog = catalog();
    catalog.reuse().configure("off").unwrap();
    let params = parameters(vec![]);
    let first_check = |n| {
        let system = "urn:allocation:upload";
        let index = catalog.index_owned(flat(system, n));
        let view = catalog.view_indexed(vec![index], &params);
        allocations(|| assert_eq!(view.version(system, None).unwrap(), "1"))
    };
    first_check(1);
    let small = first_check(32);
    let large = first_check(1024);
    assert_eq!(
        small, large,
        "first version check should be independent of concept count"
    );
}

#[test]
fn deferred_flat_upload_avoids_the_per_concept_json_tree() {
    use fhirsmith_next::{LazyEntry, LazyExtra, json_parse};
    let catalog = catalog();
    catalog.reuse().configure("off").unwrap();
    let system = "urn:allocation:deferred";
    let n = 1024;
    let resource = flat(system, n);
    let bytes = axum::body::Bytes::from(serde_json::to_vec(&resource).unwrap());
    let entry = LazyEntry::from_raw(
        0..bytes.len(),
        json_parse::ResourceMeta::from_value(&resource),
    );
    let layer = LazyExtra::new(&catalog, bytes.clone(), vec![entry]);
    let mut view = catalog.view_supplied_lazy(
        vec![],
        vec![],
        Some(layer.into()),
        &parameters(vec![]),
        true,
    );
    let tree = allocations(|| catalog.index_owned(json_parse::parse_value_fast(&bytes).unwrap()));
    let direct = allocations(|| view.materialize_lazy_into_extra());
    eprintln!("flat upload of {n}: tree {tree}, direct {direct} allocations");
    assert!(
        direct >= n as u64 && direct < tree / 2,
        "{direct} vs {tree}"
    );
}
