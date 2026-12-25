//! Deterministic coverage cold-spot hardening tests (Task 259 Wave 2 Track 3B).
//!
//! Targets the highest-risk 0%-covered and low-covered paths from
//! `docs/review/t259-coverage-gaps.md`:
//! 1. P0 #1 (`src/ocl.rs`): `check_ssrf_url`, `GuardedDnsResolver` (via `localhost`),
//!    redirect SSRF hops, plus OCL REST single-concept lookup (200/404/429),
//!    `resolve_rest_source_canonical`, `expansion_url`/`preferred_source` fallbacks,
//!    and `cached_code_systems()`.
//! 2. P0 #3 (`src/engine/expand/edition_run.rs:631-779`): single-edition `IdBits`
//!    pass-through import, union, listed+filter intersection, `ResolvedExt::Edition`
//!    intersection, nested import intersection, and exclude subtraction, cross-checked
//!    against `$validate-code` for every concept.
//! 3. P0 #4 (`src/ecosystem.rs:1769-1827`): non-loopback `http://` -> `https://`
//!    probe/fallback + `schemes` cache hit + `clear_caches()` reset.
//! 4. P1 #5 (`src/http/uploads.rs`): HTTP large-upload (>32 KiB) session dedup &
//!    placeholder parity with uncached requests.
//! 5. P1 #15 (`src/session.rs`): `max_tombstones` eviction (surviving tombstones and
//!    excess `to_expire` draining), duplicate-key `start()`, and sealed-session `merge`.
//! 6. P1 #16 (`src/engine/validate.rs:2603-2651`): recursive `compose.lockedDate`
//!    reporting across direct, nested `url|version`, `exclude`, and cyclic imports.
//! 7. P1 #17 (`src/engine/translate.rs:958-1009`): `sort_maps` topological ordering
//!    (newest date first, `unmapped.otherMap` precedence, and cyclic `otherMap` handling).
//! 8. P1 #10 (`src/xml.rs:2634-2676, 3336-3485`): generic / non-terminology resource
//!    XML <-> JSON codec (`Patient` inside `Parameters`, `contained`, `meta`, `text/div`,
//!    `extension`/`modifierExtension`, `value[x]` typing, repeated elements, error paths).

use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use fhirsmith_next::{
    Catalog,
    ecosystem::{Config as EcoConfig, EcosystemResolver},
    engine::{execute, execute_release},
    http,
    manifest::Manifest,
    ocl::{ApiMode, Config as OclConfig, OclProvider, check_ssrf_url},
    release::Release,
    session::{SessionError, SessionStore, Upload},
    xml::{from_xml, to_xml},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;
use url::Url;

fn p_str(name: &str, v: &str) -> Value {
    json!({"name": name, "valueString": v})
}
fn p_code(name: &str, v: &str) -> Value {
    json!({"name": name, "valueCode": v})
}
fn p_uri(name: &str, v: &str) -> Value {
    json!({"name": name, "valueUri": v})
}
fn p_res(name: &str, r: Value) -> Value {
    json!({"name": name, "resource": r})
}

use crate::common::fhir::{codes as expand_codes, param as param_val};

// ============================================================================
// 1. P0 #1: OCL SSRF guard (`check_ssrf_url`, `GuardedDnsResolver`, redirects)
//    + OCL REST cold spots (single-concept lookup, 404/429, canonical resolve,
//      expansion_url / preferred_source fallback, `cached_code_systems`)
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ocl_check_ssrf_url_blocks_private_rfc6890_localhost_and_bad_schemes() {
    let blocked_strict = [
        // IPv4 RFC 6890 / private / loopback / CGNAT / link-local / doc / benchmark / mcast
        "http://127.0.0.1/",
        "http://127.255.255.254:8080/x",
        "http://10.0.0.1/internal",
        "http://172.16.0.1/internal",
        "http://172.31.255.254/internal",
        "http://192.168.1.1/admin",
        "http://169.254.169.254/latest/meta-data/",
        "http://100.64.0.1/cgnat",
        "http://100.127.255.254/cgnat",
        "http://0.0.0.0/",
        "http://192.0.2.1/doc",
        "http://198.18.0.1/bench",
        "http://224.0.0.1/mcast",
        "http://240.0.0.1/reserved",
        // IPv6 loopback / unspecified / ULA / link-local / mcast / doc / Teredo / mapped / NAT64
        "http://[::1]/",
        "http://[::]/",
        "http://[fe80::1]/",
        "http://[fc00::1]/",
        "http://[fd12:3456::1]/",
        "http://[ff02::1]/",
        "http://[2001:db8::1]/",
        "http://[2001::1]/",
        "http://[::ffff:127.0.0.1]/",
        "http://[::ffff:10.0.0.1]/",
        "http://[::ffff:169.254.169.254]/",
        "http://[::127.0.0.1]/",
        "http://[64:ff9b::127.0.0.1]/",
        // Hostnames: localhost, *.localhost, uppercase, trailing dot, unresolvable .invalid
        "http://localhost/orgs/CIEL/",
        "https://LOCALHOST:8443/orgs/CIEL/",
        "http://sub.localhost/orgs/CIEL/",
        "https://deep.SUB.LOCALHOST/orgs/CIEL/",
        "http://localhost./orgs/CIEL/",
        "https://nonexistent.invalid/orgs/CIEL/",
    ];
    for raw in blocked_strict {
        let url = Url::parse(raw).unwrap();
        let err = check_ssrf_url(&url, false)
            .await
            .expect_err(&format!("strict SSRF check MUST reject {raw}"));
        assert!(
            !err.is_empty(),
            "SSRF error message for {raw} should be non-empty"
        );
    }

    // Public IPv4 and IPv6 literals are allowed under strict policy.
    for raw in [
        "http://8.8.8.8/",
        "https://1.1.1.1/orgs/CIEL/",
        "https://[2606:2800:220:1:248:1893:25c8:1946]/",
    ] {
        let url = Url::parse(raw).unwrap();
        check_ssrf_url(&url, false)
            .await
            .unwrap_or_else(|e| panic!("expected public IP {raw} to be allowed, got: {e}"));
    }

    // Non-HTTP(S) schemes are blocked EVEN when `allow_private_addresses = true`.
    for raw in [
        "file:///etc/passwd",
        "ftp://8.8.8.8/resource",
        "gopher://127.0.0.1:6379/_INFO",
    ] {
        let url = Url::parse(raw).unwrap();
        for allow_private in [false, true] {
            let err = check_ssrf_url(&url, allow_private)
                .await
                .expect_err(&format!(
                    "bad scheme {raw} must be blocked (allow_private={allow_private})"
                ));
            assert!(err.contains("unsupported URL scheme"), "got: {err}");
        }
    }

    // With `allow_private_addresses = true`, private IP literals and localhost are allowed.
    for raw in [
        "http://127.0.0.1:8080/api",
        "http://localhost:8080/api",
        "http://[::ffff:127.0.0.1]:8080/api",
    ] {
        let url = Url::parse(raw).unwrap();
        check_ssrf_url(&url, true)
            .await
            .unwrap_or_else(|e| panic!("expected {raw} allowed with allow_private=true, got: {e}"));
    }
}

#[derive(Default)]
struct OclRestMockState {
    hits: AtomicUsize,
    concept_hits: AtomicUsize,
    source_meta_hits: AtomicUsize,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ocl_provider_localhost_dns_redirects_and_rest_coldspots() {
    let state = Arc::new(OclRestMockState::default());

    let app = Router::new()
        // Redirect traps
        .route(
            "/redirect-file/orgs/ORG/sources/",
            get(|| async {
                let mut h = HeaderMap::new();
                h.insert(header::LOCATION, "file:///etc/passwd".parse().unwrap());
                (StatusCode::FOUND, h, "")
            }),
        )
        .route(
            "/redirect-loop/orgs/ORG/sources/",
            get(|| async {
                let mut h = HeaderMap::new();
                h.insert(
                    header::LOCATION,
                    "/redirect-loop/orgs/ORG/sources/".parse().unwrap(),
                );
                (StatusCode::FOUND, h, "")
            }),
        )
        // REST sources listing for ORG
        .route(
            "/orgs/ORG/sources/",
            get(|State(st): State<Arc<OclRestMockState>>| async move {
                st.hits.fetch_add(1, Ordering::SeqCst);
                Json(json!([
                    {
                        "id": "SRC1",
                        "short_code": "SRC1",
                        "name": "Remote Source 1",
                        "owner": "ORG",
                        "owner_type": "Organization",
                        "public_access": "View",
                        "url": "/orgs/ORG/sources/SRC1/",
                        "canonical_url": "http://ocl.coldspot.example/cs/src1",
                        "version": "1.0",
                        "concepts_url": "/orgs/ORG/sources/SRC1/concepts/",
                        "summary": {"active_concepts": 10000}
                    }
                ]))
            }),
        )
        // Source metadata lookup (hit by `resolve_rest_source_canonical`)
        .route(
            "/orgs/ORG/sources/SRC1/",
            get(|State(st): State<Arc<OclRestMockState>>| async move {
                st.source_meta_hits.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "id": "SRC1",
                    "owner": "ORG",
                    "owner_type": "Organization",
                    "public_access": "View",
                    "url": "/orgs/ORG/sources/SRC1/",
                    "canonical_url": "http://ocl.coldspot.example/cs/src1",
                    "concepts_url": "/orgs/ORG/sources/SRC1/concepts/"
                }))
            }),
        )
        // Bulk concepts list for SRC1 (used by `fetch_rest_code_system`)
        .route(
            "/orgs/ORG/sources/SRC1/concepts/",
            get(|| async {
                Json(json!([
                    {
                        "id": "C1",
                        "display_name": "Concept One",
                        "retired": false,
                        "names": [{"locale": "en", "name": "Concept One"}]
                    }
                ]))
            }),
        )
        // Single-concept REST endpoint: 200 for "C1", 404 for "MISSING", 429 for "RATE"
        .route(
            "/orgs/ORG/sources/SRC1/concepts/{code}/",
            get(
                |State(st): State<Arc<OclRestMockState>>, AxumPath(code): AxumPath<String>| async move {
                    st.concept_hits.fetch_add(1, Ordering::SeqCst);
                    match code.as_str() {
                        "C1" => Json(json!({
                            "id": "C1",
                            "display_name": "Concept One",
                            "retired": false,
                            "names": [{"locale": "en", "name": "Concept One"}]
                        }))
                        .into_response(),
                        "MISSING" | "missing" => (StatusCode::NOT_FOUND, "not found").into_response(),
                        "RATE" => (StatusCode::TOO_MANY_REQUESTS, "rate limited").into_response(),
                        _ => (StatusCode::INTERNAL_SERVER_ERROR, "err").into_response(),
                    }
                },
            ),
        )
        // REST collections listing:
        // - COL_NO_CANON: concepts omit `source_canonical_url`, forcing `resolve_rest_source_canonical`
        // - COL_EXP_FALLBACK: empty concepts, falls back to `expansion_url` (`resolved_source_versions`)
        // - COL_PREF_FALLBACK: empty concepts, no expansion, falls back to `preferred_source`
        .route(
            "/orgs/ORG/collections/",
            get(|| async {
                Json(json!([
                    {
                        "id": "COL_NO_CANON",
                        "name": "Collection Missing Source Canonical",
                        "owner": "ORG",
                        "owner_type": "Organization",
                        "public_access": "View",
                        "url": "/orgs/ORG/collections/COL_NO_CANON/",
                        "canonical_url": "http://ocl.coldspot.example/vs/no-canon",
                        "version": "1.0",
                        "concepts_url": "/orgs/ORG/collections/COL_NO_CANON/concepts/"
                    },
                    {
                        "id": "COL_EXP_FALLBACK",
                        "name": "Collection Expansion Fallback",
                        "owner": "ORG",
                        "owner_type": "Organization",
                        "public_access": "View",
                        "url": "/orgs/ORG/collections/COL_EXP_FALLBACK/",
                        "canonical_url": "http://ocl.coldspot.example/vs/exp-fallback",
                        "version": "1.0",
                        "concepts_url": "/orgs/ORG/collections/COL_EXP_FALLBACK/concepts/",
                        "expansion_url": "/orgs/ORG/collections/COL_EXP_FALLBACK/expansions/auto/"
                    },
                    {
                        "id": "COL_PREF_FALLBACK",
                        "name": "Collection Preferred Source Fallback",
                        "owner": "ORG",
                        "owner_type": "Organization",
                        "public_access": "View",
                        "url": "/orgs/ORG/collections/COL_PREF_FALLBACK/",
                        "canonical_url": "http://ocl.coldspot.example/vs/pref-fallback",
                        "version": "1.0",
                        "concepts_url": "/orgs/ORG/collections/COL_PREF_FALLBACK/concepts/",
                        "preferred_source": "SRC1"
                    }
                ]))
            }),
        )
        .route(
            "/orgs/ORG/collections/COL_NO_CANON/concepts/",
            get(|| async {
                Json(json!([
                    {
                        "id": "C1",
                        "display_name": "Concept One",
                        "owner": "ORG",
                        "source": "SRC1"
                    }
                ]))
            }),
        )
        .route(
            "/orgs/ORG/collections/COL_EXP_FALLBACK/concepts/",
            get(|| async { Json(json!([])) }),
        )
        .route(
            "/orgs/ORG/collections/COL_EXP_FALLBACK/expansions/auto/",
            get(|| async {
                Json(json!({
                    "resolved_source_versions": [
                        {"canonical_url": "http://ocl.coldspot.example/cs/src1"}
                    ]
                }))
            }),
        )
        .route(
            "/orgs/ORG/collections/COL_PREF_FALLBACK/concepts/",
            get(|| async { Json(json!([])) }),
        )
        .with_state(Arc::clone(&state));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1) Strict policy (`allow_private_addresses = false`) blocks `http://localhost:<port>` with 0 hits.
    let strict_cfg = OclConfig {
        enabled: true,
        base_url: Some(format!("http://localhost:{}", addr.port())),
        org: Some("ORG".into()),
        api_mode: ApiMode::Rest,
        allow_private_addresses: false,
        timeout_ms: 2_000,
        ..OclConfig::default()
    };
    let strict_provider = OclProvider::new(strict_cfg).unwrap();
    let strict_res = tokio::task::spawn_blocking(move || {
        strict_provider.resolve_code_system(
            "http://ocl.coldspot.example/cs/src1",
            None,
            || Ok(()),
            None,
        )
    })
    .await
    .unwrap();
    assert!(
        strict_res.is_err(),
        "strict OclProvider must block localhost"
    );
    assert_eq!(state.hits.load(Ordering::SeqCst), 0);

    // 2) Redirect to `file://` and redirect loop are both rejected cleanly.
    for suffix in ["redirect-file", "redirect-loop"] {
        let cfg = OclConfig {
            enabled: true,
            base_url: Some(format!("http://127.0.0.1:{}/{suffix}", addr.port())),
            org: Some("ORG".into()),
            api_mode: ApiMode::Rest,
            allow_private_addresses: true,
            timeout_ms: 2_000,
            ..OclConfig::default()
        };
        let prov = OclProvider::new(cfg).unwrap();
        let res = tokio::task::spawn_blocking(move || {
            prov.resolve_code_system("http://ocl.coldspot.example/cs/src1", None, || Ok(()), None)
        })
        .await
        .unwrap();
        assert!(
            res.is_err(),
            "redirect case '{suffix}' must fail cleanly, got Ok"
        );
    }

    // 3) Permissive policy against `http://localhost:<port>` exercises `GuardedDnsResolver::resolve("localhost")`
    //    AND REST single-concept lookup (200/404/429), `resolve_rest_source_canonical`,
    //    `expansion_url`/`preferred_source` fallbacks, and `cached_code_systems()`.
    let rest_cfg = OclConfig {
        enabled: true,
        base_url: Some(format!("http://localhost:{}", addr.port())),
        org: Some("ORG".into()),
        api_mode: ApiMode::Rest,
        allow_private_addresses: true,
        timeout_ms: 5_000,
        cache_ttl_secs: 300,
        ..OclConfig::default()
    };
    let provider = Arc::new(OclProvider::new(rest_cfg).unwrap());
    let prov_bg = Arc::clone(&provider);
    let st_bg = Arc::clone(&state);

    tokio::task::spawn_blocking(move || {
        // Resolve source via REST (uses `localhost` -> GuardedDnsResolver!)
        let cs = prov_bg
            .resolve_code_system("http://ocl.coldspot.example/cs/src1", None, || Ok(()), None)
            .expect("resolve_code_system should succeed")
            .expect("SRC1 should be found");
        assert!(matches!(cs, fhirsmith_next::ocl::OclCodeSystem::Indexed(_)));

        // `cached_code_systems()` returns the cached source
        let cached = prov_bg.cached_code_systems();
        assert!(
            cached
                .iter()
                .any(|c| c.resource["url"] == "http://ocl.coldspot.example/cs/src1"),
            "cached_code_systems missing SRC1 (len={})",
            cached.len()
        );

        // Single-concept REST lookup handle (`{concepts_url}{code}/`): 200 hit + cache hit,
        // 404 negative cache, and 429 rate-limit error mapping.
        let remote = fhirsmith_next::ocl::OclRemoteCs {
            server_idx: 0,
            system: "http://ocl.coldspot.example/cs/src1".to_owned(),
            version: Some("1.0".to_owned()),
            concepts_url: Some(format!(
                "http://localhost:{}/orgs/ORG/sources/SRC1/concepts/",
                addr.port()
            )),
        };
        let c1 = prov_bg
            .lookup_remote_code(&remote, "C1", || Ok(()), None)
            .expect("lookup C1 should succeed")
            .expect("C1 should exist");
        assert_eq!(c1.display.as_deref(), Some("Concept One"));
        let hits_after_c1 = st_bg.concept_hits.load(Ordering::SeqCst);
        let c1_again = prov_bg
            .lookup_remote_code(&remote, "C1", || Ok(()), None)
            .expect("cached lookup C1")
            .expect("C1 cached");
        assert_eq!(c1_again.display.as_deref(), Some("Concept One"));
        assert_eq!(
            st_bg.concept_hits.load(Ordering::SeqCst),
            hits_after_c1,
            "second lookup of C1 must hit cache"
        );

        // Single-concept REST lookup: 404 negative cache
        let missing = prov_bg
            .lookup_remote_code(&remote, "MISSING", || Ok(()), None)
            .expect("404 should map to Ok(None)");
        assert!(missing.is_none());
        let hits_after_404 = st_bg.concept_hits.load(Ordering::SeqCst);
        let missing_again = prov_bg
            .lookup_remote_code(&remote, "MISSING", || Ok(()), None)
            .expect("cached 404 should stay Ok(None)");
        assert!(missing_again.is_none());
        assert_eq!(st_bg.concept_hits.load(Ordering::SeqCst), hits_after_404);

        // Single-concept REST lookup: 429 rate-limit error mapping
        let rate_err = prov_bg
            .lookup_remote_code(&remote, "RATE", || Ok(()), None)
            .expect_err("429 must return TxError");
        assert_eq!(rate_err.status, 503);

        // Collection missing `source_canonical_url` -> triggers `resolve_rest_source_canonical`
        let vs_no_canon = prov_bg
            .resolve_value_set(
                "http://ocl.coldspot.example/vs/no-canon",
                None,
                || Ok(()),
                None,
            )
            .expect("resolve COL_NO_CANON")
            .expect("COL_NO_CANON present");
        assert_eq!(
            vs_no_canon.resource["compose"]["include"][0]["system"],
            "http://ocl.coldspot.example/cs/src1"
        );
        assert!(st_bg.source_meta_hits.load(Ordering::SeqCst) >= 1);

        // Collection empty concepts -> `expansion_url` (`resolved_source_versions`) fallback
        let vs_exp = prov_bg
            .resolve_value_set(
                "http://ocl.coldspot.example/vs/exp-fallback",
                None,
                || Ok(()),
                None,
            )
            .expect("resolve COL_EXP_FALLBACK")
            .expect("COL_EXP_FALLBACK present");
        assert_eq!(
            vs_exp.resource["compose"]["include"][0]["system"],
            "http://ocl.coldspot.example/cs/src1"
        );

        // Collection empty concepts without expansion -> `preferred_source` fallback
        let vs_pref = prov_bg
            .resolve_value_set(
                "http://ocl.coldspot.example/vs/pref-fallback",
                None,
                || Ok(()),
                None,
            )
            .expect("resolve COL_PREF_FALLBACK")
            .expect("COL_PREF_FALLBACK present");
        assert_eq!(vs_pref.resource["compose"]["include"][0]["system"], "SRC1");
    })
    .await
    .unwrap();

    server.abort();
}

// ============================================================================
// 2. P0 #3: Single-edition `IdBits` compose engine (`edition_run.rs:631-779`)
// ============================================================================

/// Encode a sorted list of positive `u32` IDs into a format-1 Roaring bitmap blob
/// (single array container for <= 4096 values in chunk 0).
fn encode_roaring_array(ids: &[u32]) -> Vec<u8> {
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.is_empty() {
        return vec![58, 48, 0, 0, 0, 0, 0, 0];
    }
    let mut out = Vec::new();
    // SERIAL_COOKIE_NO_RUNCONTAINER = 12346 (0x303a)
    out.extend_from_slice(&12346u32.to_le_bytes());
    // 1 container (all IDs < 65536)
    out.extend_from_slice(&1u32.to_le_bytes());
    // key = 0, cardinality - 1
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&((sorted.len() - 1) as u16).to_le_bytes());
    // offset = header (8) + key/card (4) + offset table (4) = 16
    out.extend_from_slice(&16u32.to_le_bytes());
    for id in sorted {
        out.extend_from_slice(&(id as u16).to_le_bytes());
    }
    out
}

/// Build a compact valid `tx-terminology/1` edition DB with hierarchy, `finding-site` link
/// property, active + inactive concepts, and `ix_set` closure/target postings so `node_predicate`
/// and `IdBits` algebra run natively.
fn build_bitmap_compose_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA page_size=4096;
         PRAGMA user_version=1;
         CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
           name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
           default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
           active_count INTEGER NOT NULL,resource);
         CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
           active INTEGER NOT NULL,display TEXT);
         CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
         CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
           external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
           preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
         CREATE INDEX item_concept ON item(concept_id);
         CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
           as_property,language_display_rank);
         CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
           also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
           subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
           wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
           by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
           lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
           expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
           alias_parameter,alias_extension,alias_literals,fields,
           UNIQUE(cs_id,code));
         CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
           description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
           value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
           then_link);
         CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
         CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
           PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
         CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,
           PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
         CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
         CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
           PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
         CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
         CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
           PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
         CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
         CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
         CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
           PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
         CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
           PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
         CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
         CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
         CREATE TABLE ix_by_subject(subject_id,property_id,value,PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
         CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE VIRTUAL TABLE ix_text_display USING fts5(display, tokenize='trigram');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize='trigram');",
    )
    .unwrap();

    // Concepts (active-first: 1..=10 active, 11 inactive):
    // 1: ROOT
    // 2: GROUP_A (child of 1)
    // 3: A1 (child of 2, site=9)
    // 4: A2 (child of 2, site=9)
    // 5: A3 (child of 2, site=10)
    // 6: GROUP_B (child of 1)
    // 7: B1 (child of 6, site=9)
    // 8: B2 (child of 6, site=10)
    // 9: SITE_FEMUR (child of 1)
    // 10: SITE_TIBIA (child of 1)
    // 11: RETIRED_A (inactive, child of 2)
    let concepts = [
        (1u32, "ROOT", 1, "Root concept"),
        (2, "GROUP_A", 1, "Group A"),
        (3, "A1", 1, "Alpha one"),
        (4, "A2", 1, "Alpha two"),
        (5, "A3", 1, "Alpha three"),
        (6, "GROUP_B", 1, "Group B"),
        (7, "B1", 1, "Beta one"),
        (8, "B2", 1, "Beta two"),
        (9, "SITE_FEMUR", 1, "Femur site"),
        (10, "SITE_TIBIA", 1, "Tibia site"),
        (11, "RETIRED_A", 0, "Retired alpha"),
    ];

    db.execute(
        "INSERT INTO code_system VALUES(1,'http://example.org/cs/bitmap-ed','1.0.0','BitmapEd','BitmapEd','BitmapEd','2025-01-01','complete',1,'is-a','en',0,1,11,10,NULL)",
        [],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO meta VALUES
           ('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}'),
           ('languages','[\"en\"]');
         INSERT INTO property(id,cs_id,code,fhir_code,shape,subsumption,by_target) VALUES
           (1,1,'parent','parent','link',1,1),
           (2,1,'site','site','link',0,1);
         INSERT INTO filter(id,code,operators,reads) VALUES
           (1,'concept','[\"=\",\"is-a\",\"descendent-of\",\"child-of\",\"generalizes\",\"is-not-a\"]','\"concept\"'),
           (2,'site','[\"=\",\"in\",\"not-in\",\"exists\"]','\"site\"');",
    )
    .unwrap();

    for (id, code, active, disp) in concepts {
        db.execute(
            "INSERT INTO concept VALUES(?1,1,?2,?3,?4)",
            params![id, code, active, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_text_display(rowid,display) VALUES(?1,?2)",
            params![id, disp],
        )
        .unwrap();
    }

    // is-a hierarchy edges (child -> parent)
    let isa = [
        (2u32, 1u32),
        (3, 2),
        (4, 2),
        (5, 2),
        (6, 1),
        (7, 6),
        (8, 6),
        (9, 1),
        (10, 1),
        (11, 2),
    ];
    for (sub, sup) in isa {
        let act = i64::from(sub != 11);
        db.execute(
            "INSERT INTO link VALUES(?1,1,0,?2,?3,0)",
            params![sub, sup, act],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_in VALUES(?2,1,?3,0,0,?1)",
            params![sub, sup, act],
        )
        .unwrap();
    }

    // `site` links (property 2): 3->9, 4->9, 5->10, 7->9, 8->10
    for (sub, tgt) in [(3u32, 9u32), (4, 9), (5, 10), (7, 9), (8, 10)] {
        db.execute("INSERT INTO link VALUES(?1,2,0,?2,1,0)", params![sub, tgt])
            .unwrap();
        db.execute("INSERT INTO ix_in VALUES(?2,2,1,0,0,?1)", params![sub, tgt])
            .unwrap();
    }

    // `ix_set` kind=4 (strict active descendants, property_id=0, value=ancestor_id)
    let closures: &[(u32, &[u32])] = &[
        (1, &[2, 3, 4, 5, 6, 7, 8, 9, 10]),
        (2, &[3, 4, 5]),
        (6, &[7, 8]),
    ];
    for &(anc, descs) in closures {
        let blob = encode_roaring_array(descs);
        db.execute(
            "INSERT INTO ix_set(kind,property_id,value_kind,value,card,data) VALUES(4,0,1,?1,?2,?3)",
            params![anc as i64, descs.len() as i64, blob],
        )
        .unwrap();
    }

    // `ix_set` kind=5 (active subjects by target for property 1 and property 2, value_kind=1)
    let by_target: &[(i64, u32, &[u32])] = &[
        (1, 1, &[2, 6, 9, 10]),
        (1, 2, &[3, 4, 5]),
        (1, 6, &[7, 8]),
        (2, 9, &[3, 4, 7]),
        (2, 10, &[5, 8]),
    ];
    for &(pid, tgt, subs) in by_target {
        let blob = encode_roaring_array(subs);
        db.execute(
            "INSERT INTO ix_set(kind,property_id,value_kind,value,card,data) VALUES(5,?1,1,?2,?3,?4)",
            params![pid, tgt as i64, subs.len() as i64, blob],
        )
        .unwrap();
    }
}

#[test]
fn edition_single_edition_idbits_compose_union_intersect_ext_exclude_matches_validate_code() {
    let dir = tempfile::tempdir().unwrap();
    let ed_path = dir.path().join("bitmap-ed.db");
    build_bitmap_compose_edition(&ed_path);

    let sys = "http://example.org/cs/bitmap-ed";

    // ValueSets designed to hit EVERY branch of `node_predicate` (`edition_run.rs:631-779`):
    // - `vs-leaf`: single native filter leaf (`is-a GROUP_B` -> {GROUP_B, B1, B2})
    // - `vs-pass`: single pass-through import of `vs-leaf` -> Fast Path 2 (`L632-653`)
    // - `vs-excl-import`: `{B2}` (imported into exclude clause -> `exclude_clause_bits` import path)
    // - `vs-complex`: General single-edition compose (`L654-779`):
    //     include 1: listed `[A1, A2, B1, SITE_FEMUR]` + filter `is-a GROUP_A`
    //                (per FHIRsmith's vsd-3 split in `compose.rs:2580`, unions listed + filter ->
    //                `{GROUP_A, A1, A2, A3, B1, SITE_FEMUR}`)
    //     include 2: filter `is-a ROOT` INTERSECT ext filter `site in (concept = SITE_TIBIA)`
    //                -> `{A3, B2}` (`L696-729`)
    //     include 3: `valueSet: [vs-pass]` -> `{GROUP_B, B1, B2}` (`L731-757`, union with above)
    //     include 4: listed `[B1, B2, ROOT]` INTERSECT `valueSet: [vs-pass]` -> `{B1, B2}` (`L673-680` + `L747-750`)
    //     exclude 1: listed `[A2]` (`L762-768`)
    //     exclude 2: filter `concept = GROUP_B`
    //     exclude 3: `valueSet: [vs-excl-import]` (`{B2}`)
    //   Expected result of `vs-complex`: `{GROUP_A, A1, A3, B1, SITE_FEMUR}`!
    // - `vs-outer-intersect`: `include: [{ system: sys, filter: is-a ROOT, valueSet: [vs-complex] }]`
    //   (importing `vs-complex` triggers `imported_predicate` -> `node_predicate` on `vs-complex`!)
    // - `vs-outer-exclude`: `include: [{ system: sys, filter: is-a ROOT }]`, `exclude: [{ valueSet: [vs-complex] }]`
    //   Expected: `{ROOT, A2, GROUP_B, B2, SITE_TIBIA}`!
    let vs_files = [
        (
            "vs-leaf.json",
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/leaf",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": sys,
                        "filter": [{"property": "concept", "op": "is-a", "value": "GROUP_B"}]
                    }]
                }
            }),
        ),
        (
            "vs-pass.json",
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/pass",
                "status": "active",
                "compose": {
                    "include": [{"valueSet": ["http://example.org/vs/leaf"]}]
                }
            }),
        ),
        (
            "vs-excl-import.json",
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/excl-import",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": sys,
                        "concept": [{"code": "B2"}]
                    }]
                }
            }),
        ),
        (
            "vs-complex.json",
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/complex",
                "status": "active",
                "compose": {
                    "include": [
                        {
                            "system": sys,
                            "concept": [
                                {"code": "A1"},
                                {"code": "A2"},
                                {"code": "B1"},
                                {"code": "SITE_FEMUR"}
                            ],
                            "filter": [{"property": "concept", "op": "is-a", "value": "GROUP_A"}]
                        },
                        {
                            "system": sys,
                            "filter": [
                                {"property": "concept", "op": "is-a", "value": "ROOT"},
                                {
                                    "property": "site",
                                    "op": "in",
                                    "filter": [{"property": "concept", "op": "=", "value": "SITE_TIBIA"}]
                                }
                            ]
                        },
                        {
                            "valueSet": ["http://example.org/vs/pass"]
                        },
                        {
                            "system": sys,
                            "concept": [{"code": "B1"}, {"code": "B2"}, {"code": "ROOT"}],
                            "valueSet": ["http://example.org/vs/pass"]
                        }
                    ],
                    "exclude": [
                        {
                            "system": sys,
                            "concept": [{"code": "A2"}]
                        },
                        {
                            "system": sys,
                            "filter": [{"property": "concept", "op": "=", "value": "GROUP_B"}]
                        },
                        {
                            "valueSet": ["http://example.org/vs/excl-import"]
                        }
                    ]
                }
            }),
        ),
        (
            "vs-outer-intersect.json",
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/outer-intersect",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": sys,
                        "filter": [{"property": "concept", "op": "is-a", "value": "ROOT"}],
                        "valueSet": ["http://example.org/vs/complex"]
                    }]
                }
            }),
        ),
        (
            "vs-outer-exclude.json",
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/outer-exclude",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": sys,
                        "filter": [{"property": "concept", "op": "is-a", "value": "ROOT"}]
                    }],
                    "exclude": [{
                        "valueSet": ["http://example.org/vs/complex"]
                    }]
                }
            }),
        ),
    ];

    let resources: Vec<Value> = vs_files.into_iter().map(|(_, v)| v).collect();
    let cat = Arc::new(Catalog::load(vec![ed_path], resources).unwrap());

    let all_codes = [
        "ROOT",
        "GROUP_A",
        "A1",
        "A2",
        "A3",
        "GROUP_B",
        "B1",
        "B2",
        "SITE_FEMUR",
        "SITE_TIBIA",
        "RETIRED_A",
    ];

    // Check `vs-outer-intersect` (expected: {GROUP_A, A1, A3, B1, SITE_FEMUR})
    let exp_in_body = json!({
        "resourceType": "Parameters",
        "parameter": [p_uri("url", "http://example.org/vs/outer-intersect")]
    });
    let exp_in = execute(
        &cat.view(vec![], &exp_in_body),
        "ValueSet",
        "expand",
        &exp_in_body,
    )
    .expect("expand vs-outer-intersect");
    let got_in: HashSet<String> = expand_codes(&exp_in).into_iter().collect();
    let want_in: HashSet<String> = ["GROUP_A", "A1", "A3", "B1", "SITE_FEMUR"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(got_in, want_in, "vs-outer-intersect mismatch");

    // Check `vs-outer-exclude` (expected: {ROOT, A2, GROUP_B, B2, SITE_TIBIA})
    let exp_ex_body = json!({
        "resourceType": "Parameters",
        "parameter": [p_uri("url", "http://example.org/vs/outer-exclude")]
    });
    let exp_ex = execute(
        &cat.view(vec![], &exp_ex_body),
        "ValueSet",
        "expand",
        &exp_ex_body,
    )
    .expect("expand vs-outer-exclude");
    let got_ex: HashSet<String> = expand_codes(&exp_ex).into_iter().collect();
    let want_ex: HashSet<String> = ["ROOT", "A2", "GROUP_B", "B2", "SITE_TIBIA"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(got_ex, want_ex, "vs-outer-exclude mismatch");

    // Cross-check EVERY concept in the edition against `$validate-code` for both ValueSets!
    for (vs_url, expected_set) in [
        ("http://example.org/vs/outer-intersect", &want_in),
        ("http://example.org/vs/outer-exclude", &want_ex),
    ] {
        for code in all_codes {
            let vc_body = json!({
                "resourceType": "Parameters",
                "parameter": [
                    p_uri("url", vs_url),
                    p_uri("system", sys),
                    p_code("code", code),
                ]
            });
            let vc = execute(
                &cat.view(vec![], &vc_body),
                "ValueSet",
                "validate-code",
                &vc_body,
            )
            .expect("validate-code should succeed");
            let ok = param_val(&vc, "result")
                .and_then(|v| v["valueBoolean"].as_bool())
                .unwrap();
            assert_eq!(
                ok,
                expected_set.contains(code),
                "$validate-code vs $expand mismatch for {vs_url} code={code}: vc={vc}"
            );
        }
    }
}

// ============================================================================
// 3. P0 #4: Ecosystem non-loopback `http://` -> `https://` probe/fallback + `schemes` cache
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ecosystem_non_loopback_http_to_https_probe_fallback_and_scheme_cache() {
    // Bind on `0.0.0.0:0`: on Linux connecting to `0.0.0.0:<port>` reaches our local listener,
    // while `Ipv4Addr::UNSPECIFIED.is_loopback()` is `false`, so `send_http` executes the
    // non-loopback `http://` -> `https://` probe + fallback + `schemes` cache (`L1769-1827`).
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let tls_probes = Arc::new(AtomicUsize::new(0));
    let http_requests = Arc::new(AtomicUsize::new(0));
    let tls_srv = Arc::clone(&tls_probes);
    let http_srv = Arc::clone(&http_requests);

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let tls_c = Arc::clone(&tls_srv);
            let http_c = Arc::clone(&http_srv);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                // TLS ClientHello record starts with content type 0x16 (Handshake).
                if buf[0] == 0x16 {
                    tls_c.fetch_add(1, Ordering::SeqCst);
                    let _ = sock.shutdown().await;
                    return;
                }
                http_c.fetch_add(1, Ordering::SeqCst);
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let path = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let body = if path.starts_with("/tx-reg/resolve") {
                    json!({
                        "formatVersion": "1",
                        "registry-url": format!("http://0.0.0.0:{port}/tx-reg"),
                        "authoritative": [{
                            "server-name": "Mock Eco",
                            "server-code": "mock",
                            "url": format!("http://0.0.0.0:{port}/r4"),
                            "fhirVersion": "4.0.1",
                            "security": "open",
                            "open": true
                        }],
                        "candidates": []
                    })
                    .to_string()
                } else if path.starts_with("/r4/metadata") {
                    json!({
                        "resourceType": "TerminologyCapabilities",
                        "status": "active",
                        "codeSystem": [
                            {"uri": "http://eco.coldspot.example/cs-a", "version": [{"code": "1.0", "isDefault": true}]},
                            {"uri": "http://eco.coldspot.example/cs-b", "version": [{"code": "1.0", "isDefault": true}]},
                            {"uri": "http://eco.coldspot.example/cs-c", "version": [{"code": "1.0", "isDefault": true}]}
                        ]
                    })
                    .to_string()
                } else {
                    json!({"resourceType": "OperationOutcome", "issue": []}).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/fhir+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let cfg = EcoConfig {
        enabled: true,
        registry_url: format!("http://0.0.0.0:{port}/tx-reg"),
        allow_private_addresses: true,
        timeout_ms: 2_000,
        cache_ttl_secs: 300,
        retry_secs: 60,
        ..EcoConfig::default()
    };
    let resolver = Arc::new(EcosystemResolver::new(cfg).unwrap());
    let r = Arc::clone(&resolver);
    let tls_chk = Arc::clone(&tls_probes);
    let http_chk = Arc::clone(&http_requests);

    tokio::task::spawn_blocking(move || {
        // Request 1: cold `schemes` cache -> probes HTTPS first, falls back to HTTP, caches `Scheme::Http`.
        let p1 = r
            .resolve_provider(
                "http://eco.coldspot.example/cs-a",
                None,
                Release::R4,
                || Ok(()),
                None,
            )
            .expect("resolve cs-a should succeed via HTTP fallback");
        assert!(p1.provider.is_some(), "expected candidate provider for cs-a");
        let probes_after_1 = tls_chk.load(Ordering::SeqCst);
        let http_after_1 = http_chk.load(Ordering::SeqCst);
        assert!(
            probes_after_1 >= 1,
            "first request to non-loopback http:// MUST probe https:// first (probes={probes_after_1})"
        );
        assert!(http_after_1 >= 1);

        // Request 2 (different system, same host:port): `schemes` cache holds `Scheme::Http` ->
        // skips HTTPS probe completely!
        let p2 = r
            .resolve_provider(
                "http://eco.coldspot.example/cs-b",
                None,
                Release::R4,
                || Ok(()),
                None,
            )
            .expect("resolve cs-b should succeed via cached HTTP scheme");
        assert!(p2.provider.is_some(), "expected candidate provider for cs-b");
        assert_eq!(
            tls_chk.load(Ordering::SeqCst),
            probes_after_1,
            "second request must NOT re-probe https:// while Scheme::Http is cached"
        );
        assert!(http_chk.load(Ordering::SeqCst) > http_after_1);

        // Clearing caches evicts `schemes`, so Request 3 probes HTTPS again.
        r.clear_caches();
        let p3 = r
            .resolve_provider(
                "http://eco.coldspot.example/cs-c",
                None,
                Release::R4,
                || Ok(()),
                None,
            )
            .expect("resolve cs-c after clear_caches");
        assert!(p3.provider.is_some());
        assert!(
            tls_chk.load(Ordering::SeqCst) > probes_after_1,
            "after clear_caches(), resolver must re-probe https://"
        );
    })
    .await
    .unwrap();

    server.abort();
}

// ============================================================================
// 4. P1 #5: HTTP large-upload (>32 KiB) session dedup parity
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_large_upload_session_dedup_matches_uncached_parsing() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let manifest = Manifest::default();
    let sessions = [
        Arc::new(
            SessionStore::open(Path::new(":memory:"), "/r3".into(), 60, 4 * 1024 * 1024).unwrap(),
        ),
        Arc::new(
            SessionStore::open(Path::new(":memory:"), "/r4".into(), 60, 4 * 1024 * 1024).unwrap(),
        ),
        Arc::new(
            SessionStore::open(Path::new(":memory:"), "/r5".into(), 60, 4 * 1024 * 1024).unwrap(),
        ),
        Arc::new(
            SessionStore::open(Path::new(":memory:"), "/r6".into(), 60, 4 * 1024 * 1024).unwrap(),
        ),
    ];
    let (app, _conns, _reload) = http::router(
        [catalog.clone(), catalog.clone(), catalog.clone(), catalog],
        sessions,
        None,
        &manifest,
    );

    // Build a >40 KiB CodeSystem with Unicode displays so it exceeds `duplicates::UPLOAD_BYTES` (32 KiB).
    let concepts: Vec<Value> = (0..600)
        .map(|i| {
            json!({
                "code": format!("C{i:04}"),
                "display": format!("Concept résumé α-{i:04} 日本語 — clinical term number {i}")
            })
        })
        .collect();
    let large_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/large-upload-dedup",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": concepts,
    });
    let large_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/large-upload-dedup",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/large-upload-dedup",
                "concept": (0..600).map(|i| json!({"code": format!("C{i:04}")})).collect::<Vec<_>>()
            }]
        }
    });
    let body = serde_json::to_vec(&json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "tx-resource", "resource": large_cs},
            {"name": "valueSet", "resource": large_vs},
            {"name": "system", "valueUri": "http://example.org/cs/large-upload-dedup"},
            {"name": "code", "valueCode": "C0420"},
            {"name": "display", "valueString": "Concept résumé α-0420 日本語 — clinical term number 420"},
        ]
    }))
    .unwrap();
    assert!(body.len() > 40_000, "test body must exceed UPLOAD_BYTES");

    // 1) Start a session via `$cache-control`
    let start_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/r4/$cache-control?mode=start")
                .header(header::CONTENT_TYPE, "application/fhir+json")
                .body(Body::from(
                    json!({"resourceType": "Parameters"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(start_resp.status(), StatusCode::OK);
    let cache_id = start_resp
        .headers()
        .get("x-cache-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    // Helper to POST our large body with optional `X-Cache-Id`
    let post_validate = |router: Router, cid: Option<String>, payload: Vec<u8>| async move {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/r4/ValueSet/$validate-code")
            .header(header::CONTENT_TYPE, "application/fhir+json");
        if let Some(id) = cid {
            builder = builder.header("x-cache-id", id);
        }
        let resp: Response = router
            .oneshot(builder.body(Body::from(payload)).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };

    // 2) Uncached baseline
    let baseline = post_validate(app.clone(), None, body.clone()).await;
    assert_eq!(
        param_val(&baseline, "result").unwrap()["valueBoolean"],
        true
    );

    // 3) First session call binds large uploads & records them in `KNOWN`
    let first_cached = post_validate(app.clone(), Some(cache_id.clone()), body.clone()).await;
    assert_eq!(first_cached, baseline);

    // 4) Second session call hits `KNOWN` placeholder fast path & returns identical result
    let second_cached = post_validate(app.clone(), Some(cache_id), body.clone()).await;
    assert_eq!(second_cached, baseline);

    // 5) Different session with the same raw upload text also hits `KNOWN` & matches baseline
    let start_resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/r4/$cache-control?mode=start")
                .header(header::CONTENT_TYPE, "application/fhir+json")
                .body(Body::from(
                    json!({"resourceType": "Parameters"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let cache_id2 = start_resp2
        .headers()
        .get("x-cache-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let cross_session = post_validate(app, Some(cache_id2), body).await;
    assert_eq!(cross_session, baseline);
}

// ============================================================================
// 5. P1 #15: `SessionStore` `max_tombstones` cap, duplicate-key `start`, sealed merge
// ============================================================================

#[test]
fn session_store_max_tombstones_eviction_duplicate_start_and_sealed_merge() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("sessions.sqlite");

    // 1) Surviving closed tombstones exceeding `max_tombstones` (MIN_TOMBSTONES = 4096)
    let store = SessionStore::open(&db_path, "/r4".into(), 300, 1024 * 1024)
        .unwrap()
        .with_global_limits(128, 0);

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut closed_ids = Vec::with_capacity(4_120);
    for i in 0..4_120usize {
        let id = store.start_refs(false, &[]).unwrap();
        store.end(&id).unwrap();
        // Give strictly increasing recent timestamps (all > now - 3600 so NONE expire by age,
        // exercising the `max_tombstones` cap eviction path `L1185-1200` deterministically!).
        store.fuzz_set_touched(&id, now_secs - 2_000 + (i as i64 / 3));
        closed_ids.push(id);
    }
    store.prune().unwrap();
    store.fuzz_assert_invariants();

    // Oldest 24 closed tombstones (4120 - 4096 = 24) were evicted -> `Unknown`
    assert!(
        matches!(store.check(&closed_ids[0]), Err(SessionError::Unknown)),
        "oldest tombstone should have been evicted by max_tombstones"
    );
    // Newest tombstones survive -> `Closed`
    assert!(
        matches!(
            store.check(closed_ids.last().unwrap()),
            Err(SessionError::Closed)
        ),
        "newest tombstone should survive max_tombstones cap"
    );

    // 2) `to_expire` sessions combined with surviving tombstones exceeding `max_tombstones`
    let db_path2 = dir.path().join("sessions_expire.sqlite");
    let store2 = SessionStore::open(&db_path2, "/r4".into(), 60, 1024 * 1024)
        .unwrap()
        .with_global_limits(4_110, 0);
    let tiny_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/tiny",
        "version": "1",
        "status": "active",
        "content": "complete"
    });
    let mut exp_ids = Vec::with_capacity(4_105);
    for _ in 0..4_105 {
        let id = store2.start_refs(false, &[&tiny_cs]).unwrap();
        store2.fuzz_set_touched(&id, 1); // expired long ago
        exp_ids.push(id);
    }
    store2.prune().unwrap();
    store2.fuzz_assert_invariants();

    let mut unknown_count = 0usize;
    let mut expired_count = 0usize;
    for id in &exp_ids {
        match store2.check(id) {
            Err(SessionError::Unknown) => unknown_count += 1,
            Err(SessionError::Expired) => expired_count += 1,
            Ok(_) => panic!("expected pruned session to be expired or unknown, got Ok"),
            Err(other) => panic!("unexpected check error after prune: {other:?}"),
        }
    }
    assert_eq!(expired_count, 4_105);
    assert_eq!(unknown_count, 0);

    // 3) Duplicate `(kind, url, version)` with differing digest in a single `start()` call (`L497-506`)
    let dup_a = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/dup-key",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "OLD"}]
    });
    let dup_b = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/dup-key",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "NEW"}]
    });
    let dup_sid = store.start_refs(false, &[&dup_a, &dup_b]).unwrap();
    store.fuzz_assert_invariants();
    let status = store.check(&dup_sid).unwrap();
    assert_eq!(
        status.resources, 1,
        "duplicate (kind, url, version) in start() must collapse to 1 binding"
    );
    let snap = store
        .snapshot::<Value>(&dup_sid, &mut [], |_| None, |_, _, v| v)
        .unwrap();
    assert_eq!(snap.resources.len(), 1);
    assert_eq!(snap.resources[0]["concept"][0]["code"], "NEW");

    // 4) Submitting a merge upload against an already-sealed session (`L1035-1046`)
    let base_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/sealed-base",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "BASE"}]
    });
    let mut extra_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/sealed-extra",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "EXTRA"}]
    });
    let sealed_sid = store.start_refs(true, &[&base_cs]).unwrap();
    let mut uploads = [Upload {
        resource: &mut extra_cs,
        movable: false,
        known: None,
        slot: false,
        read: None,
    }];
    let sealed_snap = store
        .snapshot::<Value>(&sealed_sid, &mut uploads, |_| None, |_, _, v| v)
        .unwrap();
    assert!(sealed_snap.sealed);
    assert_eq!(
        sealed_snap.resources.len(),
        1,
        "sealed session must not absorb new merge uploads"
    );
    assert_eq!(
        sealed_snap.resources[0]["url"],
        "http://example.org/cs/sealed-base"
    );
    store.fuzz_assert_invariants();
}

// ============================================================================
// 6. P1 #16: Recursive `compose.lockedDate` check in `$validate-code`
// ============================================================================

#[test]
fn validate_code_reports_locked_date_across_nested_and_cyclic_imports() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/lock-cs",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let vs_locked = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/locked-leaf",
        "version": "2.0.0",
        "status": "active",
        "compose": {
            "lockedDate": "2024-01-01",
            "include": [{"system": "http://example.org/cs/lock-cs"}]
        }
    });
    let vs_wrapper = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/wrapper",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["http://example.org/vs/locked-leaf|2.0.0"]}]
        }
    });
    // Diamond + exclude locked ValueSet: exercises `seen` dedup in `locked_value_set_vurl`
    // AND `exclude` traversal (`key == "exclude"`).
    let vs_shared = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/shared-clean",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/lock-cs"}]
        }
    });
    let vs_diamond_excl_locked = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/diamond-excl-locked",
        "status": "active",
        "compose": {
            "include": [
                {"valueSet": ["http://example.org/vs/shared-clean"]},
                {"valueSet": ["http://example.org/vs/shared-clean"]}
            ],
            "exclude": [{"valueSet": ["http://example.org/vs/locked-leaf|2.0.0"]}]
        }
    });
    let vs_cycle_a = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/cycle-a",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["http://example.org/vs/cycle-b"]}]
        }
    });
    let vs_cycle_b = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/cycle-b",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["http://example.org/vs/cycle-a"]}]
        }
    });

    let cat = Arc::new(
        Catalog::load(
            vec![],
            vec![
                cs,
                vs_locked,
                vs_wrapper,
                vs_shared,
                vs_diamond_excl_locked.clone(),
                vs_cycle_a.clone(),
                vs_cycle_b,
            ],
        )
        .unwrap(),
    );

    // 1) Direct locked ValueSet via `url` + `valueSetVersion`
    let direct_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            p_uri("url", "http://example.org/vs/locked-leaf"),
            p_str("valueSetVersion", "2.0.0"),
            p_uri("system", "http://example.org/cs/lock-cs"),
            p_code("code", "A"),
        ]
    });
    let direct_res = execute(
        &cat.view(vec![], &direct_body),
        "ValueSet",
        "validate-code",
        &direct_body,
    )
    .expect("lockedDate validate-code returns Parameters outcome");
    assert_eq!(
        param_val(&direct_res, "result").unwrap()["valueBoolean"],
        false
    );
    assert!(
        param_val(&direct_res, "message").unwrap()["valueString"]
            .as_str()
            .unwrap()
            .contains("http://example.org/vs/locked-leaf|2.0.0"),
        "expected locked vurl in message: {direct_res}"
    );

    // 2) Nested `url|version` import via `url`
    let nested_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            p_uri("url", "http://example.org/vs/wrapper"),
            p_uri("system", "http://example.org/cs/lock-cs"),
            p_code("code", "A"),
        ]
    });
    let nested_res = execute(
        &cat.view(vec![], &nested_body),
        "ValueSet",
        "validate-code",
        &nested_body,
    )
    .expect("nested lockedDate validate-code returns Parameters outcome");
    assert_eq!(
        param_val(&nested_res, "result").unwrap()["valueBoolean"],
        false
    );
    assert!(
        param_val(&nested_res, "message").unwrap()["valueString"]
            .as_str()
            .unwrap()
            .contains("http://example.org/vs/locked-leaf|2.0.0"),
        "expected nested locked vurl in message: {nested_res}"
    );

    // 3) Inline `valueSet` with repeated clean import (hits `seen` dedup) + `exclude` locked import
    let excl_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            p_res("valueSet", vs_diamond_excl_locked),
            p_uri("system", "http://example.org/cs/lock-cs"),
            p_code("code", "A"),
        ]
    });
    let excl_res = execute(
        &cat.view(vec![], &excl_body),
        "ValueSet",
        "validate-code",
        &excl_body,
    )
    .expect("exclude lockedDate validate-code returns Parameters outcome");
    assert_eq!(
        param_val(&excl_res, "result").unwrap()["valueBoolean"],
        false
    );
    assert!(
        param_val(&excl_res, "message").unwrap()["valueString"]
            .as_str()
            .unwrap()
            .contains("http://example.org/vs/locked-leaf|2.0.0"),
        "expected exclude locked vurl in message: {excl_res}"
    );

    // 4) True circular import returns clean 400 VALUESET_CIRCULAR_REFERENCE without infinite recursion
    let cycle_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            p_res("valueSet", vs_cycle_a),
            p_uri("system", "http://example.org/cs/lock-cs"),
            p_code("code", "A"),
        ]
    });
    let cycle_err = execute(
        &cat.view(vec![], &cycle_body),
        "ValueSet",
        "validate-code",
        &cycle_body,
    )
    .expect_err("circular import must error cleanly");
    assert_eq!(cycle_err.status, 400);
    assert!(cycle_err.message.contains("circularity"));
}

// ============================================================================
// 7. P1 #17: Multi-ConceptMap topological priority sorting (`translate.rs:958-1009`)
// ============================================================================

#[test]
fn translate_sort_maps_orders_by_other_map_dependency_date_and_breaks_cycles() {
    let src_cs = "http://example.org/cs/src";
    let tgt_cs = "http://example.org/cs/tgt";

    let cs_s = json!({
        "resourceType": "CodeSystem",
        "url": src_cs,
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "X1", "display": "X1"},
            {"code": "X2", "display": "X2"}
        ]
    });
    let cs_t = json!({
        "resourceType": "CodeSystem",
        "url": tgt_cs,
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "Y_OLD", "display": "Old"},
            {"code": "Y_NEW", "display": "New"},
            {"code": "Y_DEFER", "display": "Defer"},
            {"code": "Y_CYC_NEW", "display": "Cycle New"},
            {"code": "Y_CYC_OLD", "display": "Cycle Old"}
        ]
    });

    // Scenario A: 3 candidate maps (no explicit `url` in `$translate`):
    // - `cm-older-defer` (date 2022-01-01): defers unmapped to `cm-newer` via `other-map`, maps X1 -> Y_DEFER
    // - `cm-newer` (date 2025-01-01): maps X1 -> Y_NEW, X2 -> Y_NEW
    // - `cm-oldest` (date 2020-01-01): maps X1 -> Y_OLD
    // Topological sort MUST put `cm-older-defer` BEFORE `cm-newer` despite older date!
    let cm_older_defer = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/cm/older-defer",
        "version": "1.0",
        "date": "2022-01-01",
        "status": "active",
        "group": [{
            "source": src_cs,
            "target": tgt_cs,
            "element": [{
                "code": "X1",
                "target": [{"code": "Y_DEFER", "relationship": "equivalent"}]
            }],
            "unmapped": {
                "mode": "other-map",
                "otherMap": "http://example.org/cm/newer|1.0"
            }
        }]
    });
    let cm_newer = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/cm/newer",
        "version": "1.0",
        "date": "2025-01-01",
        "status": "active",
        "group": [{
            "source": src_cs,
            "target": tgt_cs,
            "element": [
                {"code": "X1", "target": [{"code": "Y_NEW", "relationship": "equivalent"}]},
                {"code": "X2", "target": [{"code": "Y_NEW", "relationship": "equivalent"}]}
            ]
        }]
    });
    let cm_oldest = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/cm/oldest",
        "version": "1.0",
        "date": "2020-01-01",
        "status": "active",
        "group": [{
            "source": src_cs,
            "target": tgt_cs,
            "element": [
                {"code": "X1", "target": [{"code": "Y_OLD", "relationship": "equivalent"}]}
            ]
        }]
    });

    let cat = Arc::new(
        Catalog::load(
            vec![],
            vec![
                cs_s.clone(),
                cs_t.clone(),
                cm_oldest,
                cm_newer,
                cm_older_defer,
            ],
        )
        .unwrap(),
    );

    // Translating X1 without `url`: `cm-older-defer` comes first -> matches Y_DEFER (first match)!
    let req_x1 = json!({
        "resourceType": "Parameters",
        "parameter": [
            p_uri("system", src_cs),
            p_code("code", "X1"),
            p_uri("targetsystem", tgt_cs),
        ]
    });
    let out_x1 = execute_release(
        Release::R5,
        &cat.view(vec![], &req_x1),
        "ConceptMap",
        "translate",
        &req_x1,
    )
    .expect("$translate X1 should succeed");
    assert_eq!(param_val(&out_x1, "result").unwrap()["valueBoolean"], true);
    let first_match_code = out_x1["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .and_then(|m| m["part"].as_array())
        .and_then(|parts| parts.iter().find(|p| p["name"] == "concept"))
        .and_then(|c| c["valueCoding"]["code"].as_str())
        .unwrap();
    assert_eq!(
        first_match_code, "Y_DEFER",
        "topological sort must prioritize map that defers via otherMap over its target: {out_x1}"
    );

    // Scenario B: 2-map `otherMap` cycle (`cm-cyc-old` <-> `cm-cyc-new`) -> hits `rest` sorted newest-first!
    let cm_cyc_old = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/cm/cyc-old",
        "date": "2021-01-01",
        "status": "active",
        "group": [{
            "source": src_cs,
            "target": tgt_cs,
            "element": [{"code": "X1", "target": [{"code": "Y_CYC_OLD", "relationship": "equivalent"}]}],
            "unmapped": {"mode": "other-map", "otherMap": "http://example.org/cm/cyc-new"}
        }]
    });
    let cm_cyc_new = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/cm/cyc-new",
        "date": "2026-01-01",
        "status": "active",
        "group": [{
            "source": src_cs,
            "target": tgt_cs,
            "element": [{"code": "X1", "target": [{"code": "Y_CYC_NEW", "relationship": "equivalent"}]}],
            "unmapped": {"mode": "other-map", "otherMap": "http://example.org/cm/cyc-old"}
        }]
    });
    let cat2 = Arc::new(Catalog::load(vec![], vec![cs_s, cs_t, cm_cyc_old, cm_cyc_new]).unwrap());
    let out_cyc = execute_release(
        Release::R5,
        &cat2.view(vec![], &req_x1),
        "ConceptMap",
        "translate",
        &req_x1,
    )
    .expect("$translate over cyclic otherMap should not hang or fail");
    assert_eq!(param_val(&out_cyc, "result").unwrap()["valueBoolean"], true);
    let cyc_first = out_cyc["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .and_then(|m| m["part"].as_array())
        .and_then(|parts| parts.iter().find(|p| p["name"] == "concept"))
        .and_then(|c| c["valueCoding"]["code"].as_str())
        .unwrap();
    assert_eq!(
        cyc_first, "Y_CYC_NEW",
        "cyclic remainder must break ties newest-date-first: {out_cyc}"
    );
}

// ============================================================================
// 8. P1 #10: Generic / unknown resource XML codec (`src/xml.rs:2634-2676, 3336-3485`)
// ============================================================================

#[test]
fn xml_generic_resource_codec_round_trips_and_rejects_malformed_inputs() {
    // Generic non-terminology `Patient` embedded in `Parameters.parameter.resource`,
    // exercising `meta`, `text/div`, `contained`, `extension`, `modifierExtension`,
    // `valueInteger`/`valueBoolean`/`valueDecimal`/`valueString`, and repeated sibling elements.
    let xml_in = r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="subject"/>
    <resource>
      <Patient xmlns="http://hl7.org/fhir">
        <id value="pat-1"/>
        <meta>
          <profile value="http://hl7.org/fhir/StructureDefinition/Patient"/>
        </meta>
        <text>
          <status value="generated"/>
          <div xmlns="http://www.w3.org/1999/xhtml">Jane Doe</div>
        </text>
        <contained>
          <Organization xmlns="http://hl7.org/fhir">
            <id value="org-1"/>
            <name value="Acme Clinic"/>
          </Organization>
        </contained>
        <extension url="http://example.org/ext/int">
          <valueInteger value="42"/>
        </extension>
        <modifierExtension url="http://example.org/ext/flag">
          <valueBoolean value="true"/>
        </modifierExtension>
        <customBlock>
          <valueInteger value="7"/>
          <valueBoolean value="false"/>
          <valueDecimal value="3.5"/>
          <valueString value="hello"/>
          <valueUnknown value="fallback-str"/>
          <item value="first"/>
          <item value="second"/>
          <item value="third"/>
        </customBlock>
      </Patient>
    </resource>
  </parameter>
</Parameters>"#;

    let parsed = from_xml(xml_in, Release::R4).expect("parse generic Patient in Parameters XML");
    let pat = &parsed["parameter"][0]["resource"];
    assert_eq!(pat["resourceType"], "Patient");
    assert_eq!(pat["id"], "pat-1");
    assert_eq!(
        pat["meta"]["profile"][0],
        "http://hl7.org/fhir/StructureDefinition/Patient"
    );
    assert!(pat["text"]["div"].as_str().unwrap().contains("Jane Doe"));
    assert_eq!(pat["contained"][0]["resourceType"], "Organization");
    assert_eq!(pat["contained"][0]["name"], "Acme Clinic");
    assert_eq!(pat["extension"][0]["valueInteger"], 42);
    assert_eq!(pat["modifierExtension"][0]["valueBoolean"], true);
    assert_eq!(pat["customBlock"]["valueInteger"], 7);
    assert_eq!(pat["customBlock"]["valueBoolean"], false);
    assert_eq!(pat["customBlock"]["valueDecimal"], 3.5);
    assert_eq!(pat["customBlock"]["valueString"], "hello");
    assert_eq!(pat["customBlock"]["valueUnknown"], "fallback-str");
    assert_eq!(
        pat["customBlock"]["item"],
        json!(["first", "second", "third"])
    );

    // Serialize back to XML (`write_generic_single` including nested resourceType, extension, div)
    // and re-parse to verify lossless round-trip!
    let xml_out = to_xml(&parsed, Release::R4).expect("serialize generic Patient back to XML");
    assert!(xml_out.contains("<Patient>"));
    assert!(xml_out.contains("<Organization>"));
    assert!(xml_out.contains("http://example.org/ext/flag"));
    assert!(xml_out.contains("Jane Doe"));

    let reparsed = from_xml(&xml_out, Release::R4).expect("re-parse round-tripped generic XML");
    assert_eq!(reparsed["parameter"][0]["resource"], *pat);

    // Error path 1: unknown attribute on generic FHIR resource root -> rejected
    let bad_attr_xml =
        r#"<Patient xmlns="http://hl7.org/fhir" bogus="1"><id value="p1"/></Patient>"#;
    let err1 = from_xml(bad_attr_xml, Release::R4).expect_err("unknown attr on generic resource");
    assert!(
        err1.to_string().contains("unknown attribute"),
        "got: {err1}"
    );

    // Error path 2: unexpected text content inside generic resource -> rejected
    let bad_text_xml =
        r#"<Patient xmlns="http://hl7.org/fhir">stray text<id value="p1"/></Patient>"#;
    let err2 = from_xml(bad_text_xml, Release::R4).expect_err("stray text in generic resource");
    assert!(
        err2.to_string()
            .contains("text where elements were expected"),
        "got: {err2}"
    );

    // Error path 3: child element in wrong XML namespace -> rejected
    let bad_ns_xml = r#"<Patient xmlns="http://hl7.org/fhir"><id xmlns="http://wrong.ns" value="p1"/></Patient>"#;
    let err3 = from_xml(bad_ns_xml, Release::R4).expect_err("wrong namespace in generic resource");
    assert!(err3.to_string().contains("FHIR namespace"), "got: {err3}");

    // Error path 4: nested JSON array inside generic resource -> rejected by `write_generic_single`
    let nested_arr = json!({
        "resourceType": "Patient",
        "bad": [[1, 2]]
    });
    let err4 = to_xml(&nested_arr, Release::R4).expect_err("nested array must fail XML encode");
    assert!(
        err4.to_string().contains("nested JSON array"),
        "got: {err4}"
    );
}
