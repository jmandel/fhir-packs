//! Port of the 2 upstream `HealthIntersections/FHIRsmith` terminology commits
//! `456744bf..604b9c39`:
//! 1. `0710cbbd` (`fix validation of unknown code system`):
//!    - On `CodeSystem/$validate-code` (`internallyDefined` internal value set), downgrading an
//!      unknown-system error on a multi-coding `CodeableConcept` to `warning` keeps the original
//!      `UNKNOWN_CODESYSTEM*` message (`"could not be found"`) and `operationoutcome-message-id`
//!      instead of rewriting it to `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED`.
//!    - On `ValueSet/$validate-code`, downgrading still rewrites to
//!      `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED`.
//! 2. `eb687db2` (`reject cache before processing input`):
//!    - A `POST` or `PUT` to a tx endpoint with a single `X-Cache-Id` that this endpoint does not
//!      currently hold (never issued, closed, expired, or issued on another endpoint) is answered
//!      immediately with HTTP 404 `OperationOutcome` (`code: "not-found"`,
//!      `tx-issue-type#cache-id-unknown`, `CACHE_ID_UNKNOWN` / `CACHE_ID_CLOSED` / `CACHE_ID_EXPIRED`,
//!      localized via `Accept-Language`, `application/fhir+json`) BEFORE reading or parsing the body
//!      (even for invalid JSON/XML, missing `Content-Type`, or bodies larger than `max_request_bytes`).
//!    - Active caches, `GET`, `/$cache-control`, `/$closure`, non-endpoint paths, and duplicate
//!      (comma-separated / repeated) `X-Cache-Id` headers proceed to normal handling.

use crate::common::fhir::{issues_slice as issues, param};
use crate::common::server::TestServer;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;

const MESSAGE_ID_URL: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id";
const TX_ISSUE_TYPE: &str = "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type";

fn run_engine(catalog: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let payload = json!({"resourceType": "Parameters", "parameter": params});
    let view = catalog.view(vec![], &payload);
    execute(&view, kind, op, &payload).unwrap_or_else(|e| {
        panic!("engine {kind}/${op} failed ({}): {}", e.status, e.message);
    })
}

fn canonical_params(body: &Value, name: &str) -> Vec<String> {
    body["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == name)
        .filter_map(|p| p["valueCanonical"].as_str().map(str::to_owned))
        .collect()
}

fn message_id(iss: &Value) -> Option<&str> {
    iss["extension"]
        .as_array()?
        .iter()
        .find(|e| e["url"] == MESSAGE_ID_URL)
        .and_then(|e| e["valueString"].as_str())
}

// =========================================================================
// 1. Upstream 0710cbbd: CodeSystem/$validate-code keeps UNKNOWN_CODESYSTEM
// =========================================================================

#[test]
fn code_system_validate_cc_keeps_unknown_codesystem_message_when_valid() {
    let known = "http://example.org/fhir/CodeSystem/cc-unknown-known";
    let u2 = "http://hl7.org/fhir/test/CodeSystem/other";
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": known,
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "k1", "display": "K1"}]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    for (coding, unknown_at) in [
        (
            json!([{"system": known, "code": "k1"}, {"system": u2, "code": "other"}]),
            1usize,
        ),
        (
            json!([{"system": u2, "code": "other"}, {"system": known, "code": "k1"}]),
            0usize,
        ),
    ] {
        // Without explicit `url` (matches tests/tx/validate-cc-unknown-systems.test.js)
        // and with explicit `url=known`.
        for extra_url in [false, true] {
            let mut params = vec![
                json!({"name": "codeableConcept", "valueCodeableConcept": {"coding": coding}}),
                json!({"name": "tx-resource", "resource": cs}),
            ];
            if extra_url {
                params.push(json!({"name": "url", "valueUri": known}));
            }
            let res = run_engine(&catalog, "CodeSystem", "validate-code", params);
            assert_eq!(
                param(&res, "result").unwrap()["valueBoolean"],
                true,
                "{res}"
            );
            assert!(
                canonical_params(&res, "x-caused-by-unknown-system").is_empty(),
                "{res}"
            );
            let iss_list = issues(&res);
            assert_eq!(iss_list.len(), 1, "{res}");
            let iss = &iss_list[0];
            assert_eq!(iss["severity"], "warning", "{res}");
            assert_eq!(iss["code"], "not-found", "{res}");
            assert_eq!(
                iss["expression"],
                json!([format!("CodeableConcept.coding[{unknown_at}].system")]),
                "{res}"
            );
            assert_eq!(message_id(iss), Some("UNKNOWN_CODESYSTEM"), "{res}");
            let text = iss["details"]["text"].as_str().unwrap();
            assert!(
                text.contains("could not be found") && !text.contains("value set"),
                "expected UNKNOWN_CODESYSTEM text, got: {text}"
            );
            assert_eq!(
                param(&res, "message").unwrap()["valueString"].as_str(),
                Some(text),
                "{res}"
            );
        }
    }
}

#[test]
fn code_system_validate_cc_keeps_unknown_codesystem_on_display_mismatch_downgrade() {
    let known = "http://example.org/fhir/CodeSystem/cc-unknown-known";
    let u2 = "http://hl7.org/fhir/test/CodeSystem/other";
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": known,
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "k1", "display": "K1"}]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    // Valid code with wrong display -> matched coding exists (`any_matched`), but overall
    // `result` is false. Unknown system coding is downgraded to warning, keeping UNKNOWN_CODESYSTEM.
    let res = run_engine(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": known, "code": "k1", "display": "WRONG"},
                        {"system": u2, "code": "other"}
                    ]
                }
            }),
            json!({"name": "tx-resource", "resource": cs}),
        ],
    );
    assert_eq!(
        param(&res, "result").unwrap()["valueBoolean"],
        false,
        "{res}"
    );
    let unknown_iss = issues(&res)
        .iter()
        .find(|i| i["expression"] == json!(["CodeableConcept.coding[1].system"]))
        .unwrap_or_else(|| panic!("expected issue at coding[1].system in {res}"));
    assert_eq!(unknown_iss["severity"], "warning", "{res}");
    assert_eq!(message_id(unknown_iss), Some("UNKNOWN_CODESYSTEM"), "{res}");
    let text = unknown_iss["details"]["text"].as_str().unwrap();
    assert!(
        text.contains("could not be found") && !text.contains("was not checked"),
        "unexpected text: {text}"
    );
}

#[test]
fn value_set_validate_cc_still_rewrites_unknown_codesystem_to_not_checked() {
    let known = "http://example.org/fhir/CodeSystem/cc-unknown-known";
    let u2 = "http://hl7.org/fhir/test/CodeSystem/other";
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": known,
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "k1", "display": "K1"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/fhir/ValueSet/cc-known-and-u2",
        "version": "1",
        "status": "active",
        "compose": {"include": [{"system": known}, {"system": u2}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    // 1. Valid coding + unknown coding on ValueSet/$validate-code -> UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED
    let ok_res = run_engine(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": known, "code": "k1"},
                        {"system": u2, "code": "other"}
                    ]
                }
            }),
        ],
    );
    assert_eq!(
        param(&ok_res, "result").unwrap()["valueBoolean"],
        true,
        "{ok_res}"
    );
    let iss = &issues(&ok_res)[0];
    assert_eq!(iss["severity"], "warning", "{ok_res}");
    assert_eq!(
        message_id(iss),
        Some("UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED"),
        "{ok_res}"
    );

    // 2. Display-mismatch coding + unknown coding on ValueSet/$validate-code -> also UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED
    let bad_disp = run_engine(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": known, "code": "k1", "display": "WRONG"},
                        {"system": u2, "code": "other"}
                    ]
                }
            }),
        ],
    );
    assert_eq!(
        param(&bad_disp, "result").unwrap()["valueBoolean"],
        false,
        "{bad_disp}"
    );
    let unknown_iss = issues(&bad_disp)
        .iter()
        .find(|i| i["expression"] == json!(["CodeableConcept.coding[1].system"]))
        .unwrap_or_else(|| panic!("expected issue at coding[1].system in {bad_disp}"));
    assert_eq!(unknown_iss["severity"], "warning", "{bad_disp}");
    assert_eq!(
        message_id(unknown_iss),
        Some("UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED"),
        "{bad_disp}"
    );
}

// =========================================================================
// 2. Upstream eb687db2: reject unknown X-Cache-Id before reading body
// =========================================================================

fn read_response_on_keepalive(stream: &mut TcpStream) -> (u16, String, Vec<u8>) {
    let mut head = Vec::new();
    let mut b = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(
            stream.read(&mut b).unwrap(),
            1,
            "unexpected EOF reading head"
        );
        head.push(b[0]);
    }
    let head_str = String::from_utf8_lossy(&head).into_owned();
    let status: u16 = head_str[9..12].parse().unwrap();
    let content_length: usize = head_str
        .to_ascii_lowercase()
        .split("content-length: ")
        .nth(1)
        .and_then(|s| s.split("\r\n").next())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        stream.read_exact(&mut body).unwrap();
    }
    (status, head_str, body)
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let lower = name.to_ascii_lowercase();
    head.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        (k.trim().to_ascii_lowercase() == lower).then(|| v.trim())
    })
}

fn write_test_manifest(
    dir: &Path,
    idle_seconds: i64,
    max_request_bytes: usize,
) -> std::path::PathBuf {
    let cs_path = dir.join("cs.json");
    let vs_path = dir.join("vs.json");
    std::fs::write(
        &cs_path,
        serde_json::to_vec(&json!({
            "resourceType": "CodeSystem",
            "id": "gender",
            "url": "http://hl7.org/fhir/administrative-gender",
            "version": "5.0.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "male", "display": "Male"}]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &vs_path,
        serde_json::to_vec(&json!({
            "resourceType": "ValueSet",
            "id": "gender",
            "url": "http://hl7.org/fhir/ValueSet/administrative-gender",
            "version": "5.0.0",
            "status": "active",
            "compose": {"include": [{"system": "http://hl7.org/fhir/administrative-gender"}]}
        }))
        .unwrap(),
    )
    .unwrap();

    let manifest_path = dir.join("manifest.json");
    let manifest = json!({
        "listen": "127.0.0.1:0",
        "session_db": ":memory:",
        "session_idle_seconds": idle_seconds,
        "max_request_bytes": max_request_bytes,
        "r5_resources": [cs_path, vs_path],
        "resources": [cs_path, vs_path],
        "closure": {"enabled": true, "database": ":memory:"}
    });
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    manifest_path
}

fn padded_validate_body(size: usize) -> Vec<u8> {
    let mut p = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://hl7.org/fhir/ValueSet/administrative-gender"},
            {"name": "coding", "valueCoding": {"system": "http://hl7.org/fhir/administrative-gender", "code": "male", "display": ""}}
        ]
    });
    let base_len = serde_json::to_vec(&p).unwrap().len();
    p["parameter"][1]["valueCoding"]["display"] =
        Value::String("x".repeat(size.saturating_sub(base_len)));
    serde_json::to_vec(&p).unwrap()
}

#[test]
fn refuse_unknown_cache_before_body_mirrors_upstream_eb687db2() {
    let dir = tempdir().unwrap();
    // 64 KB max_request_bytes so we can easily test both <= limit (keep-alive drain)
    // and > limit (refused as 404 before body::read instead of 413).
    let manifest = write_test_manifest(dir.path(), 60, 64 * 1024);
    let srv = TestServer::start(&manifest);

    // 1. Unknown cache-id on POST -> 404 cache-id-unknown, matching what the operation itself says on GET
    let (status, head, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Accept", "application/fhir+json"),
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        Some(&padded_validate_body(3000)),
    );
    assert_eq!(status, 404, "{head}");
    assert_eq!(
        header_value(&head, "content-type"),
        Some("application/fhir+json; charset=utf-8")
    );
    let oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(oo["resourceType"], "OperationOutcome");
    assert_eq!(oo["issue"][0]["severity"], "error");
    assert_eq!(oo["issue"][0]["code"], "not-found");
    assert_eq!(
        oo["issue"][0]["details"]["coding"],
        json!([{"system": TX_ISSUE_TYPE, "code": "cache-id-unknown"}])
    );
    assert_eq!(
        oo["issue"][0]["extension"],
        json!([{"url": MESSAGE_ID_URL, "valueString": "CACHE_ID_UNKNOWN"}])
    );
    assert!(oo["issue"][0].get("diagnostics").is_none());

    // Compare against the operation itself (via GET, which bypasses refuse_unknown_cache)
    let (get_status, _, get_raw) = srv.send_headers_and_body(
        "GET",
        "/tx/r5/ValueSet/$validate-code?url=http://hl7.org/fhir/ValueSet/administrative-gender&system=http://hl7.org/fhir/administrative-gender&code=male",
        &[
            ("Accept", "application/fhir+json"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        None,
    );
    assert_eq!(get_status, 404);
    let later: Value = serde_json::from_slice(&get_raw).unwrap();
    assert_eq!(oo["issue"][0]["extension"], later["issue"][0]["extension"]);
    assert_eq!(
        oo["issue"][0]["details"]["text"],
        later["issue"][0]["details"]["text"]
    );

    // 2. Rejected BEFORE body reading/parsing:
    // 2a. Invalid JSON body -> 404 CACHE_ID_UNKNOWN (NOT 400 Invalid JSON)
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        Some(b"{{{not valid json"),
    );
    assert_eq!(st, 404);
    let oo_bad_json: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        message_id(&oo_bad_json["issue"][0]),
        Some("CACHE_ID_UNKNOWN")
    );

    // 2b. Invalid XML body + Accept: application/fhir+xml -> 404 JSON CACHE_ID_UNKNOWN (matching JS eb687db2)
    let (st, head, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code?_format=application/fhir+xml",
        &[
            ("Accept", "application/fhir+xml"),
            ("Content-Type", "application/fhir+xml"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        Some(b"<Parameters><broken"),
    );
    assert_eq!(st, 404);
    assert_eq!(
        header_value(&head, "content-type"),
        Some("application/fhir+json; charset=utf-8")
    );
    let oo_xml: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&oo_xml["issue"][0]), Some("CACHE_ID_UNKNOWN"));

    // 2c. Oversized body (> max_request_bytes = 64 KB) -> 404 CACHE_ID_UNKNOWN (NOT 413!)
    let oversized = vec![b'x'; 96 * 1024];
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        Some(&oversized),
    );
    assert_eq!(
        st, 404,
        "oversized body with unknown X-Cache-Id must get 404, not 413"
    );
    let oo_big: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&oo_big["issue"][0]), Some("CACHE_ID_UNKNOWN"));

    // 2d. Missing Content-Type -> 404 CACHE_ID_UNKNOWN (NOT 415)
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[("X-Cache-Id", "never-issued-here")],
        Some(b"not-even-json"),
    );
    assert_eq!(st, 404);
    let oo_no_ct: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&oo_no_ct["issue"][0]), Some("CACHE_ID_UNKNOWN"));

    // 2e. PUT to endpoint with unknown X-Cache-Id -> 404 CACHE_ID_UNKNOWN (NOT 405)
    let (st, _, raw) = srv.send_headers_and_body(
        "PUT",
        "/tx/r5/ValueSet/gender",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        Some(b"{{{broken"),
    );
    assert_eq!(st, 404);
    let oo_put: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&oo_put["issue"][0]), Some("CACHE_ID_UNKNOWN"));

    // 2f. Accept-Language localization (`tl` has a CACHE_ID_UNKNOWN template in fhirsmith-messages.json)
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("Accept-Language", "tl"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        Some(b"{{{broken"),
    );
    assert_eq!(st, 404);
    let oo_tl: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&oo_tl["issue"][0]), Some("CACHE_ID_UNKNOWN"));
    let tl_text = oo_tl["issue"][0]["details"]["text"].as_str().unwrap();
    assert!(
        tl_text.contains("Hindi kailanman inilabas ng server na ito")
            && tl_text.contains("never-issued-here"),
        "expected Tagalog CACHE_ID_UNKNOWN message, got: {tl_text}"
    );
    let (get_tl_st, _, get_tl_raw) = srv.send_headers_and_body(
        "GET",
        "/tx/r5/ValueSet/$validate-code?url=http://hl7.org/fhir/ValueSet/administrative-gender&system=http://hl7.org/fhir/administrative-gender&code=male",
        &[
            ("Accept", "application/fhir+json"),
            ("Accept-Language", "tl"),
            ("X-Cache-Id", "never-issued-here"),
        ],
        None,
    );
    assert_eq!(get_tl_st, 404);
    let get_tl: Value = serde_json::from_slice(&get_tl_raw).unwrap();
    assert_eq!(
        oo_tl["issue"][0]["details"]["text"],
        get_tl["issue"][0]["details"]["text"]
    );

    // 3. Passthrough cases (matches tests/tx/uncached-body-limit.test.js lines 122-144):
    // Start a cache on /tx/r5
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/$cache-control?mode=start",
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
        ],
        Some(br#"{"resourceType":"Parameters","parameter":[]}"#),
    );
    assert_eq!(st, 200);
    let started: Value = serde_json::from_slice(&raw).unwrap();
    let cid = param(&started, "cache-id").unwrap()["valueId"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3a. Active cache -> goes on to operation (200)
    let (st, _, _) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Accept", "application/fhir+json"),
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &cid),
        ],
        Some(&padded_validate_body(3000)),
    );
    assert_eq!(st, 200);

    // 3b. Cross-endpoint: R5 cache-id sent to /tx/r4 -> 404 CACHE_ID_UNKNOWN before body parse
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r4/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &cid),
        ],
        Some(b"{{{broken"),
    );
    assert_eq!(st, 404);
    let oo_cross: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&oo_cross["issue"][0]), Some("CACHE_ID_UNKNOWN"));

    // 3c. GET /tx/r5/metadata with unknown X-Cache-Id -> 200
    let (st, _, _) = srv.send_headers_and_body(
        "GET",
        "/tx/r5/metadata",
        &[("Accept", "application/json"), ("X-Cache-Id", "gone")],
        None,
    );
    assert_eq!(st, 200);

    // 3d. POST /tx/r5/$cache-control?mode=end with unknown X-Cache-Id -> 200
    let (st, _, _) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/$cache-control?mode=end",
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
            ("X-Cache-Id", "gone"),
        ],
        Some(br#"{"resourceType":"Parameters","parameter":[]}"#),
    );
    assert_eq!(st, 200);

    // 3e. POST /tx/r5/$cache-control?mode=check with unknown X-Cache-Id -> 200 valid=false
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/$cache-control?mode=check",
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
            ("X-Cache-Id", "gone"),
        ],
        Some(br#"{"resourceType":"Parameters","parameter":[]}"#),
    );
    assert_eq!(st, 200);
    let chk: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(param(&chk, "valid").unwrap()["valueBoolean"], false);

    // 3f. POST /tx/r5/$closure with unknown X-Cache-Id -> goes to $closure (400 CLOSURE_NAME_REQUIRED, not 404 cache-id-unknown)
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/$closure",
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
            ("X-Cache-Id", "gone"),
        ],
        Some(br#"{"resourceType":"Parameters","parameter":[]}"#),
    );
    assert_eq!(
        st,
        400,
        "expected $closure handler (400 CLOSURE_NAME_REQUIRED), got {st}: {}",
        String::from_utf8_lossy(&raw)
    );
    let closure_oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        message_id(&closure_oo["issue"][0]),
        Some("CLOSURE_NAME_REQUIRED")
    );

    // 3g. Two cache-ids in one header -> goes to operation -> 400 CACHE_ID_DUPLICATE
    let two_ids = format!("{cid}, gone");
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Accept", "application/fhir+json"),
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &two_ids),
        ],
        Some(&padded_validate_body(300)),
    );
    assert_eq!(st, 400);
    let two_oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&two_oo["issue"][0]), Some("CACHE_ID_DUPLICATE"));

    // 3h. Two separate X-Cache-Id headers -> goes to operation -> 400 CACHE_ID_DUPLICATE
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Accept", "application/fhir+json"),
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &cid),
            ("X-Cache-Id", "gone"),
        ],
        Some(&padded_validate_body(300)),
    );
    assert_eq!(st, 400);
    let two_hdr_oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        message_id(&two_hdr_oo["issue"][0]),
        Some("CACHE_ID_DUPLICATE")
    );

    // 3i. Non-endpoint path with X-Cache-Id -> 404 "Unknown endpoint" (NOT cache-id-unknown)
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/not-an-endpoint/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", "gone"),
        ],
        Some(b"{}"),
    );
    assert_eq!(st, 404);
    let fallback_oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        fallback_oo["issue"][0]["details"]["text"],
        "Unknown endpoint"
    );
    assert!(fallback_oo["issue"][0].get("extension").is_none());

    // 4. Closed cache -> 404 CACHE_ID_CLOSED before body parse!
    let (st, _, _) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/$cache-control?mode=end",
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
            ("X-Cache-Id", &cid),
        ],
        Some(br#"{"resourceType":"Parameters","parameter":[]}"#),
    );
    assert_eq!(st, 200);
    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &cid),
        ],
        Some(b"{{{broken json after close"),
    );
    assert_eq!(st, 404);
    let closed_oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(message_id(&closed_oo["issue"][0]), Some("CACHE_ID_CLOSED"));
    assert_eq!(
        closed_oo["issue"][0]["details"]["coding"],
        json!([{"system": TX_ISSUE_TYPE, "code": "cache-id-unknown"}])
    );

    // 5. Keep-alive connection: body <= max_request_bytes is drained cleanly so client receives
    // 404 and can immediately reuse the connection for a follow-up request.
    let mut stream = TcpStream::connect(srv.addr()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let payload = vec![b' '; 32 * 1024];
    write!(
        stream,
        "POST /tx/r5/ValueSet/$validate-code HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/fhir+json\r\nX-Cache-Id: never-issued-here\r\nContent-Length: {}\r\n\r\n",
        payload.len()
    )
    .unwrap();
    stream.write_all(&payload).unwrap();
    let (st1, _, body1) = read_response_on_keepalive(&mut stream);
    assert_eq!(st1, 404);
    let oo1: Value = serde_json::from_slice(&body1).unwrap();
    assert_eq!(message_id(&oo1["issue"][0]), Some("CACHE_ID_UNKNOWN"));

    stream
        .write_all(b"GET /tx/r5/metadata HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let (st2, _, _) = read_response_on_keepalive(&mut stream);
    assert_eq!(
        st2, 200,
        "keep-alive connection must remain usable after pre-body 404"
    );
}

#[test]
fn refuse_expired_cache_before_body_parse() {
    let dir = tempdir().unwrap();
    let manifest = write_test_manifest(dir.path(), 1, 64 * 1024);
    let srv = TestServer::start(&manifest);

    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/$cache-control?mode=start",
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
        ],
        Some(br#"{"resourceType":"Parameters","parameter":[]}"#),
    );
    assert_eq!(st, 200);
    let started: Value = serde_json::from_slice(&raw).unwrap();
    let cid = param(&started, "cache-id").unwrap()["valueId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Session TTL is 1s; sleep 2.2s so `touched <= now - ttl`.
    std::thread::sleep(Duration::from_millis(2200));

    let (st, _, raw) = srv.send_headers_and_body(
        "POST",
        "/tx/r5/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &cid),
        ],
        Some(b"{{{broken json after expiry"),
    );
    assert_eq!(st, 404);
    let expired_oo: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        message_id(&expired_oo["issue"][0]),
        Some("CACHE_ID_EXPIRED")
    );
    assert_eq!(
        expired_oo["issue"][0]["details"]["coding"],
        json!([{"system": TX_ISSUE_TYPE, "code": "cache-id-unknown"}])
    );
}
