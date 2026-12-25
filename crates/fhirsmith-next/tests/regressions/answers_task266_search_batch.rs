//! Offline deterministic regression tests for Task 266 Track 2B
//! (Deep 3-way REST Search, Direct Read, Batch `Bundle`, and `$batch-validate-code` audit).
//!
//! Covers all genuine Rust parity fixes verified against Classic JS `origin/main` (`280b0906`)
//! and PR `#489` `sqlite-v2` JS (`2d7451db`):
//!
//! 1. **Fix R1 (`src/http/route.rs`, `src/http/mod.rs`)**: Non-`POST` methods (`GET`, `HEAD`,
//!    `PUT`, `DELETE`, `PATCH`) on `/(CodeSystem|ValueSet)/$batch-validate-code` return HTTP `405`
//!    `not-supported` with `Allow: POST` (previously `PUT`/`DELETE`/`PATCH` returned `404`), while
//!    `PUT` with malformed JSON still returns `400 INVALID_JSON` (matching Express body-parser
//!    middleware).
//! 2. **Fix R2 (`src/http/dispatch.rs`, `src/http/uploads.rs`, `src/engine.rs`)**:
//!    `$batch-validate-code` matches `tx/workers/batch-validate.js` Pass 1 (`frontLoadBatch`) vs
//!    Pass 2 (per-entry `try`/`catch`) semantics:
//!    - Without a session or with a **sealed** session: special CodeSystem uploads
//!      (`TX_SPECIAL_CODE_SYSTEM_SENT`), unsupported `contained` resources
//!      (`CONTAINED_RESOURCE_NOT_SUPPORTED`), and >100-level deep nesting fail **per entry** with
//!      an embedded `OperationOutcome` inside HTTP `200 Parameters`, leaving sibling entries
//!      unaffected (and a top-level global special CodeSystem with 0 validation entries returns
//!      `200` empty `Parameters`, or succeeds on entries that override `codeSystem`).
//!    - With an **unsealed** session: Pass 1 (`frontLoadBatch`) rejects special CodeSystems
//!      (`403`), unsupported `contained` resources (`400`), and >100-level nesting (`400`) at the
//!      outer HTTP batch level without polluting the session cache.

use crate::common::server::ServerBuilder;
use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::sync::Arc;
use tempfile::tempdir;

fn params(items: Vec<Value>) -> Value {
    json!({"resourceType": "Parameters", "parameter": items})
}

fn vp(items: Vec<Value>) -> Value {
    json!({"name": "validation", "resource": params(items)})
}

fn ordinary_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/ordinary-cs",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "ok", "display": "OK"}]
    })
}

fn special_ucum_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "http://unitsofmeasure.org",
        "version": "2.2",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "mg", "display": "milligram"}]
    })
}

fn contained_cs_in_vs() -> Value {
    json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/t266/contained-cs-vs",
        "version": "1.0.0",
        "status": "active",
        "contained": [{
            "resourceType": "CodeSystem",
            "id": "inner",
            "url": "http://example.org/t266/inner",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "A", "display": "Alpha"}]
        }],
        "compose": {"include": [{"system": "http://example.org/t266/inner"}]}
    })
}

fn deep_nested_cs(depth: usize) -> Value {
    let mut node = json!({"code": "leaf", "display": "Leaf"});
    for i in 0..depth {
        node = json!({"code": format!("n{i}"), "display": format!("Node {i}"), "concept": [node]});
    }
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/deep-nested-cs",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [node]
    })
}

fn start_minimal_server() -> (tempfile::TempDir, crate::common::server::TestServer) {
    let dir = tempdir().unwrap();
    let manifest_json = json!({
        "listen": "127.0.0.1:0",
        "session_db": ":memory:",
        "hgvs_validation_url": null,
        "editions": [],
        "resources": [],
        "r5_resources": [],
        "r3_resources": []
    });
    let manifest = dir.path().join("manifest.json");
    std::fs::write(&manifest, manifest_json.to_string()).unwrap();
    let server = ServerBuilder::new(&manifest).start();
    (dir, server)
}

fn start_cache(server: &crate::common::server::TestServer, rel: &str, sealed: bool) -> String {
    let body = if sealed {
        params(vec![json!({"name": "sealed", "valueBoolean": true})])
    } else {
        params(vec![])
    };
    let (status, resp) = server.json(
        "POST",
        &format!("/{rel}/$cache-control?mode=start"),
        Some(&body),
    );
    assert_eq!(status, 200, "{resp}");
    resp["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "cache-id")
        .and_then(|p| p["valueId"].as_str())
        .unwrap()
        .to_owned()
}

fn post_with_cache(
    server: &crate::common::server::TestServer,
    path: &str,
    cache_id: Option<&str>,
    body: &Value,
) -> (u16, Value) {
    let payload = serde_json::to_vec(body).unwrap();
    let mut hdrs: Vec<(&str, &str)> = vec![("Accept", "application/fhir+json")];
    if let Some(cid) = cache_id {
        hdrs.push(("X-Cache-Id", cid));
    }
    let (status, _, bytes) = server.send_raw(
        "POST",
        path,
        &hdrs,
        Some(("application/fhir+json", &payload)),
    );
    let val: Value = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        panic!(
            "invalid json ({status}): {e}: {}",
            String::from_utf8_lossy(&bytes)
        )
    });
    (status, val)
}

/// Fix R1: `GET`, `HEAD`, `PUT`, `DELETE`, `PATCH` on `/(CodeSystem|ValueSet)/$batch-validate-code`
/// return HTTP 405 `not-supported` with `Allow: POST` across R3, R4, and R5, while `PUT` with
/// malformed JSON returns `400 INVALID_JSON` without `Allow: POST`.
#[test]
fn batch_validate_code_non_post_methods_return_405_with_allow_post() {
    let (_dir, server) = start_minimal_server();
    for rel in ["r3", "r4", "r5"] {
        for rt in ["CodeSystem", "ValueSet"] {
            let path = format!("/{rel}/{rt}/$batch-validate-code");
            for method in ["GET", "DELETE", "PATCH"] {
                let (status, hdrs, bytes) = server.raw_request_parsed(
                    method,
                    &path,
                    &[("Accept", "application/fhir+json")],
                    b"",
                );
                assert_eq!(
                    status,
                    405,
                    "{method} {path}: {}",
                    String::from_utf8_lossy(&bytes)
                );
                let allow = hdrs
                    .iter()
                    .find(|(k, _)| k == "allow")
                    .map(|(_, v)| v.as_str());
                assert_eq!(allow, Some("POST"), "{method} {path}: missing Allow: POST");
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(body["resourceType"], "OperationOutcome", "{body}");
                assert_eq!(body["issue"][0]["code"], "not-supported", "{body}");
                assert_eq!(
                    body["issue"][0]["details"]["text"],
                    format!("Method {method} is not supported")
                );
            }
            // HEAD also returns 405 with Allow: POST and empty body
            let (status, hdrs, bytes) = server.raw_request_parsed(
                "HEAD",
                &path,
                &[("Accept", "application/fhir+json")],
                b"",
            );
            assert_eq!(status, 405, "HEAD {path}");
            assert_eq!(
                hdrs.iter()
                    .find(|(k, _)| k == "allow")
                    .map(|(_, v)| v.as_str()),
                Some("POST")
            );
            assert!(bytes.is_empty(), "HEAD {path} must have empty body");

            // PUT with valid JSON body returns 405 with Allow: POST
            let (status, hdrs, bytes) = server.raw_request_parsed(
                "PUT",
                &path,
                &[
                    ("Accept", "application/fhir+json"),
                    ("Content-Type", "application/fhir+json"),
                ],
                br#"{"resourceType":"Parameters"}"#,
            );
            assert_eq!(
                status,
                405,
                "PUT valid JSON {path}: {}",
                String::from_utf8_lossy(&bytes)
            );
            assert_eq!(
                hdrs.iter()
                    .find(|(k, _)| k == "allow")
                    .map(|(_, v)| v.as_str()),
                Some("POST")
            );

            // PUT with malformed JSON body returns 400 INVALID_JSON (before 405, matching Express)
            let (status, hdrs, bytes) = server.raw_request_parsed(
                "PUT",
                &path,
                &[
                    ("Accept", "application/fhir+json"),
                    ("Content-Type", "application/fhir+json"),
                ],
                b"{broken-json",
            );
            assert_eq!(
                status,
                400,
                "PUT invalid JSON {path}: {}",
                String::from_utf8_lossy(&bytes)
            );
            assert!(
                hdrs.iter().all(|(k, _)| k != "allow"),
                "400 INVALID_JSON should not carry Allow: POST"
            );
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                body["issue"][0]["extension"][0]["valueString"], "INVALID_JSON",
                "{body}"
            );
        }
    }
}

/// Fix R2 (engine + HTTP, sessionless & sealed): special CodeSystem, unsupported `contained`
/// resource, and >100-level deep nesting inside `$batch-validate-code` yield per-entry embedded
/// `OperationOutcome`s inside HTTP `200 Parameters`, leaving sibling entries intact.
#[test]
fn batch_validate_code_sessionless_and_sealed_isolate_bad_supplied_resources_per_entry() {
    // 1. Direct engine check across R3, R4, R5
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let batch = params(vec![
        vp(vec![
            json!({"name": "tx-resource", "resource": special_ucum_cs()}),
            json!({"name": "coding", "valueCoding": {"system": "http://unitsofmeasure.org", "code": "mg"}}),
        ]),
        vp(vec![
            json!({"name": "valueSet", "resource": contained_cs_in_vs()}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/t266/inner", "code": "A"}}),
        ]),
        vp(vec![
            json!({"name": "codeSystem", "resource": deep_nested_cs(105)}),
            json!({"name": "code", "valueCode": "leaf"}),
        ]),
        vp(vec![
            json!({"name": "codeSystem", "resource": ordinary_cs()}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/t266/ordinary-cs", "code": "ok"}}),
        ]),
    ]);
    for rel in [Release::R3, Release::R4, Release::R5] {
        let out = execute_release(
            rel,
            &catalog.view(vec![], &batch),
            "ValueSet",
            "batch-validate-code",
            &batch,
        )
        .expect("sessionless batch must return Ok(Parameters) with per-entry OperationOutcomes");
        let entries = out["parameter"].as_array().unwrap();
        assert_eq!(entries.len(), 4, "{out}");
        assert_eq!(
            entries[0]["resource"]["resourceType"], "OperationOutcome",
            "{out}"
        );
        assert_eq!(entries[0]["resource"]["issue"][0]["code"], "forbidden");
        assert_eq!(
            entries[0]["resource"]["issue"][0]["extension"][0]["valueString"],
            "TX_SPECIAL_CODE_SYSTEM_SENT"
        );
        assert_eq!(
            entries[1]["resource"]["resourceType"], "OperationOutcome",
            "{out}"
        );
        assert_eq!(entries[1]["resource"]["issue"][0]["code"], "not-supported");
        assert_eq!(
            entries[1]["resource"]["issue"][0]["extension"][0]["valueString"],
            "CONTAINED_RESOURCE_NOT_SUPPORTED"
        );
        assert_eq!(
            entries[2]["resource"]["resourceType"], "OperationOutcome",
            "{out}"
        );
        assert_eq!(entries[2]["resource"]["issue"][0]["code"], "structure");
        assert_eq!(
            entries[3]["resource"]["resourceType"], "Parameters",
            "{out}"
        );
        assert!(
            entries[3]["resource"]["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "result" && p["valueBoolean"] == true),
            "sibling valid entry must succeed: {out}"
        );
    }

    // 2. Live HTTP server: sessionless + sealed vs unsealed sessions
    let (_dir, server) = start_minimal_server();

    // Global special tx-resource with 0 validation entries -> 200 empty Parameters
    let zero_entries = params(vec![
        json!({"name": "tx-resource", "resource": special_ucum_cs()}),
    ]);
    let (status, resp) = post_with_cache(
        &server,
        "/r4/ValueSet/$batch-validate-code",
        None,
        &zero_entries,
    );
    assert_eq!(status, 200, "{resp}");
    assert_eq!(resp, json!({"resourceType": "Parameters", "parameter": []}));

    // The same top-level refusal belongs to each validation, including an
    // entry that would otherwise fail a different local check.
    let shared = params(vec![
        json!({"name":"tx-resource", "resource":special_ucum_cs()}),
        vp(vec![json!({"name":"code", "valueCode":"mg"})]),
        vp(vec![
            json!({"name":"valueSet", "resource":contained_cs_in_vs()}),
        ]),
    ]);
    let (status, resp) =
        post_with_cache(&server, "/r4/ValueSet/$batch-validate-code", None, &shared);
    assert_eq!(status, 200, "{resp}");
    let entries = resp["parameter"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        assert_eq!(entry["resource"]["issue"][0]["code"], "forbidden", "{resp}");
    }

    // Global special codeSystem overridden by entry 2 -> entry 0 gets embedded 403 OO, entry 1 succeeds
    let global_override = params(vec![
        json!({"name": "codeSystem", "resource": special_ucum_cs()}),
        vp(vec![json!({"name": "code", "valueCode": "mg"})]),
        vp(vec![
            json!({"name": "codeSystem", "resource": ordinary_cs()}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/t266/ordinary-cs", "code": "ok"}}),
        ]),
    ]);
    let (status, resp) = post_with_cache(
        &server,
        "/r4/CodeSystem/$batch-validate-code",
        None,
        &global_override,
    );
    assert_eq!(status, 200, "{resp}");
    let entries = resp["parameter"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{resp}");
    assert_eq!(entries[0]["resource"]["resourceType"], "OperationOutcome");
    assert_eq!(entries[0]["resource"]["issue"][0]["code"], "forbidden");
    assert_eq!(entries[1]["resource"]["resourceType"], "Parameters");
    assert!(
        entries[1]["resource"]["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
    );

    // Sealed session: Pass 1 does NOT front-load -> per-entry embedded OperationOutcomes (HTTP 200)
    let sealed_id = start_cache(&server, "r4", true);
    let (status, resp) = post_with_cache(
        &server,
        "/r4/ValueSet/$batch-validate-code",
        Some(&sealed_id),
        &batch,
    );
    assert_eq!(status, 200, "{resp}");
    let entries = resp["parameter"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "{resp}");
    assert_eq!(entries[0]["resource"]["issue"][0]["code"], "forbidden");
    assert_eq!(entries[1]["resource"]["issue"][0]["code"], "not-supported");
    assert_eq!(entries[2]["resource"]["issue"][0]["code"], "structure");
    assert_eq!(entries[3]["resource"]["resourceType"], "Parameters");

    // Unsealed session: Pass 1 (`frontLoadBatch`) refuses special CS (403), contained CS (400),
    // and deep nesting (400) at the outer batch level without caching invalid resources.
    let unsealed_id = start_cache(&server, "r4", false);

    let (status, resp) = post_with_cache(
        &server,
        "/r4/ValueSet/$batch-validate-code",
        Some(&unsealed_id),
        &params(vec![vp(vec![
            json!({"name": "tx-resource", "resource": special_ucum_cs()}),
            json!({"name": "coding", "valueCoding": {"system": "http://unitsofmeasure.org", "code": "mg"}}),
        ])]),
    );
    assert_eq!(status, 403, "{resp}");
    assert_eq!(
        resp["issue"][0]["extension"][0]["valueString"],
        "TX_SPECIAL_CODE_SYSTEM_SENT"
    );

    let (status, resp) = post_with_cache(
        &server,
        "/r4/ValueSet/$batch-validate-code",
        Some(&unsealed_id),
        &params(vec![vp(vec![
            json!({"name": "valueSet", "resource": contained_cs_in_vs()}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/t266/inner", "code": "A"}}),
        ])]),
    );
    assert_eq!(status, 400, "{resp}");
    assert_eq!(
        resp["issue"][0]["extension"][0]["valueString"],
        "CONTAINED_RESOURCE_NOT_SUPPORTED"
    );

    let (status, resp) = post_with_cache(
        &server,
        "/r4/ValueSet/$batch-validate-code",
        Some(&unsealed_id),
        &params(vec![vp(vec![
            json!({"name": "codeSystem", "resource": deep_nested_cs(105)}),
            json!({"name": "code", "valueCode": "leaf"}),
        ])]),
    );
    assert_eq!(status, 400, "{resp}");
    assert_eq!(resp["issue"][0]["code"], "structure");
}
