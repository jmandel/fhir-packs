//! Task 250 Part 1: SIGHUP hot-reload concurrency stress test.
//!
//! Spawns a real `fhirsmith-next` binary serving `/r3`, `/r4`, and `/r5`,
//! hammers all three endpoints from 16 concurrent worker threads with mixed
//! JSON + XML `$expand`, `$validate-code`, `$lookup`, `GET /metadata`,
//! inline `tx-resource` uploads, stateful `$closure`, and `$cache-control`
//! sessions, while atomically rewriting the manifest/resources on disk and
//! sending multiple `SIGHUP` signals (including back-to-back reloads and a
//! deliberately broken manifest reload).

use crate::common::fhir::param as find_param;
use crate::common::server::{TestServer, header_val, try_raw_request_parsed};
use fhirsmith_next::release::Release;
use fhirsmith_next::xml::{from_xml, to_xml};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct ReloadServer {
    inner: TestServer,
    addr: SocketAddr,
    dir: tempfile::TempDir,
    manifest_path: PathBuf,
}

impl ReloadServer {
    fn start(version: &str, concepts: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("create tempdir");
        let manifest_path = dir.path().join("manifest.json");
        write_catalog_generation(dir.path(), &manifest_path, version, concepts);
        let inner = TestServer::start(&manifest_path);
        let addr = inner.addr();
        Self {
            inner,
            addr,
            dir,
            manifest_path,
        }
    }

    fn send_sighup(&self) {
        self.inner.send_sighup();
    }

    fn send_sigterm(&self) {
        self.inner.send_sigterm();
    }

    fn stderr_count(&self, needle: &str) -> usize {
        self.inner.stderr_count(needle)
    }

    fn wait_for_stderr_count(&self, needle: &str, target: usize, timeout: Duration) {
        self.inner.wait_for_stderr_count(needle, target, timeout);
    }

    fn stderr_dump(&self) -> String {
        self.inner.stderr_dump()
    }
}

fn atomic_write(path: &Path, content: &[u8]) {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content).expect("write temp file");
    std::fs::rename(&tmp, path).expect("atomic rename");
}

fn build_cs(version: &str, concepts: &[(&str, &str)]) -> Value {
    let children: Vec<Value> = concepts
        .iter()
        .map(|(code, display)| {
            json!({
                "code": code,
                "display": display,
                "designation": [
                    {"language": "en", "value": display},
                    {"language": "fr", "value": format!("{display} (FR)")}
                ]
            })
        })
        .collect();
    json!({
        "resourceType": "CodeSystem",
        "id": "sighup-cs",
        "url": "http://example.org/cs/sighup",
        "version": version,
        "name": "SighupTestCS",
        "status": "active",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "concept": [
            {
                "code": "root",
                "display": "Root Concept",
                "concept": children
            }
        ]
    })
}

fn build_vs(version: &str) -> Value {
    json!({
        "resourceType": "ValueSet",
        "id": "sighup-vs",
        "url": "http://example.org/vs/sighup",
        "version": version,
        "name": "SighupTestVS",
        "status": "active",
        "compose": {
            "include": [
                {
                    "system": "http://example.org/cs/sighup",
                    "version": version
                }
            ]
        }
    })
}

fn write_catalog_generation(
    dir: &Path,
    manifest_path: &Path,
    version: &str,
    concepts: &[(&str, &str)],
) {
    // Write release-specific files with version-tagged filenames so reloads swap cleanly
    // without mutating files that a concurrent Manifest::load might still be reading.
    let tag = version.replace('.', "_");
    let cs = build_cs(version, concepts);
    let vs = build_vs(version);

    let r3_cs_path = dir.join(format!("r3-cs-{tag}.json"));
    let r3_vs_path = dir.join(format!("r3-vs-{tag}.json"));
    let r4_cs_path = dir.join(format!("r4-cs-{tag}.json"));
    let r4_vs_path = dir.join(format!("r4-vs-{tag}.json"));
    let r5_cs_path = dir.join(format!("r5-cs-{tag}.json"));
    let r5_vs_path = dir.join(format!("r5-vs-{tag}.json"));

    let cs_bytes = cs.to_string();
    let vs_bytes = vs.to_string();
    for p in [&r3_cs_path, &r4_cs_path, &r5_cs_path] {
        atomic_write(p, cs_bytes.as_bytes());
    }
    for p in [&r3_vs_path, &r4_vs_path, &r5_vs_path] {
        atomic_write(p, vs_bytes.as_bytes());
    }

    let manifest = json!({
        "listen": "127.0.0.1:0",
        "session_db": "sessions.sqlite",
        "workers": 8,
        "closure": {
            "enabled": true
        },
        "r3_resources": [r3_cs_path, r3_vs_path],
        "resources": [r4_cs_path, r4_vs_path],
        "r5_resources": [r5_cs_path, r5_vs_path]
    });
    atomic_write(manifest_path, manifest.to_string().as_bytes());
}

type HttpResponse = (u16, Vec<(String, String)>, Vec<u8>);

fn raw_http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<HttpResponse, String> {
    try_raw_request_parsed(addr, method, path, headers, body, Duration::from_secs(15))
}

fn parse_response(
    release: Release,
    expect_xml: bool,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
    context: &str,
) -> Result<Value, String> {
    if status == 500 || status >= 500 {
        return Err(format!(
            "{context}: unexpected HTTP {status}: {}",
            String::from_utf8_lossy(body)
        ));
    }
    if status != 200 {
        return Err(format!(
            "{context}: expected HTTP 200, got {status}: {}",
            String::from_utf8_lossy(body)
        ));
    }
    let ct = header_val(headers, "content-type");
    if expect_xml {
        if !ct.contains("xml") {
            return Err(format!("{context}: expected XML Content-Type, got {ct:?}"));
        }
        let xml_str =
            std::str::from_utf8(body).map_err(|e| format!("{context}: invalid UTF-8 XML: {e}"))?;
        from_xml(xml_str, release)
            .map_err(|e| format!("{context}: invalid XML response ({e}): {xml_str}"))
    } else {
        if !ct.contains("json") {
            return Err(format!("{context}: expected JSON Content-Type, got {ct:?}"));
        }
        serde_json::from_slice(body).map_err(|e| {
            format!(
                "{context}: invalid JSON response ({e}): {}",
                String::from_utf8_lossy(body)
            )
        })
    }
}

fn release_prefix(release: Release) -> &'static str {
    match release {
        Release::R3 => "/r3",
        Release::R4 => "/r4",
        Release::R5 => "/r5",
        Release::R6 => "/r6",
    }
}

fn run_worker_iteration(addr: SocketAddr, worker_id: usize, iter: usize) -> Result<(), String> {
    let releases = [Release::R3, Release::R4, Release::R5];
    let release = releases[(worker_id + iter) % releases.len()];
    let prefix = release_prefix(release);
    let use_xml = (worker_id + iter) % 2 == 1;
    let accept = if use_xml {
        "application/fhir+xml"
    } else {
        "application/fhir+json"
    };
    let content_type = if use_xml {
        "application/fhir+xml"
    } else {
        "application/fhir+json"
    };

    match (worker_id + iter) % 7 {
        // 0: GET /metadata & /metadata?mode=terminology
        0 => {
            let path = if iter.is_multiple_of(2) {
                format!("{prefix}/metadata")
            } else {
                format!("{prefix}/metadata?mode=terminology")
            };
            let (st, hdrs, body) =
                raw_http_request(addr, "GET", &path, &[("Accept", accept)], b"")?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            let want_rt = if iter.is_multiple_of(2) {
                "CapabilityStatement"
            } else if release == Release::R3 {
                "Parameters"
            } else {
                "TerminologyCapabilities"
            };
            if val["resourceType"] != want_rt {
                return Err(format!(
                    "{path}: expected {want_rt}, got {}",
                    val["resourceType"]
                ));
            }
        }
        // 1: POST $expand (JSON or XML)
        1 => {
            let params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": "http://example.org/vs/sighup"},
                    {"name": "includeDesignations", "valueBoolean": true}
                ]
            });
            let payload = if use_xml {
                to_xml(&params, release)
                    .map_err(|e| format!("to_xml expand: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&params).unwrap()
            };
            let path = format!("{prefix}/ValueSet/$expand");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &payload,
            )?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            if val["resourceType"] != "ValueSet" {
                return Err(format!(
                    "{path}: expected ValueSet, got {}",
                    val["resourceType"]
                ));
            }
            let total = val["expansion"]["total"].as_u64().unwrap_or(0);
            if total < 3 {
                return Err(format!("{path}: expected >=3 expanded codes, got {total}"));
            }
        }
        // 2: POST $validate-code (JSON or XML)
        2 => {
            let params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": "http://example.org/cs/sighup"},
                    {"name": "code", "valueCode": "alpha"},
                    {"name": "display", "valueString": "Alpha"}
                ]
            });
            let payload = if use_xml {
                to_xml(&params, release)
                    .map_err(|e| format!("to_xml validate-code: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&params).unwrap()
            };
            let path = format!("{prefix}/CodeSystem/$validate-code");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &payload,
            )?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            if find_param(&val, "result").and_then(|p| p["valueBoolean"].as_bool()) != Some(true) {
                return Err(format!("{path}: expected result=true, got {val}"));
            }
        }
        // 3: POST $lookup (JSON or XML)
        3 => {
            let params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "system", "valueUri": "http://example.org/cs/sighup"},
                    {"name": "code", "valueCode": "beta"}
                ]
            });
            let payload = if use_xml {
                to_xml(&params, release)
                    .map_err(|e| format!("to_xml lookup: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&params).unwrap()
            };
            let path = format!("{prefix}/CodeSystem/$lookup");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &payload,
            )?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            if find_param(&val, "display").and_then(|p| p["valueString"].as_str()) != Some("Beta") {
                return Err(format!("{path}: expected display=Beta, got {val}"));
            }
        }
        // 4: tx-resource inline upload ($expand in JSON or XML)
        4 => {
            let inline_cs_url = format!("http://example.org/cs/inline-{worker_id}-{iter}");
            let inline_vs_url = format!("http://example.org/vs/inline-{worker_id}-{iter}");
            let params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": inline_vs_url},
                    {
                        "name": "tx-resource",
                        "resource": {
                            "resourceType": "CodeSystem",
                            "url": inline_cs_url,
                            "version": "1.0",
                            "status": "active",
                            "content": "complete",
                            "concept": [
                                {"code": "inline-a", "display": "Inline A"},
                                {"code": "inline-b", "display": "Inline B"}
                            ]
                        }
                    },
                    {
                        "name": "valueSet",
                        "resource": {
                            "resourceType": "ValueSet",
                            "url": inline_vs_url,
                            "status": "active",
                            "compose": {
                                "include": [{"system": inline_cs_url}]
                            }
                        }
                    }
                ]
            });
            let payload = if use_xml {
                to_xml(&params, release)
                    .map_err(|e| format!("to_xml tx-resource: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&params).unwrap()
            };
            let path = format!("{prefix}/ValueSet/$expand");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &payload,
            )?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            if val["expansion"]["total"].as_u64() != Some(2) {
                return Err(format!("{path} tx-resource: expected total=2, got {val}"));
            }
        }
        // 5: Stateful $closure session (init + add concepts + dispose)
        5 => {
            let table = format!("sighup-closure-w{worker_id}-{iter}");
            let init_params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "name", "valueString": table}
                ]
            });
            let init_body = if use_xml {
                to_xml(&init_params, release)
                    .map_err(|e| format!("to_xml closure init: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&init_params).unwrap()
            };
            let path = format!("{prefix}/$closure");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &init_body,
            )?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            if val["resourceType"] != "ConceptMap" {
                return Err(format!(
                    "{path} init: expected ConceptMap, got {}",
                    val["resourceType"]
                ));
            }

            let add_params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "name", "valueString": table},
                    {"name": "concept", "valueCoding": {"system": "http://example.org/cs/sighup", "code": "root"}},
                    {"name": "concept", "valueCoding": {"system": "http://example.org/cs/sighup", "code": "alpha"}}
                ]
            });
            let add_body = if use_xml {
                to_xml(&add_params, release)
                    .map_err(|e| format!("to_xml closure add: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&add_params).unwrap()
            };
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &add_body,
            )?;
            let val = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
            if val["resourceType"] != "ConceptMap" {
                return Err(format!(
                    "{path} add: expected ConceptMap, got {}",
                    val["resourceType"]
                ));
            }

            let dispose_params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "name", "valueString": table},
                    {"name": "dispose", "valueBoolean": true}
                ]
            });
            let dispose_body = if use_xml {
                to_xml(&dispose_params, release)
                    .map_err(|e| format!("to_xml closure dispose: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&dispose_params).unwrap()
            };
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &dispose_body,
            )?;
            let _ = parse_response(release, use_xml, st, &hdrs, &body, &path)?;
        }
        // 6: Stateful $cache-control session (start with tx-resource -> validate -> check -> end)
        _ => {
            let cs_url = format!("http://example.org/cs/cached-{worker_id}-{iter}");
            let start_params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {
                        "name": "tx-resource",
                        "resource": {
                            "resourceType": "CodeSystem",
                            "url": cs_url,
                            "version": "1.0",
                            "status": "active",
                            "content": "complete",
                            "concept": [{"code": "cached-code", "display": "Cached Display"}]
                        }
                    }
                ]
            });
            let start_body = if use_xml {
                to_xml(&start_params, release)
                    .map_err(|e| format!("to_xml cache start: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&start_params).unwrap()
            };
            let start_path = format!("{prefix}/$cache-control?mode=start");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &start_path,
                &[("Content-Type", content_type), ("Accept", accept)],
                &start_body,
            )?;
            let started = parse_response(release, use_xml, st, &hdrs, &body, &start_path)?;
            let cache_id = find_param(&started, "cache-id")
                .and_then(|p| p["valueId"].as_str())
                .ok_or_else(|| format!("{start_path}: missing cache-id in {started}"))?
                .to_owned();

            // Validate code using the cached CodeSystem via X-Cache-Id
            let vc_params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": cs_url},
                    {"name": "code", "valueCode": "cached-code"}
                ]
            });
            let vc_body = if use_xml {
                to_xml(&vc_params, release)
                    .map_err(|e| format!("to_xml cached validate: {e}"))?
                    .into_bytes()
            } else {
                serde_json::to_vec(&vc_params).unwrap()
            };
            let vc_path = format!("{prefix}/CodeSystem/$validate-code");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "POST",
                &vc_path,
                &[
                    ("Content-Type", content_type),
                    ("Accept", accept),
                    ("X-Cache-Id", &cache_id),
                ],
                &vc_body,
            )?;
            let vc = parse_response(release, use_xml, st, &hdrs, &body, &vc_path)?;
            if find_param(&vc, "result").and_then(|p| p["valueBoolean"].as_bool()) != Some(true) {
                return Err(format!("{vc_path} cached: expected result=true, got {vc}"));
            }

            // Check session
            let check_path = format!("{prefix}/$cache-control?mode=check");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "GET",
                &check_path,
                &[("Accept", accept), ("X-Cache-Id", &cache_id)],
                b"",
            )?;
            let chk = parse_response(release, use_xml, st, &hdrs, &body, &check_path)?;
            if find_param(&chk, "valid").and_then(|p| p["valueBoolean"].as_bool()) != Some(true) {
                return Err(format!("{check_path}: expected valid=true, got {chk}"));
            }

            // End session
            let end_path = format!("{prefix}/$cache-control?mode=end");
            let (st, hdrs, body) = raw_http_request(
                addr,
                "GET",
                &end_path,
                &[("Accept", accept), ("X-Cache-Id", &cache_id)],
                b"",
            )?;
            let _ = parse_response(release, use_xml, st, &hdrs, &body, &end_path)?;
        }
    }
    Ok(())
}

fn assert_code_and_version_on_all_releases(
    addr: SocketAddr,
    expected_version: &str,
    expected_code: &str,
    expected_display: &str,
) {
    for release in [Release::R3, Release::R4, Release::R5] {
        let prefix = release_prefix(release);
        // Verify JSON $lookup sees the new code & version
        let lookup_path = format!(
            "{prefix}/CodeSystem/$lookup?system=http://example.org/cs/sighup&code={expected_code}"
        );
        let (st, hdrs, body) = raw_http_request(
            addr,
            "GET",
            &lookup_path,
            &[("Accept", "application/fhir+json")],
            b"",
        )
        .expect("post-reload lookup");
        let val = parse_response(release, false, st, &hdrs, &body, &lookup_path)
            .expect("valid post-reload lookup");
        assert_eq!(
            find_param(&val, "display").and_then(|p| p["valueString"].as_str()),
            Some(expected_display),
            "{release:?} lookup display mismatch: {val}"
        );
        assert_eq!(
            find_param(&val, "version").and_then(|p| p["valueString"].as_str()),
            Some(expected_version),
            "{release:?} lookup version mismatch: {val}"
        );

        // Verify XML metadata?mode=terminology also flipped atomically
        let tc_path = format!("{prefix}/metadata?mode=terminology");
        let (st, hdrs, body) = raw_http_request(
            addr,
            "GET",
            &tc_path,
            &[("Accept", "application/fhir+xml")],
            b"",
        )
        .expect("post-reload terminology capabilities");
        let tc = parse_response(release, true, st, &hdrs, &body, &tc_path)
            .expect("valid XML terminology capabilities");
        if release == Release::R3 {
            assert_eq!(tc["resourceType"], "Parameters");
            let has_sys = tc["parameter"]
                .as_array()
                .expect("R3 Parameters array")
                .iter()
                .any(|p| p["name"] == "system" && p["valueUri"] == "http://example.org/cs/sighup");
            assert!(
                has_sys,
                "R3 terminology metadata missing sighup CodeSystem: {tc}"
            );
        } else {
            let cs_entry = tc["codeSystem"]
                .as_array()
                .expect("codeSystem array")
                .iter()
                .find(|cs| cs["uri"] == "http://example.org/cs/sighup")
                .expect("sighup CodeSystem in TerminologyCapabilities");
            assert_eq!(
                cs_entry["version"][0]["code"], expected_version,
                "{release:?} TerminologyCapabilities version mismatch"
            );
        }
    }
}

#[test]
fn sighup_hot_reload_under_16_worker_mixed_xml_json_r3_r4_r5_stress() {
    let mut server = ReloadServer::start("1.0", &[("alpha", "Alpha"), ("beta", "Beta")]);
    assert_code_and_version_on_all_releases(server.addr, "1.0", "alpha", "Alpha");

    // Start a long-lived $cache-control session BEFORE any SIGHUP to prove sessions survive reload.
    let persistent_cs_url = "http://example.org/cs/survives-sighup";
    let start_body = serde_json::to_vec(&json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": persistent_cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "survive", "display": "Survives SIGHUP"}]
            }
        }]
    }))
    .unwrap();
    let (st, hdrs, body) = raw_http_request(
        server.addr,
        "POST",
        "/r4/$cache-control?mode=start",
        &[
            ("Content-Type", "application/fhir+json"),
            ("Accept", "application/fhir+json"),
        ],
        &start_body,
    )
    .expect("start persistent session");
    let started = parse_response(Release::R4, false, st, &hdrs, &body, "persistent start")
        .expect("parse persistent start");
    let persistent_cache_id = find_param(&started, "cache-id")
        .and_then(|p| p["valueId"].as_str())
        .expect("persistent cache-id")
        .to_owned();

    let stop = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicUsize::new(0));
    let errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let mut handles = Vec::new();
    for worker_id in 0..16 {
        let addr = server.addr;
        let stop = Arc::clone(&stop);
        let completed = Arc::clone(&completed);
        let errors = Arc::clone(&errors);
        handles.push(std::thread::spawn(move || {
            let mut iter = 0usize;
            while !stop.load(Ordering::Relaxed) {
                match run_worker_iteration(addr, worker_id, iter) {
                    Ok(()) => {
                        completed.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) => {
                        let mut guard = errors.lock().unwrap_or_else(|x| x.into_inner());
                        if guard.len() < 32 {
                            guard.push(format!("worker {worker_id} iter {iter}: {e}"));
                        }
                    }
                }
                iter += 1;
            }
        }));
    }

    // Let workers build steady load on v1.0.
    let wait_requests = |delta: usize| {
        let target = completed.load(Ordering::Relaxed) + delta;
        let deadline = Instant::now() + Duration::from_secs(15);
        while completed.load(Ordering::Relaxed) < target && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_requests(120);

    // Reload #1: v1.0 -> v2.0 (adds gamma)
    let ok_before = server.stderr_count("Reload complete in ");
    write_catalog_generation(
        server.dir.path(),
        &server.manifest_path,
        "2.0",
        &[("alpha", "Alpha"), ("beta", "Beta"), ("gamma", "Gamma")],
    );
    server.send_sighup();
    server.wait_for_stderr_count(
        "Reload complete in ",
        ok_before + 1,
        Duration::from_secs(15),
    );
    assert_code_and_version_on_all_releases(server.addr, "2.0", "gamma", "Gamma");
    wait_requests(100);

    // Reload #2 & #3: back-to-back SIGHUPs updating to v3.0 (adds delta)
    let ok_before = server.stderr_count("Reload complete in ");
    write_catalog_generation(
        server.dir.path(),
        &server.manifest_path,
        "3.0",
        &[
            ("alpha", "Alpha"),
            ("beta", "Beta"),
            ("gamma", "Gamma"),
            ("delta", "Delta"),
        ],
    );
    server.send_sighup();
    // Fire a second SIGHUP immediately (coalesced or queued while reload is running)
    server.send_sighup();
    server.wait_for_stderr_count(
        "Reload complete in ",
        ok_before + 1,
        Duration::from_secs(15),
    );
    // Give any coalesced follow-up reload a brief moment to settle
    std::thread::sleep(Duration::from_millis(150));
    assert_code_and_version_on_all_releases(server.addr, "3.0", "delta", "Delta");
    wait_requests(100);

    // Reload #4: deliberately broken manifest -> must NOT crash, must keep serving v3.0!
    let fail_before = server.stderr_count("Reload failed (keeping active catalogs)");
    atomic_write(&server.manifest_path, b"{ this is not valid JSON !!!");
    server.send_sighup();
    server.wait_for_stderr_count(
        "Reload failed (keeping active catalogs)",
        fail_before + 1,
        Duration::from_secs(15),
    );
    // Workers keep hammering while broken manifest is on disk; v3.0 must stay active.
    wait_requests(120);
    assert_code_and_version_on_all_releases(server.addr, "3.0", "delta", "Delta");

    // Reload #4b: valid manifest referencing a corrupt resource JSON -> must also keep v3.0!
    let fail_before = server.stderr_count("Reload failed (keeping active catalogs)");
    let broken_res = server.dir.path().join("broken-cs.json");
    atomic_write(&broken_res, b"{\"resourceType\":\"CodeSystem\", broken");
    let broken_manifest = json!({
        "listen": "127.0.0.1:0",
        "session_db": "sessions.sqlite",
        "workers": 8,
        "closure": { "enabled": true },
        "resources": [broken_res]
    });
    atomic_write(
        &server.manifest_path,
        broken_manifest.to_string().as_bytes(),
    );
    server.send_sighup();
    server.wait_for_stderr_count(
        "Reload failed (keeping active catalogs)",
        fail_before + 1,
        Duration::from_secs(15),
    );
    wait_requests(80);
    assert_code_and_version_on_all_releases(server.addr, "3.0", "delta", "Delta");

    // Reload #5: recover from broken manifest -> v4.0 (adds epsilon)
    let ok_before = server.stderr_count("Reload complete in ");
    write_catalog_generation(
        server.dir.path(),
        &server.manifest_path,
        "4.0",
        &[
            ("alpha", "Alpha"),
            ("beta", "Beta"),
            ("gamma", "Gamma"),
            ("delta", "Delta"),
            ("epsilon", "Epsilon"),
        ],
    );
    server.send_sighup();
    server.wait_for_stderr_count(
        "Reload complete in ",
        ok_before + 1,
        Duration::from_secs(15),
    );
    assert_code_and_version_on_all_releases(server.addr, "4.0", "epsilon", "Epsilon");
    wait_requests(100);

    // Stop workers and join all 16 threads cleanly.
    stop.store(true, Ordering::Relaxed);
    for h in handles {
        h.join().expect("worker thread panicked");
    }

    let total_reqs = completed.load(Ordering::Relaxed);
    let recorded_errors = errors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        recorded_errors.is_empty(),
        "encountered {} request errors during SIGHUP stress (total ok={total_reqs}):\n{}\nserver stderr:\n{}",
        recorded_errors.len(),
        recorded_errors.join("\n"),
        server.stderr_dump()
    );
    assert!(
        total_reqs >= 500,
        "expected >=500 concurrent requests across reloads, got {total_reqs}"
    );

    // Verify the persistent $cache-control session survived all 5 SIGHUPs intact.
    let (st, hdrs, body) = raw_http_request(
        server.addr,
        "GET",
        &format!("/r4/CodeSystem/$validate-code?url={persistent_cs_url}&code=survive"),
        &[
            ("Accept", "application/fhir+json"),
            ("X-Cache-Id", &persistent_cache_id),
        ],
        b"",
    )
    .expect("post-sighup cached validate-code");
    let vc = parse_response(
        Release::R4,
        false,
        st,
        &hdrs,
        &body,
        "post-sighup cached vc",
    )
    .expect("parse post-sighup cached vc");
    assert_eq!(
        find_param(&vc, "result").and_then(|p| p["valueBoolean"].as_bool()),
        Some(true),
        "persistent cache session did not survive SIGHUP: {vc}"
    );

    // Graceful shutdown via SIGTERM
    server.send_sigterm();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut exited = false;
    while Instant::now() < deadline {
        if let Some(status) = server.inner.try_wait().expect("try_wait") {
            assert!(
                status.success(),
                "server exited with non-zero status: {status}"
            );
            exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(exited, "server did not shut down cleanly on SIGTERM");
}
