use super::*;
use serde_json::json;
use std::net::IpAddr;

#[test]
fn ssrf_blocks_private_loopback_cgnat_and_ipv6_mapped() {
    let blocked = [
        "127.0.0.1",
        "127.255.255.254",
        "10.0.0.1",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "100.127.255.254",
        "0.0.0.0",
        "224.0.0.1",
        "240.0.0.1",
        "198.18.0.1",
        "192.0.2.1",
        "::1",
        "::",
        "fe80::1",
        "fc00::1",
        "fd12:3456::1",
        "ff02::1",
        "2001:db8::1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:10.0.0.1",
        "::127.0.0.1",
        "64:ff9b::127.0.0.1",
    ];
    for raw in blocked {
        let ip: IpAddr = raw.parse().unwrap();
        assert!(is_non_public_ip(ip), "expected {raw} to be blocked");
    }
    let allowed = [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "2606:2800:220:1:248:1893:25c8:1946",
    ];
    for raw in allowed {
        let ip: IpAddr = raw.parse().unwrap();
        assert!(!is_non_public_ip(ip), "expected {raw} to be public");
    }
}

#[test]
fn auth_header_formatting_matches_upstream_js() {
    assert_eq!(
        format_auth_header("secret123").as_deref(),
        Some("Token secret123")
    );
    assert_eq!(
        format_auth_header("Token abc").as_deref(),
        Some("Token abc")
    );
    assert_eq!(
        format_auth_header("Bearer xyz").as_deref(),
        Some("Bearer xyz")
    );
    assert_eq!(format_auth_header("   "), None);
}

#[test]
fn org_only_and_public_access_gates_are_fail_closed() {
    assert!(is_ocl_org_repo_path("/orgs/CIEL/sources/CIEL/"));
    assert!(is_ocl_org_repo_path("/orgs/WHO/collections/ICD10/"));
    assert!(!is_ocl_org_repo_path("/users/alice/sources/test/"));
    assert!(!is_ocl_org_repo_path(
        "/orgs/CIEL/../users/alice/sources/x/"
    ));
    assert!(!is_ocl_org_repo_path(
        "https://evil.example/orgs/CIEL/sources/CIEL/"
    ));

    assert!(is_org_owned(
        &json!({"url": "/orgs/CIEL/sources/CIEL/", "owner_type": "Organization"})
    ));
    assert!(!is_org_owned(
        &json!({"url": "/users/bob/sources/s/", "owner_type": "Organization"})
    ));
    assert!(!is_org_owned(
        &json!({"url": "/orgs/CIEL/sources/CIEL/", "owner_type": "User"})
    ));

    assert!(is_public_access(Some("View")));
    assert!(is_public_access(Some("edit")));
    assert!(!is_public_access(Some("None")));
    assert!(!is_public_access(Some("")));
    assert!(!is_public_access(None));
}

#[test]
fn config_validation_rejects_bad_inputs() {
    let empty = Config::default();
    assert!(empty.validate().is_err());

    let disabled = Config {
        enabled: false,
        ..Config::default()
    };
    assert!(disabled.validate().is_ok());

    let embedded_creds = Config {
        base_url: Some("https://user:pass@api.openconceptlab.org".into()),
        ..Config::default()
    };
    assert!(embedded_creds.validate().is_err());

    let bad_scheme = Config {
        base_url: Some("file:///etc/passwd".into()),
        ..Config::default()
    };
    assert!(bad_scheme.validate().is_err());

    let ok = Config {
        base_url: Some("https://api.openconceptlab.org".into()),
        org: Some("CIEL".into()),
        ..Config::default()
    };
    assert!(ok.validate().is_ok());
}

#[test]
fn ttl_lru_evicts_oldest_and_expires() {
    let mut cache = ByteBoundedTtlLru::entry_bounded(2);
    cache.insert("a", 1, Duration::from_secs(60), 0);
    cache.insert("b", 2, Duration::from_secs(60), 0);
    // Touch "a" so "b" becomes LRU.
    assert_eq!(cache.get(&"a"), Some(&1));
    cache.insert("c", 3, Duration::from_secs(60), 0);
    assert_eq!(cache.get(&"b"), None);
    assert_eq!(cache.get(&"a"), Some(&1));
    assert_eq!(cache.get(&"c"), Some(&3));

    cache.insert("expired", 99, Duration::ZERO, 0);
    assert_eq!(cache.get(&"expired"), None);
}

#[test]
fn ocl_concept_mapping_preserves_designations_retired_and_extras() {
    let raw = json!({
        "id": "1001",
        "display_name": "Malaria",
        "description": "Plasmodium infection",
        "retired": true,
        "names": [
            {"locale": "en", "name": "Malaria"},
            {"locale": "fr", "name": "Paludisme"}
        ],
        "extras": {
            "map_type": "SAME-AS",
            "rank": 5,
            "verified": true
        }
    });
    let fhir = ocl_concept_to_fhir_concept(&raw).unwrap();
    assert_eq!(fhir["code"], "1001");
    assert_eq!(fhir["display"], "Malaria");
    assert_eq!(fhir["definition"], "Plasmodium infection");
    let des = fhir["designation"].as_array().unwrap();
    assert_eq!(des.len(), 2);
    assert_eq!(des[1]["language"], "fr");
    assert_eq!(des[1]["value"], "Paludisme");
    let props = fhir["property"].as_array().unwrap();
    assert!(
        props
            .iter()
            .any(|p| p["code"] == "inactive" && p["valueBoolean"] == true)
    );
    assert!(
        props
            .iter()
            .any(|p| p["code"] == "map_type" && p["valueString"] == "SAME-AS")
    );
    assert!(
        props
            .iter()
            .any(|p| p["code"] == "rank" && p["valueInteger"] == 5)
    );
    assert!(
        props
            .iter()
            .any(|p| p["code"] == "verified" && p["valueBoolean"] == true)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_dns_resolver_enforces_private_address_policy() {
    use reqwest::dns::{Name, Resolve};
    let strict = GuardedDnsResolver::new(false);

    // Direct localhost, *.localhost, and trailing-dot `localhost.` blocked before DNS lookup.
    for host in [
        "localhost",
        "LOCALHOST",
        "sub.localhost",
        "deep.SUB.LOCALHOST",
        "localhost.",
    ] {
        let name: Name = host.parse().unwrap();
        let err = match strict.resolve(name).await {
            Ok(_) => panic!("GuardedDnsResolver must reject '{host}'"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("localhost"),
            "unexpected error for '{host}': {err}"
        );
    }

    // Unresolvable RFC 2606 `.invalid` domain returns a DNS error.
    let invalid: Name = "nonexistent.invalid".parse().unwrap();
    assert!(
        strict.resolve(invalid).await.is_err(),
        "GuardedDnsResolver must fail on unresolvable host"
    );

    // With `allow_private_addresses = true`, `localhost` resolves to a loopback address.
    let permissive = GuardedDnsResolver::new(true);
    let name: Name = "localhost".parse().unwrap();
    let addrs: Vec<_> = permissive
        .resolve(name)
        .await
        .expect("permissive GuardedDnsResolver should resolve localhost")
        .collect();
    assert!(
        !addrs.is_empty(),
        "expected at least one address for localhost"
    );
    assert!(addrs.iter().all(|a| a.ip().is_loopback()));
}

#[test]
fn typed_cache_keys_prevent_pipe_collisions() {
    let e1 = ExpandKey {
        url: "http://example.org/vs|1.0".into(),
        version: None,
        filter: None,
        offset: None,
        count: None,
    };
    let e2 = ExpandKey {
        url: "http://example.org/vs".into(),
        version: Some("1.0".into()),
        filter: None,
        offset: None,
        count: None,
    };
    assert_ne!(e1, e2);

    let v1 = ValidateKey {
        server_idx: 0,
        system: "http://example.org/cs|1".into(),
        version: None,
        code: "a".into(),
        display: None,
    };
    let v2 = ValidateKey {
        server_idx: 0,
        system: "http://example.org/cs".into(),
        version: Some("1".into()),
        code: "a".into(),
        display: None,
    };
    assert_ne!(v1, v2);
}

#[test]
fn cold_cache_db_enforces_row_cap_and_prunes_expired() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("ocl-cold.sqlite");
    let db = ColdCacheDb::open_with_max_rows(&db_path, 3600, 3).unwrap();
    for i in 0..5 {
        let url = format!("http://example.org/cs/{i}");
        let val = json!({"resourceType": "CodeSystem", "url": url, "status": "active"});
        db.put("CodeSystem", &url, "1.0", &val);
    }
    let count: i64 = lock_unpoison(&db.conn)
        .query_row("SELECT COUNT(*) FROM ocl_resources", [], |r| r.get(0))
        .unwrap();
    assert!(
        count <= 3,
        "ColdCacheDb must enforce max_rows <= 3 (got {count})"
    );

    // Insert a stale row with fetched_at = 1 and verify next put() prunes it.
    lock_unpoison(&db.conn)
        .execute(
            "INSERT OR REPLACE INTO ocl_resources (kind, url, version, json, fetched_at) VALUES ('CodeSystem', 'http://example.org/stale', '1.0', '{\"resourceType\":\"CodeSystem\"}', 1)",
            [],
        )
        .unwrap();
    db.put(
        "CodeSystem",
        "http://example.org/fresh",
        "1.0",
        &json!({"resourceType": "CodeSystem", "url": "http://example.org/fresh"}),
    );
    assert!(
        db.get("CodeSystem", "http://example.org/stale", "1.0")
            .is_none()
    );
    let stale_exists: i64 = lock_unpoison(&db.conn)
        .query_row(
            "SELECT COUNT(*) FROM ocl_resources WHERE url = 'http://example.org/stale'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stale_exists, 0, "expired row must be pruned on put");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_truncated_code_system_falls_back_to_remote_not_complete() {
    use axum::{Router, http::StatusCode, routing::get};

    let app = Router::new()
        .route(
            "/orgs/CIEL/sources/",
            get(|| async {
                (
                    StatusCode::OK,
                    axum::Json(json!([{
                        "id": "CIEL",
                        "url": "/orgs/CIEL/sources/CIEL/",
                        "owner": "CIEL",
                        "owner_type": "Organization",
                        "public_access": "View",
                        "canonical_url": "http://ciel.test/cs",
                        "version": "1.0",
                        "concepts_url": "/orgs/CIEL/sources/CIEL/concepts/"
                    }])),
                )
            }),
        )
        .route(
            "/orgs/CIEL/sources/CIEL/concepts/",
            get(|| async {
                // Full page of 2 items with `page_size=2, max_pages=1` -> truncated!
                (
                    StatusCode::OK,
                    axum::Json(json!([
                        {"id": "1001", "display_name": "Alpha"},
                        {"id": "1002", "display_name": "Beta"}
                    ])),
                )
            }),
        )
        .route(
            "/orgs/CIEL/sources/CIEL/concepts/9999/",
            get(|| async {
                (
                    StatusCode::OK,
                    axum::Json(json!({
                        "id": "9999",
                        "display_name": "Remote Concept"
                    })),
                )
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempfile::tempdir().unwrap();
    let cold_path = dir.path().join("ocl-cold.sqlite");
    let cfg = Config {
        base_url: Some(format!("http://{addr}")),
        api_mode: ApiMode::Rest,
        orgs: vec!["CIEL".into()],
        allow_private_addresses: true,
        max_pages: 1,
        page_size: 2,
        cache_db: Some(cold_path.clone()),
        ..Config::default()
    };
    let provider = OclProvider::new(cfg).unwrap();
    let cs = provider
        .state
        .resolve_code_system("http://ciel.test/cs", Some("1.0"))
        .await
        .unwrap()
        .expect("source should resolve");

    match cs {
        OclCodeSystem::Remote { meta, handle } => {
            assert_ne!(
                meta.resource["content"].as_str(),
                Some("complete"),
                "truncated REST CodeSystem must NEVER be stamped content=complete"
            );
            assert_eq!(meta.resource["content"], "not-present");
            // Single-concept lookup via Remote handle works for codes beyond page 1.
            let fact = provider
                .state
                .lookup_remote_code(&handle, "9999")
                .await
                .unwrap()
                .expect("remote single-concept lookup should succeed");
            assert_eq!(fact.display.as_deref(), Some("Remote Concept"));
        }
        OclCodeSystem::Indexed(_) => {
            panic!("truncated REST CodeSystem must fall back to Remote, not Indexed");
        }
    }
    // Truncated CodeSystem must NOT be persisted in ColdCacheDb.
    let cold = ColdCacheDb::open(&cold_path, 3600).unwrap();
    assert!(
        cold.get("CodeSystem", "http://ciel.test/cs", "1.0")
            .is_none(),
        "truncated REST CodeSystem must not be persisted to ColdCacheDb"
    );

    srv_handle.abort();
}
