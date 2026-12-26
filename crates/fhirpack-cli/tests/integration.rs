//! Integration tests for `fhirpack-cli`:
//! - Rollback watermark & fork rejection
//! - Strict offline enforcement (missing artifacts fail closed, zero network)
//! - Multi-worker HTTP `serve` (`GET /health`, `POST /$validate` JSON/XML/Parameters,
//!   route-type mismatch 400, language switch, `GET /r4/metadata`, `POST /r4/CodeSystem/$lookup`,
//!   `POST /tx/CodeSystem/$validate-code`, concurrent requests across 2 workers, clean shutdown)

use fhir_engine::native::{
    ClockPolicy, ComposeRequest, EditionSelection, verify_registry_head, verify_registry_snapshot,
};
use fhir_project::{store::PackStore, targets, transport::SqzTransport};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, sync::Arc};

fn local_catalog_dir() -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cli/.sqz-v2");
    if p.join("releases/v1/registry.json").is_file() {
        Some(p)
    } else {
        None
    }
}

#[test]
fn sequence_watermark_rejects_rollback_and_fork() {
    let dir = tempfile::tempdir().unwrap();
    let store = PackStore::resolve(Some(dir.path())).unwrap();
    assert_eq!(store.current_min_sequence("dom1", "stable", "sqz-2"), 0);
    store
        .check_and_record_sequence("dom1", "stable", "sqz-2", 5, "aaa", true)
        .unwrap();
    assert_eq!(store.current_min_sequence("dom1", "stable", "sqz-2"), 5);
    // Same sequence + same head hash is idempotent
    store
        .check_and_record_sequence("dom1", "stable", "sqz-2", 5, "aaa", true)
        .unwrap();
    // Equal sequence + conflicting hash is a fork
    assert!(
        store
            .check_and_record_sequence("dom1", "stable", "sqz-2", 5, "bbb", true)
            .unwrap_err()
            .contains("REGISTRY_FORK")
    );
    // Lower sequence is a rollback
    assert!(
        store
            .check_and_record_sequence("dom1", "stable", "sqz-2", 4, "ccc", true)
            .unwrap_err()
            .contains("REGISTRY_ROLLBACK")
    );
    // Advancing sequence succeeds
    store
        .check_and_record_sequence("dom1", "stable", "sqz-2", 6, "ddd", true)
        .unwrap();
    assert_eq!(store.current_min_sequence("dom1", "stable", "sqz-2"), 6);
    // Different trust epoch is isolated
    store
        .check_and_record_sequence("dom1", "stable", "sqz-3", 1, "eee", true)
        .unwrap();
}

#[test]
fn offline_missing_registry_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = PackStore::resolve(Some(dir.path())).unwrap();
    let tr = SqzTransport::offline(store);
    let err = fhir_project::registry::load_verified_registry(
        &tr,
        fhir_project::trust::DEFAULT_TRUST_STORE_BYTES.to_vec(),
        None,
        false,
    )
    .err()
    .expect("must fail closed offline without local registry");
    assert!(
        err.contains("OFFLINE_REGISTRY_MISSING"),
        "unexpected: {err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_worker_http_validate_and_tx() {
    let Some(cat) = local_catalog_dir() else {
        eprintln!("skipping: local catalog cli/.sqz-v2 absent");
        return;
    };
    let trust = fs::read(cat.join("releases/v1/trust.json")).unwrap();
    let head_bytes = fs::read(cat.join("releases/v1/registry.json")).unwrap();
    let head_unverified = pack_trust::verify_registry_head_bytes(
        &head_bytes,
        &serde_json::from_slice(&trust).unwrap(),
        &pack_trust::RegistryHeadVerifyOptions {
            expected_channel: Some("stable".into()),
            min_sequence: None,
            now_epoch: None,
            check_engine_sha: true,
        },
    )
    .unwrap();
    let vh =
        verify_registry_head(&head_bytes, &trust, "stable", 0, head_unverified.issued_at).unwrap();
    let snap_sha = &vh.payload().snapshot_sha;
    let snap_bytes = fs::read(cat.join(format!("registry/{snap_sha}.json"))).unwrap();
    let sig_bytes = fs::read(cat.join(format!("registry/{snap_sha}.json.sig"))).unwrap();
    let reg = Arc::new(verify_registry_snapshot(&vh, &snap_bytes, &sig_bytes).unwrap());

    // Target resolution parity check on real snapshot
    let spec = targets::resolve_compose_spec(
        reg.snapshot(),
        "hl7.fhir.r4.core#4.0.1",
        Some("R4"),
        Some("loinc"),
        "en-US",
        1_750_000_000,
        false,
    )
    .unwrap();
    assert_eq!(spec.request.roots, vec!["hl7.fhir.r4.core#4.0.1"]);
    assert_eq!(spec.request.editions.mode, "explicit");
    assert_eq!(spec.request.editions.r#use, vec!["loinc"]);

    let store = PackStore::resolve(Some(&cat)).unwrap();
    let tr = Arc::new(SqzTransport::offline(store));
    let req = ComposeRequest {
        roots: vec!["hl7.fhir.r4.core#4.0.1".into()],
        release: "R4".into(),
        editions: EditionSelection {
            mode: "explicit".into(),
            r#use: vec!["loinc".into()],
        },
        language: "en-US".into(),
        clock: ClockPolicy::Fixed {
            epoch: 1_750_000_000,
        },
        allow_ci: false,
    };

    let tmp = tempfile::tempdir().unwrap();
    let mut store = tr.store().clone();
    store.root = tmp.path().into();
    std::os::unix::fs::symlink(
        cat.join("sqz").canonicalize().unwrap(),
        store.root.join("sqz"),
    )
    .unwrap();
    let generation =
        fhir_project::ephemeral(&reg, Arc::new(SqzTransport::offline(store)), req).unwrap();
    let mut settings = fhirsmith_next::manifest::Manifest::default();
    settings.workers = 2;
    settings.queue = 16;
    let (app, _, reload) = fhirpack_cli::router(generation.clone(), &settings).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let base = format!("http://{addr}");

    // 1. GET /health
    let health: Value = tokio::task::spawn_blocking({
        let base = base.clone();
        move || {
            let r = ureq::get(&format!("{base}/health")).call().unwrap();
            assert_eq!(r.status().as_u16(), 200);
            serde_json::from_str(&r.into_body().read_to_string().unwrap()).unwrap()
        }
    })
    .await
    .unwrap();
    assert_eq!(health["ok"], true);
    assert_eq!(health["workers"], 2);
    assert_eq!(health["offline"], true);

    // 2. Concurrent POST /$validate (JSON + XML + Parameters) across 2 workers
    let mut futs = Vec::new();
    for i in 0..4 {
        let base = base.clone();
        futs.push(tokio::task::spawn_blocking(move || {
            let body = if i % 2 == 0 {
                r#"{"resourceType":"Patient","id":"p1","active":true}"#.to_string()
            } else {
                r#"<Patient xmlns="http://hl7.org/fhir"><id value="p1"/><active value="true"/></Patient>"#.to_string()
            };
            let url = format!("{base}/Patient/$validate");
            let r = ureq::post(&url)
                .header("Content-Type", "application/fhir+json")
                .send(body)
                .unwrap();
            assert_eq!(r.status().as_u16(), 200);
            assert_eq!(
                r.headers().get("x-fhir-valid").unwrap().to_str().unwrap(),
                "true"
            );
            assert_eq!(
                r.headers().get("x-fhir-complete").unwrap().to_str().unwrap(),
                "true"
            );
            let oo: Value =
                serde_json::from_str(&r.into_body().read_to_string().unwrap()).unwrap();
            assert_eq!(oo["resourceType"], "OperationOutcome");
        }));
    }
    for f in futs {
        f.await.unwrap();
    }

    // 3. Route type mismatch returns 400
    tokio::task::spawn_blocking({
        let base = base.clone();
        move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let r = agent
                .post(&format!("{base}/Observation/$validate"))
                .send(r#"{"resourceType":"Patient","id":"p1"}"#)
                .unwrap();
            assert_eq!(r.status().as_u16(), 400);
        }
    })
    .await
    .unwrap();

    // 4. Parameters input + language switch
    tokio::task::spawn_blocking({
        let base = base.clone();
        move || {
            let params = json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "resource", "resource": {"resourceType": "Patient", "id": "p2", "active": true}},
                    {"name": "language", "valueCode": "de"}
                ]
            });
            let r = ureq::post(&format!("{base}/$validate"))
                .send(params.to_string())
                .unwrap();
            assert_eq!(r.status().as_u16(), 200);
            assert_eq!(
                r.headers().get("x-fhir-valid").unwrap().to_str().unwrap(),
                "true"
            );
        }
    })
    .await
    .unwrap();

    // 5. TX endpoints: GET /r4/metadata + POST /r4/CodeSystem/$lookup + POST /tx/CodeSystem/$validate-code
    tokio::task::spawn_blocking({
        let base = base.clone();
        move || {
            let meta: Value = serde_json::from_str(
                &ureq::get(&format!("{base}/r4/metadata"))
                    .call()
                    .unwrap()
                    .into_body()
                    .read_to_string()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(meta["resourceType"], "CapabilityStatement");
            assert_eq!(meta["fhirVersion"], "4.0.1");

            let lookup: Value = serde_json::from_str(
                &ureq::post(&format!("{base}/r4/CodeSystem/$lookup"))
                    .header("Content-Type", "application/fhir+json")
                    .send(
                        json!({
                            "resourceType": "Parameters",
                            "parameter": [
                                {"name": "system", "valueUri": "http://loinc.org"},
                                {"name": "code", "valueCode": "718-7"}
                            ]
                        })
                        .to_string(),
                    )
                    .unwrap()
                    .into_body()
                    .read_to_string()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(lookup["resourceType"], "Parameters");
            assert!(
                lookup["parameter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == "display")
            );

            let vc: Value = serde_json::from_str(
                &ureq::post(&format!("{base}/tx/CodeSystem/$validate-code"))
                    .header("Content-Type", "application/fhir+json")
                    .send(
                        json!({
                            "resourceType": "Parameters",
                            "parameter": [
                                {"name": "url", "valueUri": "http://loinc.org"},
                                {"name": "code", "valueCode": "718-7"}
                            ]
                        })
                        .to_string(),
                    )
                    .unwrap()
                    .into_body()
                    .read_to_string()
                    .unwrap(),
            )
            .unwrap();
            assert!(
                vc["parameter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
            );
        }
    })
    .await
    .unwrap();

    // A new factory invalidates both language caches even when the signed bytes are unchanged.
    reload
        .swap_project(Arc::new(fhirpack_cli::Service {
            generation: generation.clone(),
            workers: 2,
        }))
        .unwrap();
    server.abort();

    settings.workers = 1;
    let (app, _, _) = fhirpack_cli::router(generation.clone(), &settings).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let calls = tokio::task::spawn_blocking(move || {
        let client = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(30)))
            .build()
            .new_agent();
        for path in [
            "/$validate",
            "/r4/$validate?language=fr",
            "/r4/Patient/$validate?language=it",
            "/Patient/$validate?language=de",
        ] {
            let res = client
                .post(format!("{base}{path}"))
                .header("Content-Type", "application/fhir+json")
                .send(r#"{"resourceType":"Patient","gender":"male"}"#)
                .unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers()["x-fhir-valid"], "true");
            assert_eq!(res.headers()["x-fhir-complete"], "true");
        }
        let mut xml = client
            .post(format!("{base}/Patient/$validate"))
            .header("Accept", "application/fhir+xml")
            .header("Content-Type", "application/fhir+json")
            .send(r#"{"resourceType":"Patient","gender":"male"}"#)
            .unwrap();
        assert_eq!(xml.status(), 200);
        assert_eq!(xml.headers()["access-control-allow-origin"], "*");
        assert_eq!(xml.headers()["x-fhir-valid"], "true");
        assert!(
            xml.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("application/fhir+xml")
        );
        let text = xml.body_mut().read_to_string().unwrap();
        assert!(text.contains("<OperationOutcome"), "{text}");
        let res=client.post(format!("{base}/$validate?language=it")).send(r#"{"resourceType":"Parameters","parameter":[{"name":"resource","resource":{"resourceType":"Patient"}},{"name":"language","valueCode":"fr"}]}"#).unwrap();
        assert_eq!(res.status(), 400);
        assert_eq!(
            client
                .get(format!("{base}/r4b/metadata"))
                .call()
                .unwrap()
                .status(),
            404
        );
    });
    calls.await.unwrap();
    server.abort();
    // Missing evidence must stay local even while the workers share the same catalog.
    std::thread::scope(|scope| {
        for (system, code, covered) in [
            ("http://loinc.org", "718-7", true),
            ("http://snomed.info/sct", "138875005", false),
        ] {
            let generation = generation.clone();
            scope.spawn(move || {
                let worker = generation.worker("en");
                for _ in 0..3 {
                    let reply = worker
                        .validate_code(None, system, code, None, None)
                        .unwrap();
                    assert_eq!(reply["coverage"] != "Uncovered", covered, "{reply}");
                    assert_eq!(worker.coverage()["complete"], covered);
                }
            });
        }
    });
}

#[test]
fn validate_stderr_is_one_json_summary_even_with_an_edition() {
    let Some(cat) = local_catalog_dir() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("patient.json");
    fs::write(&file, r#"{"resourceType":"Patient","gender":"male"}"#).unwrap();
    for verbose in [false, true] {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_fhirpack"));
        cmd.args(["validate", "hl7.fhir.r4.core#4.0.1"])
            .arg(&file)
            .args(["--editions", "loinc", "--offline", "--cache"])
            .arg(&cat)
            .arg("--trust-store")
            .arg(cat.join("releases/v1/trust.json"));
        if verbose {
            cmd.arg("--verbose");
        }
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{stderr}");
        let summary: Value = serde_json::from_str(&stderr).expect(&stderr);
        let c = &summary["coverage"];
        assert!(
            c["runtimeGaps"].is_array() && c["staticGapCount"].is_u64(),
            "{stderr}"
        );
        assert_eq!(c.get("staticGaps").is_some(), verbose);
        if verbose {
            assert_eq!(
                c["staticGapCount"],
                c["staticGaps"].as_array().unwrap().len()
            );
        }
    }
}
