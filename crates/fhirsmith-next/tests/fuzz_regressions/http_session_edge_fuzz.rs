//! Permanent deterministic regression & edge-hardening suite for `src/http.rs` and
//! `src/session.rs` (Task 254 Tracks #3 & #4):
//! 1. Raw TCP hostile HTTP/1.1 wire resilience (truncated/mismatched Content-Length,
//!    invalid chunked encoding, malformed request lines, invalid UTF-8, oversized bodies,
//!    pipelined requests, abrupt disconnects).
//! 2. Regression for `header_cache_id` (`$cache-control?mode=check|end`): rejects non-UTF-8,
//!    duplicate/comma-separated (`CACHE_ID_DUPLICATE`), and overlong (>128 byte) `X-Cache-Id`.
//! 3. Regression for quadratic DoS in `src/http/duplicates.rs` (`found_outcome` O(N^2) column
//!    re-scan + per-duplicate `Accept-Language` re-parsing + unbounded issue vector).
//! 4. Regression for large `application/x-www-form-urlencoded` body & `_elements` O(N^2) dedup.
//! 5. `GET` vs `POST Parameters` semantic equivalence across `/r3`, `/r4`, and `/r5` in JSON
//!    and XML for `$expand`, `$validate-code`, `$lookup`, `$subsumes`, `$translate`, and search.
//! 6. Tight `session.rs` eviction limits (`session_max_bytes`, `session_max_count`,
//!    `session_max_total_bytes`, TTL expiry + automatic reclaim, closed/expired fates).
//! 7. Regression for SIGHUP hot-reload FD leak (`LiveRoute` dropping Generation-0 catalogs).

use crate::common::server::{TestServer as InnerServer, parse_http_status as parse_status};
use fhirsmith_next::release::Release;
use fhirsmith_next::xml::from_xml;
use serde_json::{Value, json};
use std::io::Write;
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

struct TestServer {
    inner: InnerServer,
    _dir: tempfile::TempDir,
}

impl TestServer {
    fn start(extra_manifest: Value) -> Self {
        let dir = tempfile::tempdir().expect("create tempdir");
        write_fixture_resources(dir.path());
        let session_db = dir.path().join("sessions.sqlite");
        let closure_db = dir.path().join("closure.db");
        let mut manifest = json!({
            "listen": "127.0.0.1:0",
            "session_db": session_db,
            "max_request_bytes": 262_144,
            "r3_resources": [
                dir.path().join("cs.json"),
                dir.path().join("vs.json"),
                dir.path().join("cm.json"),
            ],
            "resources": [
                dir.path().join("cs.json"),
                dir.path().join("vs.json"),
                dir.path().join("cm.json"),
            ],
            "r5_resources": [
                dir.path().join("cs.json"),
                dir.path().join("vs.json"),
                dir.path().join("cm.json"),
            ],
            "closure": {
                "enabled": true,
                "database": closure_db,
                "max_tables": 8,
                "max_concepts_per_table": 16,
                "max_concepts_per_request": 8,
            }
        });
        if let (Some(base), Some(extra)) = (manifest.as_object_mut(), extra_manifest.as_object()) {
            for (k, v) in extra {
                base.insert(k.clone(), v.clone());
            }
        }
        let manifest_path = dir.path().join("manifest.json");
        std::fs::write(&manifest_path, manifest.to_string()).expect("write manifest");

        let inner = InnerServer::start(&manifest_path);
        Self { inner, _dir: dir }
    }

    fn raw_exchange(&self, payload: &[u8], shutdown_write: bool) -> Vec<u8> {
        self.inner
            .raw_exchange(payload, Duration::from_secs(5), shutdown_write)
    }

    fn http_request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let body_opt = if !body.is_empty() || matches!(method, "POST" | "PUT") {
            Some(body)
        } else {
            None
        };
        self.inner
            .send_headers_and_body(method, path, headers, body_opt)
    }

    fn assert_healthy(&self, label: &str) {
        let (st, _, _) = self.http_request("GET", "/r4/metadata", &[], b"");
        assert_eq!(st, 200, "[{label}] /r4/metadata must stay 200");
        let (st2, _, _) = self.http_request(
            "POST",
            "/r4/CodeSystem/$validate-code",
            &[("Content-Type", "application/fhir+json")],
            br#"{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/cs-edge"},{"name":"code","valueCode":"mg/dL"}]}"#,
        );
        assert_eq!(st2, 200, "[{label}] $validate-code must stay 200");
    }

    #[cfg(target_os = "linux")]
    fn send_sighup(&self) {
        self.inner.send_sighup();
    }

    #[cfg(target_os = "linux")]
    fn wait_for_reloads(&self, expected: usize, timeout: Duration) {
        self.inner
            .wait_for_stderr_count("Reload complete", expected, timeout);
    }
}

fn write_fixture_resources(dir: &Path) {
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "cs-edge",
        "url": "http://example.org/cs-edge",
        "version": "1.0.0",
        "name": "EdgeCodeSystem",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "concept": [
            {
                "code": "parent",
                "display": "Parent Concept",
                "concept": [
                    {"code": "child-a", "display": "Child Alpha"},
                    {"code": "mg/dL", "display": "Milligrams per deciliter"}
                ]
            },
            {
                "code": "retired-code",
                "display": "Retired Concept",
                "property": [{"code": "status", "valueCode": "retired"}]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "vs-edge",
        "url": "http://example.org/vs-edge",
        "version": "1.0.0",
        "name": "EdgeValueSet",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs-edge"}]
        }
    });
    let cm = json!({
        "resourceType": "ConceptMap",
        "id": "cm-edge",
        "url": "http://example.org/cm-edge",
        "version": "1.0.0",
        "status": "active",
        "group": [{
            "source": "http://example.org/cs-edge",
            "target": "http://example.org/cs-target",
            "element": [{
                "code": "child-a",
                "target": [{
                    "code": "t-alpha",
                    "display": "Target Alpha",
                    "relationship": "equivalent"
                }]
            }]
        }]
    });
    std::fs::write(dir.join("cs.json"), cs.to_string()).unwrap();
    std::fs::write(dir.join("vs.json"), vs.to_string()).unwrap();
    std::fs::write(dir.join("cm.json"), cm.to_string()).unwrap();
}

fn strip_volatile(v: &mut Value, parent_key: Option<&str>) {
    match v {
        Value::Object(map) => {
            for k in ["id", "timestamp", "lastUpdated", "date", "meta", "link"] {
                map.remove(k);
            }
            if parent_key == Some("expansion") {
                map.remove("identifier");
            }
            for (k, val) in map.iter_mut() {
                strip_volatile(val, Some(k.as_str()));
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_volatile(item, parent_key);
            }
        }
        _ => {}
    }
}

#[test]
fn raw_tcp_hostile_wire_resilience_and_header_cache_id_validation() {
    let srv = TestServer::start(json!({}));

    let cases: &[(&str, &[u8], bool)] = &[
        (
            "truncated-content-length",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{\"resour",
            true,
        ),
        (
            "duplicate-content-length",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: 10\r\nContent-Length: 20\r\nConnection: close\r\n\r\n0123456789",
            false,
        ),
        (
            "negative-content-length",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: -5\r\nConnection: close\r\n\r\n",
            false,
        ),
        (
            "invalid-chunk-size",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nZZZ\r\nhello\r\n0\r\n\r\n",
            false,
        ),
        (
            "truncated-chunk",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n10\r\nabc",
            true,
        ),
        ("garbage-request-line", b"NOT_HTTP_AT_ALL\r\n\r\n", false),
        (
            "bad-http-version",
            b"GET /r4/metadata HTTP/9.9\r\nHost: x\r\n\r\n",
            false,
        ),
        (
            "nul-in-request-line",
            b"GET /r4/meta\x00data HTTP/1.1\r\nHost: x\r\n\r\n",
            false,
        ),
        (
            "invalid-utf8-path-percent",
            b"GET /r4/CodeSystem/%c0%af HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            false,
        ),
        (
            "invalid-utf8-raw-path",
            b"GET /r4/CodeSystem/\xff\xfe HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            false,
        ),
        (
            "invalid-utf8-json-body",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xff\xfe\xfd\xfc",
            false,
        ),
        (
            "invalid-utf8-xml-body",
            b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+xml\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xff\xfe\xfd\xfc",
            false,
        ),
    ];

    for &(name, payload, shut_wr) in cases {
        let resp = srv.raw_exchange(payload, shut_wr);
        let st = parse_status(&resp);
        assert!(
            st.is_some_and(|c| (400..500).contains(&c)),
            "[{name}] expected 4xx, got {st:?}: {:?}",
            String::from_utf8_lossy(&resp[..resp.len().min(200)])
        );
    }

    // Regression: `$cache-control?mode=check|end` rejects non-UTF-8 and overlong (>128B)
    // `X-Cache-Id` headers with 400 (preventing huge valueId reflection), while operations
    // reject duplicate `X-Cache-Id` headers with 400 CACHE_ID_DUPLICATE.
    for mode in ["check", "end"] {
        let non_utf8 =
            format!("GET /r4/$cache-control?mode={mode} HTTP/1.1\r\nHost: x\r\nX-Cache-Id: ");
        let mut wire = non_utf8.into_bytes();
        wire.extend_from_slice(b"\xff\xfe\r\nConnection: close\r\n\r\n");
        let resp = srv.raw_exchange(&wire, false);
        assert_eq!(parse_status(&resp), Some(400), "non-UTF-8 mode={mode}");

        let long_id = "a".repeat(200);
        let (st_long, _, _) = srv.http_request(
            "GET",
            &format!("/r4/$cache-control?mode={mode}"),
            &[("X-Cache-Id", &long_id)],
            b"",
        );
        assert_eq!(st_long, 400, "oversized X-Cache-Id mode={mode}");
    }
    let (st_dup, _, body_dup) = srv.http_request(
        "GET",
        "/r4/CodeSystem/$validate-code?url=http://example.org/cs-edge&code=child-a",
        &[("X-Cache-Id", "id-one"), ("X-Cache-Id", "id-two")],
        b"",
    );
    assert_eq!(
        st_dup, 400,
        "duplicate X-Cache-Id on operation must return 400"
    );
    assert!(
        String::from_utf8_lossy(&body_dup).contains("CACHE_ID_DUPLICATE"),
        "expected CACHE_ID_DUPLICATE on operation"
    );

    // Oversized declared and chunked bodies (> 256 KB max_request_bytes) -> 413
    let declared_oversize = b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: 300000\r\nConnection: close\r\n\r\n{}";
    assert_eq!(
        parse_status(&srv.raw_exchange(declared_oversize, false)),
        Some(413)
    );

    let mut chunked_oversize =
        b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            .to_vec();
    for _ in 0..5 {
        chunked_oversize.extend_from_slice(b"10000\r\n");
        chunked_oversize.extend_from_slice(&vec![b' '; 65_536]);
        chunked_oversize.extend_from_slice(b"\r\n");
    }
    chunked_oversize.extend_from_slice(b"0\r\n\r\n");
    assert_eq!(
        parse_status(&srv.raw_exchange(&chunked_oversize, false)),
        Some(413)
    );

    // HTTP/1.1 pipelined requests on one connection -> all 5 responses received cleanly.
    let mut piped = Vec::new();
    piped.extend_from_slice(b"GET /r4/metadata HTTP/1.1\r\nHost: x\r\n\r\n");
    piped.extend_from_slice(b"GET /r4/CodeSystem/missing-id HTTP/1.1\r\nHost: x\r\n\r\n");
    piped.extend_from_slice(
        b"POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: 3\r\n\r\n{{{",
    );
    piped.extend_from_slice(b"GET /r5/$versions HTTP/1.1\r\nHost: x\r\n\r\n");
    piped.extend_from_slice(b"GET /r3/metadata HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    let piped_resp = srv.raw_exchange(&piped, false);
    let resp_count = piped_resp
        .windows(b"HTTP/1.1 ".len())
        .filter(|w| *w == b"HTTP/1.1 ")
        .count();
    assert_eq!(resp_count, 5, "all 5 pipelined requests must get responses");

    // Abrupt disconnect mid-request & mid-response
    for _ in 0..5 {
        let mut s = TcpStream::connect(srv.inner.addr()).unwrap();
        let _ = s.write_all(
            b"POST /r4/ValueSet/$expand HTTP/1.1\r\nHost: x\r\nContent-Type: application/fhir+json\r\nContent-Length: 20000\r\n\r\n{\"resourceType\":",
        );
        drop(s);
    }
    srv.assert_healthy("post-hostile-wire");
}

#[test]
fn duplicates_and_form_and_elements_dos_regressions_are_linear_time() {
    let srv = TestServer::start(json!({}));

    // 1. Single-line JSON with 3,000 duplicate keys + 16 KB Accept-Language header.
    // Previously blew past 5 seconds under ASAN due to O(N^2) column scan + O(N*M)
    // Accept-Language re-parsing inside `found_outcome`.
    let mut dup_body = String::from(r#"{"resourceType":"Parameters""#);
    for _ in 0..3_000 {
        dup_body.push_str(r#","a":1"#);
    }
    dup_body.push('}');
    let huge_lang = "fr-FR;q=0.5, ".repeat(1_200) + "de-DE;q=0.9";

    for path in ["/r4/CodeSystem/$validate-code", "/r4/NotARealPath"] {
        let t0 = Instant::now();
        let (st, _, body) = srv.http_request(
            "POST",
            path,
            &[
                ("Content-Type", "application/fhir+json"),
                ("Accept-Language", &huge_lang),
            ],
            dup_body.as_bytes(),
        );
        let elapsed = t0.elapsed();
        assert_eq!(st, 400, "{path} must reject duplicate keys with 400");
        assert!(
            elapsed < Duration::from_secs(2),
            "{path} duplicate-key scan took {elapsed:?} (expected linear time)"
        );
        let oo: Value = serde_json::from_slice(&body).expect("valid OperationOutcome JSON");
        let issues = oo["issue"].as_array().expect("issues array");
        assert!(
            !issues.is_empty() && issues.len() <= 1000,
            "issues={}",
            issues.len()
        );
        assert!(
            issues[0]["details"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("Duplikat"),
            "expected German message from Accept-Language: {}",
            issues[0]
        );
    }

    // 2. Large `application/x-www-form-urlencoded` body (50,000 params, ~200 KB)
    let mut form = String::with_capacity(200_000);
    for _ in 0..50_000 {
        form.push_str("a=1&");
    }
    form.push_str("_count=5");
    let t1 = Instant::now();
    let (st_form, _, _) = srv.http_request(
        "POST",
        "/r4/CodeSystem/_search",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        form.as_bytes(),
    );
    assert_eq!(st_form, 200);
    assert!(
        t1.elapsed() < Duration::from_secs(2),
        "large form took {:?}",
        t1.elapsed()
    );

    // 3. Search `_elements` with 10,000 distinct element names (previously O(N^2) dedup)
    let mut elems = String::from("_count=5&_elements=");
    for i in 0..10_000 {
        if i > 0 {
            elems.push(',');
        }
        elems.push_str(&format!("e{i}"));
    }
    let t2 = Instant::now();
    let (st_el, _, _) = srv.http_request(
        "POST",
        "/r4/CodeSystem/_search",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        elems.as_bytes(),
    );
    assert_eq!(st_el, 200);
    assert!(
        t2.elapsed() < Duration::from_secs(2),
        "10k _elements took {:?}",
        t2.elapsed()
    );
}

#[test]
fn get_vs_post_parameters_equivalence_across_r3_r4_r5_json_and_xml() {
    let srv = TestServer::start(json!({}));

    let compare = |rel: Release, op_path: &str, query: &str, post_params: Value, xml: bool| {
        let ep = rel.endpoint();
        let g_path = if xml {
            format!("{ep}/{op_path}?{query}&_format=xml")
        } else {
            format!("{ep}/{op_path}?{query}")
        };
        let p_path = if xml {
            format!("{ep}/{op_path}?_format=xml")
        } else {
            format!("{ep}/{op_path}")
        };
        let (gs, _, gb) = srv.http_request("GET", &g_path, &[], b"");
        let body = json!({"resourceType": "Parameters", "parameter": post_params}).to_string();
        let (ps, _, pb) = srv.http_request(
            "POST",
            &p_path,
            &[("Content-Type", "application/fhir+json")],
            body.as_bytes(),
        );
        assert_eq!(
            gs,
            200,
            "GET {g_path} failed: {}",
            String::from_utf8_lossy(&gb)
        );
        assert_eq!(
            ps,
            200,
            "POST {p_path} failed: {}",
            String::from_utf8_lossy(&pb)
        );
        let mut gv: Value = if xml {
            from_xml(std::str::from_utf8(&gb).unwrap(), rel).unwrap()
        } else {
            serde_json::from_slice(&gb).unwrap()
        };
        let mut pv: Value = if xml {
            from_xml(std::str::from_utf8(&pb).unwrap(), rel).unwrap()
        } else {
            serde_json::from_slice(&pb).unwrap()
        };
        strip_volatile(&mut gv, None);
        strip_volatile(&mut pv, None);
        assert_eq!(gv, pv, "GET vs POST mismatch on {ep}/{op_path} (xml={xml})");
    };

    for rel in [Release::R3, Release::R4, Release::R5] {
        for xml in [false, true] {
            compare(
                rel,
                "ValueSet/$expand",
                "url=http%3A%2F%2Fexample.org%2Fvs-edge&activeOnly=true&displayLanguage=en&offset=0&count=2&filter=Child+Alpha",
                json!([
                    {"name": "url", "valueUri": "http://example.org/vs-edge"},
                    {"name": "activeOnly", "valueBoolean": true},
                    {"name": "displayLanguage", "valueCode": "en"},
                    {"name": "offset", "valueInteger": 0},
                    {"name": "count", "valueInteger": 2},
                    {"name": "filter", "valueString": "Child Alpha"},
                ]),
                xml,
            );
            compare(
                rel,
                "CodeSystem/$validate-code",
                "url=http%3A%2F%2Fexample.org%2Fcs-edge&code=mg%2FdL&display=Milligrams%20per%20deciliter&activeOnly=true&displayLanguage=en",
                json!([
                    {"name": "url", "valueUri": "http://example.org/cs-edge"},
                    {"name": "code", "valueCode": "mg/dL"},
                    {"name": "display", "valueString": "Milligrams per deciliter"},
                    {"name": "activeOnly", "valueBoolean": true},
                    {"name": "displayLanguage", "valueCode": "en"},
                ]),
                xml,
            );
            compare(
                rel,
                "ValueSet/$validate-code",
                "url=http%3A%2F%2Fexample.org%2Fvs-edge&system=http%3A%2F%2Fexample.org%2Fcs-edge&code=child-a&display=Child+Alpha",
                json!([
                    {"name": "url", "valueUri": "http://example.org/vs-edge"},
                    {"name": "system", "valueUri": "http://example.org/cs-edge"},
                    {"name": "code", "valueCode": "child-a"},
                    {"name": "display", "valueString": "Child Alpha"},
                ]),
                xml,
            );
            compare(
                rel,
                "CodeSystem/$lookup",
                "system=http%3A%2F%2Fexample.org%2Fcs-edge&code=child-a&property=display&property=parent&displayLanguage=en",
                json!([
                    {"name": "system", "valueUri": "http://example.org/cs-edge"},
                    {"name": "code", "valueCode": "child-a"},
                    {"name": "property", "valueCode": "display"},
                    {"name": "property", "valueCode": "parent"},
                    {"name": "displayLanguage", "valueCode": "en"},
                ]),
                xml,
            );
            compare(
                rel,
                "CodeSystem/$subsumes",
                "system=http%3A%2F%2Fexample.org%2Fcs-edge&codeA=parent&codeB=child-a",
                json!([
                    {"name": "system", "valueUri": "http://example.org/cs-edge"},
                    {"name": "codeA", "valueCode": "parent"},
                    {"name": "codeB", "valueCode": "child-a"},
                ]),
                xml,
            );
            compare(
                rel,
                "ConceptMap/$translate",
                "url=http%3A%2F%2Fexample.org%2Fcm-edge&system=http%3A%2F%2Fexample.org%2Fcs-edge&code=child-a",
                json!([
                    {"name": "url", "valueUri": "http://example.org/cm-edge"},
                    {"name": "system", "valueUri": "http://example.org/cs-edge"},
                    {"name": "code", "valueCode": "child-a"},
                ]),
                xml,
            );

            // Search parity: GET ?params vs POST /_search form-urlencoded
            for kind in ["CodeSystem", "ValueSet"] {
                let ep = rel.endpoint();
                let fmt_q = if xml { "&_format=xml" } else { "" };
                let (gs, _, gb) = srv.http_request(
                    "GET",
                    &format!("{ep}/{kind}?status=active&_count=5{fmt_q}"),
                    &[],
                    b"",
                );
                let p_path = if xml {
                    format!("{ep}/{kind}/_search?_format=xml")
                } else {
                    format!("{ep}/{kind}/_search")
                };
                let (ps, _, pb) = srv.http_request(
                    "POST",
                    &p_path,
                    &[("Content-Type", "application/x-www-form-urlencoded")],
                    b"status=active&_count=5",
                );
                assert_eq!((gs, ps), (200, 200));
                let mut gv: Value = if xml {
                    from_xml(std::str::from_utf8(&gb).unwrap(), rel).unwrap()
                } else {
                    serde_json::from_slice(&gb).unwrap()
                };
                let mut pv: Value = if xml {
                    from_xml(std::str::from_utf8(&pb).unwrap(), rel).unwrap()
                } else {
                    serde_json::from_slice(&pb).unwrap()
                };
                strip_volatile(&mut gv, None);
                strip_volatile(&mut pv, None);
                assert_eq!(
                    gv, pv,
                    "search GET vs POST mismatch on {ep}/{kind} (xml={xml})"
                );
            }
        }
    }
}

#[test]
fn tight_session_eviction_boundaries_and_ttl_reclaim() {
    let srv = TestServer::start(json!({
        "session_max_bytes": 512,
        "session_max_count": 2,
        "session_max_total_bytes": 600,
        // Use 3s instead of 1s: session TTL compares whole Unix seconds (`touched > now - ttl`),
        // so `ttl = 1` can expire across a single second tick under parallel test load.
        "session_idle_seconds": 3,
    }));

    let start_with = |tag: &str, pad: usize| -> (u16, String, Vec<u8>) {
        let body = json!({
            "resourceType": "Parameters",
            "parameter": [{
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": format!("urn:tight:{tag}"),
                    "version": "1",
                    "content": "complete",
                    "concept": [{"code": "a", "display": "x".repeat(pad)}]
                }
            }]
        })
        .to_string();
        srv.http_request(
            "POST",
            "/r4/$cache-control?mode=start",
            &[("Content-Type", "application/fhir+json")],
            body.as_bytes(),
        )
    };

    let extract_id = |head: &str| -> String {
        head.lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("x-cache-id")
                    .then(|| v.trim().to_owned())
            })
            .expect("x-cache-id header")
    };

    // 1. Per-session max_bytes -> 413
    let (st_big, _, _) = start_with("too-big", 1024);
    assert_eq!(st_big, 413);

    // 2. Fill session_max_count (2) -> 3rd gets 503 + Retry-After
    let (s1, h1, _) = start_with("s1", 20);
    let (s2, h2, _) = start_with("s2", 20);
    assert_eq!((s1, s2), (200, 200));
    let id1 = extract_id(&h1);
    let id2 = extract_id(&h2);
    let (s3, h3, _) = start_with("s3", 20);
    assert_eq!(s3, 503);
    assert!(h3.to_ascii_lowercase().contains("retry-after: 1"));

    // 3. End s1 -> subsequent use returns 404 CACHE_ID_CLOSED
    let (st_end, _, _) = srv.http_request(
        "GET",
        "/r4/$cache-control?mode=end",
        &[("X-Cache-Id", &id1)],
        b"",
    );
    assert_eq!(st_end, 200);
    let (st_closed, _, body_closed) = srv.http_request(
        "GET",
        "/r4/CodeSystem/$validate-code?url=http://example.org/cs-edge&code=child-a",
        &[("X-Cache-Id", &id1)],
        b"",
    );
    assert_eq!(st_closed, 404);
    assert!(String::from_utf8_lossy(&body_closed).contains("CACHE_ID_CLOSED"));

    // 4. Total unique bytes boundary (600B): s2 holds ~150B, starting a 360B + 200B pair trips 503
    let (s4, h4, _) = start_with("s4", 300);
    assert_eq!(s4, 200);
    let id4 = extract_id(&h4);
    // Re-ending s2 frees room, but starting a 350B payload while s4 holds ~440B exceeds 600B -> 503
    let _ = srv.http_request(
        "GET",
        "/r4/$cache-control?mode=end",
        &[("X-Cache-Id", &id2)],
        b"",
    );
    let (s_over_total, _, _) = start_with("over-total", 200);
    assert_eq!(s_over_total, 503);

    // 5. Wait for 3s idle TTL -> automatic reclaim on next start, old id4 reports CACHE_ID_EXPIRED
    std::thread::sleep(Duration::from_millis(3500));
    let (s_after_ttl, _, _) = start_with("after-ttl", 200);
    assert_eq!(s_after_ttl, 200);
    let (st_exp, _, body_exp) = srv.http_request(
        "GET",
        "/r4/CodeSystem/$validate-code?url=http://example.org/cs-edge&code=child-a",
        &[("X-Cache-Id", &id4)],
        b"",
    );
    assert_eq!(st_exp, 404);
    assert!(String::from_utf8_lossy(&body_exp).contains("CACHE_ID_EXPIRED"));
}

#[cfg(target_os = "linux")]
#[test]
fn sighup_hot_reloads_do_not_leak_file_descriptors() {
    let srv = TestServer::start(json!({}));
    let pid = srv.inner.pid();
    let count_fds = || {
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .count()
    };

    srv.assert_healthy("pre-sighup");
    std::thread::sleep(Duration::from_millis(200));
    let baseline = count_fds();

    for reload_num in 1..=4 {
        srv.send_sighup();
        srv.wait_for_reloads(reload_num, Duration::from_secs(10));
        srv.assert_healthy(&format!("post-sighup-{reload_num}"));
    }
    std::thread::sleep(Duration::from_millis(300));
    let final_fds = count_fds();
    assert!(
        final_fds <= baseline + 2,
        "SIGHUP leaked file descriptors: baseline={baseline}, after 4 reloads={final_fds}"
    );
}
