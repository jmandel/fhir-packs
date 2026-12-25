//! Permanent deterministic regression & smoke test suite for Task 255 Frontier 1
//! (coverage-guided libFuzzer + ASAN across release converters, REST search/uploads/policy/closure,
//! HGVS/text-search/fact, and the in-process terminology engine).

use fhirsmith_next::{Catalog, closure, engine, fuzz_hooks, release::Release};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn small_catalog() -> Arc<Catalog> {
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "reg-hier",
        "url": "http://reg.test/cs/hier",
        "version": "1.0.0",
        "status": "active",
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "concept": [
            {
                "code": "root",
                "display": "Root",
                "concept": [
                    {
                        "code": "branch1",
                        "display": "Branch One",
                        "designation": [
                            {"language": "de", "value": "Zweig Eins"},
                            {"language": "fr", "value": "Branche Un"}
                        ]
                    }
                ]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "reg-vs",
        "url": "http://reg.test/vs/hier",
        "version": "1.0.0",
        "status": "active",
        "compose": {"include": [{"system": "http://reg.test/cs/hier"}]}
    });
    Arc::new(Catalog::load(vec![], vec![cs, vs]).expect("regression catalog loads"))
}

/// Regression 1: `src/engine/messages.rs::read` exponential backtracking and O(N^2) allocation
/// DoS when localising validation messages under non-English `Accept-Language`.
#[test]
fn regression_messages_read_no_exponential_backtracking_dos() {
    let catalog = small_catalog();

    // 1. 250 repetitions of 6-placeholder template fragments in `display` with German localisation.
    // Pre-fix: 25 repetitions took 2,215 ms + ~198 MB heap churn; 250 repetitions hung indefinitely.
    let hostile_display = "a' for a#a. Valid display is one of ".repeat(250);
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://reg.test/cs/hier"},
            {"name": "code", "valueCode": "branch1"},
            {"name": "display", "valueString": hostile_display},
            {"name": "__Accept-Language", "valueString": "de"}
        ]
    });
    let view = catalog.view(vec![], &params);
    let start = Instant::now();
    let res = engine::execute_release(Release::R4, &view, "CodeSystem", "validate-code", &params)
        .expect("validate-code returns Parameters");
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "messages::read took {elapsed:?} on hostile 6-placeholder display"
    );
    assert_eq!(res["resourceType"], "Parameters");

    // 2. 16 KB unknown code under German localisation (pre-fix allocated O(N^2) ~128 MB).
    let long_code = "x".repeat(16_000);
    let params_long = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://reg.test/cs/hier"},
            {"name": "code", "valueCode": long_code},
            {"name": "__Accept-Language", "valueString": "de"}
        ]
    });
    let view_long = catalog.view(vec![], &params_long);
    let start = Instant::now();
    let res_long = engine::execute_release(
        Release::R4,
        &view_long,
        "CodeSystem",
        "validate-code",
        &params_long,
    )
    .expect("validate-code returns Parameters");
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "messages::read took {elapsed:?} on 16 KB unknown code"
    );
    let msg = res_long["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "message")
        .and_then(|p| p["valueString"].as_str())
        .unwrap_or("");
    // Confirm German localisation still works accurately!
    assert!(
        msg.contains("Unbekannter Code"),
        "expected German localisation, got: {}",
        &msg[..msg.len().min(120)]
    );
}

/// Regression 2: `check_nesting_in_params` must refuse >100-deep `ValueSet.expansion.contains`
/// and `CodeSystem.concept` in `ValueSet/$compare` (`left`/`right`) AND `$batch-validate-code`
/// nested `validation` Parameters (previously bypassed top-level check).
#[test]
fn regression_nesting_refusal_enforced_in_compare_and_batch() {
    let catalog = small_catalog();

    let mut deep_contains = json!({"system": "http://reg.test/cs/hier", "code": "root"});
    for i in 0..120 {
        deep_contains = json!({
            "system": "http://reg.test/cs/hier",
            "code": format!("c{i}"),
            "contains": [deep_contains]
        });
    }
    let deep_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://reg.test/vs/deep-stored",
        "status": "active",
        "expansion": {
            "timestamp": "2025-01-01T00:00:00Z",
            "contains": [deep_contains]
        }
    });

    // ValueSet/$compare with deep `left` resource
    let compare_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "left", "resource": deep_vs},
            {"name": "right", "valueCanonical": "http://reg.test/vs/hier"}
        ]
    });
    let view = catalog.view(vec![], &compare_params);
    let err = engine::execute_release(Release::R4, &view, "ValueSet", "compare", &compare_params)
        .expect_err("deep left ValueSet must be refused");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "structure");

    // $batch-validate-code with deep ValueSet inside nested `validation` Parameters:
    // - Sessionless (and sealed-cache) execution returns Ok(Parameters) with a per-entry
    //   embedded OperationOutcome (`structure`, "more than 100 levels deep"), matching
    //   `tx/workers/batch-validate.js` Pass 2 isolation.
    // - Unsealed-session Pass 1 (`check_batch_frontload_resources`) rejects at the outer
    //   batch level with `Err(400, "structure")` before mutating the session cache.
    let batch_params = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "validation",
            "resource": {
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "valueSet", "resource": deep_vs},
                    {"name": "system", "valueUri": "http://reg.test/cs/hier"},
                    {"name": "code", "valueCode": "root"}
                ]
            }
        }]
    });
    let view_batch = catalog.view(vec![], &batch_params);
    let out_batch = engine::execute_release(
        Release::R4,
        &view_batch,
        "ValueSet",
        "batch-validate-code",
        &batch_params,
    )
    .expect("sessionless batch must return Ok(Parameters) with embedded OperationOutcome");
    let entry_oo = &out_batch["parameter"][0]["resource"];
    assert_eq!(entry_oo["resourceType"], "OperationOutcome", "{out_batch}");
    assert_eq!(entry_oo["issue"][0]["code"], "structure", "{out_batch}");
    assert!(
        entry_oo["issue"][0]["details"]["text"]
            .as_str()
            .unwrap_or("")
            .contains("more than 100 levels deep"),
        "{out_batch}"
    );
    let err_frontload = engine::check_batch_frontload_resources(&batch_params, |_| None)
        .expect_err("unsealed-session batch front-load must refuse deep ValueSet at outer level");
    assert_eq!(err_frontload.status, 400);
    assert_eq!(err_frontload.code, "structure");
    assert!(err_frontload.message.contains("more than 100 levels deep"));
}

/// Regression 3: `http::search::posted_search_parameters` enforces `too_deep` directly, and
/// iterative `js_string` in `http/search.rs` and `closure.rs` avoids O(depth * N) quadratic copies.
#[test]
fn regression_search_too_deep_and_iterative_js_string() {
    // 1. 1,500-deep JSON directly into REST search hook (no panic / no stack overflow)
    let mut deep_json = Vec::with_capacity(3100);
    deep_json.push(0x45); // R4, ValueSet, extra=true
    deep_json.extend_from_slice(br#"{"a":"#);
    deep_json.extend(std::iter::repeat_n(b'[', 1500));
    deep_json.push(b'1');
    deep_json.extend(std::iter::repeat_n(b']', 1500));
    deep_json.push(b'}');
    fuzz_hooks::rest_exercise_all(&deep_json);

    // 2. 490-deep nested array with 15 KB leaf string (pre-fix copied 15 KB 490 times = ~7.5 MB)
    let mut nested_leaf = Vec::with_capacity(16_100);
    nested_leaf.push(0x05);
    nested_leaf.extend_from_slice(br#"{"a":"#);
    nested_leaf.extend(std::iter::repeat_n(b'[', 490));
    nested_leaf.push(b'"');
    nested_leaf.extend(std::iter::repeat_n(b'x', 15_000));
    nested_leaf.push(b'"');
    nested_leaf.extend(std::iter::repeat_n(b']', 490));
    nested_leaf.push(b'}');
    let start = Instant::now();
    fuzz_hooks::rest_exercise_all(&nested_leaf);
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "iterative js_string should handle 490-deep 15 KB array quickly"
    );

    // 3. Closure `$closure` resync with deeply nested array `version` parameter
    let catalog = small_catalog();
    let settings = closure::Settings {
        enabled: true,
        ..closure::Settings::default()
    };
    let store = closure::Closure::open(settings, Path::new(":memory:")).expect("open closure db");
    let init = store
        .read(&json!({"resourceType": "Parameters", "parameter": [{"name": "name", "valueString": "tbl-js"}]}))
        .expect("read init");
    store
        .run(&catalog, init, Release::R4, None)
        .expect("init closure table");

    let mut nested_ver = Value::String("x".repeat(4096));
    for _ in 0..200 {
        nested_ver = Value::Array(vec![nested_ver]);
    }
    let resync_call = store
        .read(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "name", "valueString": "tbl-js"},
                {"name": "version", "valueString": nested_ver}
            ]
        }))
        .expect("read resync");
    let start = Instant::now();
    let err = store
        .run(&catalog, resync_call, Release::R4, None)
        .expect_err("nested array version is invalid");
    assert_eq!(err.status, 400);
    assert!(start.elapsed() < Duration::from_millis(200));
}

/// Regression 4: `parameter_policy::read_as_fhirsmith` refuses excessively nested `profile`
/// `Parameters` (>32 levels) cleanly instead of recursing unboundedly.
#[test]
fn regression_parameter_policy_profile_depth_cap() {
    let mut nested = json!({
        "resourceType": "Parameters",
        "parameter": [{"name": "activeOnly", "valueBoolean": true}]
    });
    for _ in 0..40 {
        nested = json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "profile", "resource": nested}]
        });
    }
    let err = engine::read_as_fhirsmith(&mut nested)
        .expect_err("40-deep nested profile must be rejected");
    assert_eq!(err.status, 400);
    assert!(
        err.message.contains("maximum depth"),
        "unexpected error message: {}",
        err.message
    );
}

/// Regression 5: `http/uploads.rs::build_lazy_extra` deduplicates many `example` `tx-resource`
/// CodeSystems in O(N) time instead of O(N^2).
#[test]
fn regression_uploads_many_unindexed_tx_resources_linear() {
    let mut params = Vec::with_capacity(401);
    params.push(json!({"name": "url", "valueUri": "http://fuzz.test/vs/simple"}));
    for i in 0..400 {
        params.push(json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": format!("http://reg.test/cs/ex/{i}"),
                "version": "1.0.0",
                "status": "active",
                "content": "example"
            }
        }));
    }
    let mut input = vec![0x11u8];
    input.extend_from_slice(
        serde_json::to_vec(&json!({"resourceType": "Parameters", "parameter": params}))
            .unwrap()
            .as_slice(),
    );
    let start = Instant::now();
    fuzz_hooks::rest_exercise_all(&input);
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "400 deferred example tx-resources took {:?}",
        start.elapsed()
    );
}

/// Deterministic smoke coverage across all 4 libFuzzer hooks (`release_`, `rest_`, `hgvs_`, `engine_`).
#[test]
fn smoke_all_four_fuzz_hooks_deterministic() {
    // Target 1: release converters across R3/R4/R5 resources + extensions + subsumes + bundles
    for sample in [
        json!({
            "resourceType": "CodeSystem",
            "url": "http://smoke.test/cs",
            "status": "active",
            "content": "complete",
            "concept": [{
                "code": "a",
                "modifierExtension": [{"url": "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes", "valueCode": "b"}]
            }]
        }),
        json!({
            "resourceType": "ValueSet",
            "url": "http://smoke.test/vs",
            "status": "active",
            "compose": {"property": ["status"], "include": [{"system": "http://smoke.test/cs", "filter": [{"property": "concept", "op": "child-of", "value": "a"}]}]},
            "expansion": {"timestamp": "2025-01-01T00:00:00Z", "contains": [{"system": "http://smoke.test/cs", "code": "a"}]}
        }),
        json!({
            "resourceType": "ConceptMap",
            "url": "http://smoke.test/cm",
            "status": "active",
            "sourceScopeCanonical": "http://smoke.test/vs",
            "group": [{"source": "http://smoke.test/cs", "target": "http://smoke.test/cs", "element": [{"code": "a", "target": [{"code": "b", "relationship": "equivalent"}]}]}]
        }),
        json!({
            "resourceType": "Bundle",
            "type": "searchset",
            "entry": [{"resource": {"resourceType": "TerminologyCapabilities", "status": "active", "codeSystem": [{"uri": "http://smoke.test/cs", "content": "complete"}]}}]
        }),
    ] {
        fuzz_hooks::release_exercise_converters(&serde_json::to_vec(&sample).unwrap());
    }

    // Target 2: REST search (GET/POST/extra), uploads, param_types, parameter_policy, closure
    for input in [
        b"\x01url=http://fuzz.test/cs/flat&_sort=url&_count=5&_elements=url,version".as_slice(),
        b"\x45url:contains=fuzz&status=active&_summary=true".as_slice(),
        b"\x49source-system=http://fuzz.test/cs/flat&_elements=id,url".as_slice(),
        b"\x71{\"resourceType\":\"Parameters\",\"parameter\":[{\"name\":\"name\",\"valueString\":\"smoke-tbl\"}]}".as_slice(),
    ] {
        fuzz_hooks::rest_exercise_all(input);
    }

    // Target 3: HGVS response decode & URL validation, text_search Unicode/stemmers, fact round-trips
    for input in [
        b"{\"resourceType\":\"Parameters\",\"parameter\":[{\"name\":\"result\",\"valueBoolean\":true}]}".as_slice(),
        b"https://clinicaltables.nlm.nih.gov/fhir/R4/CodeSystem/hgvs/$validate-code".as_slice(),
        "e\u{0301}clair \u{03b1}\u{0301}\u{03b2} \u{7cd6}\u{5c3f}\u{75c5}\tEclair\tfr-FR".as_bytes(),
        b"{\"code\":\"x\",\"display\":\"X\",\"designation\":[{\"language\":\"en\",\"value\":\"X\"}],\"property\":[{\"code\":\"status\",\"valueCode\":\"active\"}]}".as_slice(),
    ] {
        fuzz_hooks::hgvs_exercise_text_and_fact(input);
    }

    // Target 4: direct in-process Engine across all operations & R3/R4/R5
    let ops: &[(u8, Value)] = &[
        (
            0xC1,
            json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": "http://fuzz.test/vs/filtered"}]}),
        ), // R4 $expand
        (
            0xC0,
            json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": "http://fuzz.test/vs/simple"}]}),
        ), // R3 $expand
        (
            0xC6,
            json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": "http://fuzz.test/vs/simple"}, {"name": "system", "valueUri": "http://fuzz.test/cs/flat"}, {"name": "code", "valueCode": "a"}]}),
        ), // R5 VS $validate-code
        (
            0xC9,
            json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": "http://fuzz.test/cs/ci"}, {"name": "code", "valueCode": "codeone"}]}),
        ), // R4 CS $validate-code
        (
            0xCD,
            json!({"resourceType": "Parameters", "parameter": [{"name": "system", "valueUri": "http://fuzz.test/cs/hier"}, {"name": "code", "valueCode": "leaf1"}]}),
        ), // R4 $lookup
        (
            0xD1,
            json!({"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": "http://fuzz.test/cm/map1"}, {"name": "system", "valueUri": "http://fuzz.test/cs/flat"}, {"name": "code", "valueCode": "a"}]}),
        ), // R4 $translate
        (
            0xD5,
            json!({"resourceType": "Parameters", "parameter": [{"name": "system", "valueUri": "http://fuzz.test/cs/dag"}, {"name": "codeA", "valueCode": "p1"}, {"name": "codeB", "valueCode": "bottom"}]}),
        ), // R4 $subsumes
        (
            0xD9,
            json!({"resourceType": "Parameters", "parameter": [{"name": "left", "valueCanonical": "http://fuzz.test/vs/simple|1.0.0"}, {"name": "right", "valueCanonical": "http://fuzz.test/vs/simple|2.0.0"}]}),
        ), // R4 $compare
        (
            0xDD,
            json!({"resourceType": "Parameters", "parameter": [{"name": "validation", "resource": {"resourceType": "Parameters", "parameter": [{"name": "url", "valueUri": "http://fuzz.test/vs/simple"}, {"name": "system", "valueUri": "http://fuzz.test/cs/flat"}, {"name": "code", "valueCode": "a"}]}}]}),
        ), // R4 $batch-validate-code
        (
            0xE5,
            json!({"resourceType": "Parameters", "parameter": [{"name": "name", "valueString": "smoke-eng-tbl"}]}),
        ), // R4 $closure
    ];
    for (sel, payload) in ops {
        let mut buf = vec![*sel];
        buf.extend_from_slice(&serde_json::to_vec(payload).unwrap());
        fuzz_hooks::engine_exercise_inproc(&buf);
    }
}
