//! Invariant 5: Cold-vs-Warm Determinism & Cross-Release / Session Isolation runner.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::{find_diffs, strict_json_equal};
use crate::fhir_params::{p_bool, p_code, p_int, p_res, p_str, p_uri, param_str};
use crate::types::FuzzCase;

use super::super::client::{MetaClient, flatten_contains, parse_json_body};
use super::super::fixtures::{
    ADMIN_GENDER_VS, LOINC, SCT, fixture_flat_cs, fixture_hierarchical_cs, fixture_inactive_cs,
    fixture_multilang_cs, inline_vs_include,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{collect_conceptmap_codes, normalize_for_xml_json_cmp};

fn build_determinism_cases(releases: &[String]) -> Vec<(String, String, FuzzCase)> {
    let mut out = Vec::new();
    let flat_cs = fixture_flat_cs();
    let hier_cs = fixture_hierarchical_cs();
    let ml_cs = fixture_multilang_cs();

    for rel in releases {
        out.push((
            format!("det-{rel}-expand-inline"),
            "expand_inline".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "expand_inline",
                rel,
                "/ValueSet/$expand",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("tx-resource", flat_cs.clone()),
                        p_res("valueSet", inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-det-flat",
                            "http://example.org/fhir/CodeSystem/meta-flat",
                            None, vec![], vec![]
                        ))
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-expand-hier"),
            "expand_hier".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "expand_hier",
                rel,
                "/ValueSet/$expand",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("tx-resource", hier_cs.clone()),
                        p_res("valueSet", inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-det-hier",
                            "http://example.org/fhir/CodeSystem/meta-hier",
                            None, vec![], vec![]
                        )),
                        p_bool("excludeNested", false)
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-expand-sct"),
            "expand_snomed".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "expand_snomed",
                rel,
                "/ValueSet/$expand",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("valueSet", inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-det-sct",
                            SCT, None,
                            vec![json!({ "property": "concept", "op": "is-a", "value": "73211009" })],
                            vec![]
                        )),
                        p_int("count", 15)
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-expand-loinc"),
            "expand_loinc".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "expand_loinc",
                rel,
                "/ValueSet/$expand",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("valueSet", inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-det-loinc",
                            LOINC, None,
                            vec![json!({ "property": "CLASS", "op": "=", "value": "CHEM" })],
                            vec![]
                        )),
                        p_int("count", 15)
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-vc-multilang"),
            "validate_code_multilang".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "validate_code_multilang",
                rel,
                "/ValueSet/$validate-code",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("tx-resource", ml_cs.clone()),
                        p_res("valueSet", inline_vs_include(
                            "http://example.org/fhir/ValueSet/meta-det-ml",
                            "http://example.org/fhir/CodeSystem/meta-multilang",
                            None, vec![], vec![]
                        )),
                        p_uri("system", "http://example.org/fhir/CodeSystem/meta-multilang"),
                        p_code("code", "ML05"),
                        p_code("displayLanguage", "fr"),
                        p_str("display", "Terme Francais 05")
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-lookup-sct"),
            "lookup_snomed".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "lookup_snomed",
                rel,
                "/CodeSystem/$lookup",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_uri("system", SCT),
                        p_code("code", "73211009")
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-subsumes-sct"),
            "subsumes_snomed".to_string(),
            FuzzCase::post(
                "det",
                "metamorphic",
                "subsumes_snomed",
                rel,
                "/CodeSystem/$subsumes",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_uri("system", SCT),
                        p_code("codeA", "73211009"),
                        p_code("codeB", "44054006")
                    ]
                }),
            ),
        ));
        out.push((
            format!("det-{rel}-search-vs"),
            "search_vs".to_string(),
            FuzzCase::get(
                "det",
                "metamorphic",
                "search_vs",
                rel,
                format!("/ValueSet?url={ADMIN_GENDER_VS}"),
            ),
        ));
    }

    out
}

async fn check_cold_warm_case(
    client: &MetaClient,
    base_url: &str,
    case: &FuzzCase,
    parallel_copies: usize,
) -> Result<(), (String, Value)> {
    // 3 sequential calls (cold, warm1, warm2)
    let mut responses = Vec::with_capacity(3 + parallel_copies);
    for _ in 0..3 {
        responses.push(client.send(base_url, case).await);
    }
    // Plus concurrent calls
    let mut js = JoinSet::new();
    for _ in 0..parallel_copies {
        let c = client.clone();
        let u = base_url.to_string();
        let fc = case.clone();
        js.spawn(async move { c.send(&u, &fc).await });
    }
    while let Some(r) = js.join_next().await {
        if let Ok(resp) = r {
            responses.push(resp);
        }
    }

    let first = &responses[0];
    let first_json = parse_json_body(first).map_err(|e| (e, json!({ "status": first.status })))?;
    let first_canon = normalize_for_xml_json_cmp(&first_json, &[]);

    for (idx, resp) in responses.iter().enumerate().skip(1) {
        if resp.status != first.status {
            return Err((
                format!(
                    "non-deterministic HTTP status on attempt #{idx}: cold={} vs run={}",
                    first.status, resp.status
                ),
                json!({ "cold_status": first.status, "run_status": resp.status }),
            ));
        }
        let j = parse_json_body(resp).map_err(|e| (e, json!({ "attempt": idx })))?;
        let canon = normalize_for_xml_json_cmp(&j, &[]);
        if !strict_json_equal(&first_canon, &canon) {
            let diffs = find_diffs(&first_canon, &canon, "$", 6);
            return Err((
                format!(
                    "non-deterministic response body on attempt #{idx} ({} diff(s))",
                    diffs.len()
                ),
                json!({ "attempt": idx, "diffs": diffs }),
            ));
        }
    }
    Ok(())
}

pub(in crate::metamorphic) async fn run_determinism_and_isolation(
    client: &MetaClient,
    releases: &[String],
    scale: usize,
    seed: u64,
) -> Vec<MetaCheckResult> {
    let mut results = Vec::new();
    let parallel_copies = (3 + scale).min(6);

    // 5a. Cold-vs-warm + concurrent determinism
    let det_cases = build_determinism_cases(releases);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();
    for (cid, subkind, case) in det_cases {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&case.release);
            match check_cold_warm_case(&client, &rust_url, &case, parallel_copies).await {
                Ok(()) => Some(MetaCheckResult::pass(
                    cid,
                    InvariantKind::DeterminismIsolation,
                    format!("cold_warm_{subkind}"),
                    case.release,
                )),
                Err((msg, details)) => {
                    let js_url = client.cfg.js_release_url(&case.release);
                    let js_res = if let Some(ref ju) = js_url {
                        Some(check_cold_warm_case(&client, ju, &case, parallel_copies).await)
                    } else {
                        None
                    };
                    let mut r = MetaCheckResult::fail(
                        cid,
                        InvariantKind::DeterminismIsolation,
                        format!("cold_warm_{subkind}"),
                        case.release,
                        msg.clone(),
                        details,
                    );
                    r.js_cross_check =
                        classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                    Some(r)
                }
            }
        });
    }
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            results.push(item);
        }
    }

    // 5b. Cross-release isolation: identical canonical URL carrying release-specific codes
    if releases.len() >= 2 {
        let shared_cs_url = format!("http://example.org/fhir/CodeSystem/meta-xrel-{seed}");
        let shared_vs_url = format!("http://example.org/fhir/ValueSet/meta-xrel-{seed}");

        let make_xrel_req = |rel: &str| {
            let code = format!("ONLY-{rel}");
            let disp = format!("Release {rel} Exclusive");
            let cs = json!({
                "resourceType": "CodeSystem",
                "url": shared_cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [{ "code": code, "display": disp }]
            });
            let vs = inline_vs_include(&shared_vs_url, &shared_cs_url, None, vec![], vec![]);
            FuzzCase::post(
                "xrel",
                "metamorphic",
                "xrel_isolation",
                rel,
                "/ValueSet/$expand",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("tx-resource", cs),
                        p_res("valueSet", vs)
                    ]
                }),
            )
        };

        // Interleave across all active releases concurrently for several rounds
        let rounds = 3 * scale.max(1);
        for round in 0..rounds {
            let mut js = JoinSet::new();
            for rel in releases {
                let c = client.clone();
                let rel_owned = rel.clone();
                let u = client.cfg.rust_release_url(rel);
                let req = make_xrel_req(rel);
                js.spawn(async move {
                    let resp = c.send(&u, &req).await;
                    (rel_owned, resp)
                });
            }
            while let Some(joined) = js.join_next().await {
                if let Ok((rel, resp)) = joined {
                    let cid = format!("det-xrel-r{round}-{rel}");
                    let expected_code = format!("ONLY-{rel}");
                    match parse_json_body(&resp) {
                        Ok(v) if resp.status == 200 => {
                            let codes: Vec<String> =
                                flatten_contains(&v).into_iter().map(|c| c.code).collect();
                            if codes == vec![expected_code.clone()] {
                                results.push(MetaCheckResult::pass(
                                    cid,
                                    InvariantKind::DeterminismIsolation,
                                    "xrel_inline_isolation",
                                    rel,
                                ));
                            } else {
                                results.push(MetaCheckResult::fail(
                                    cid,
                                    InvariantKind::DeterminismIsolation,
                                    "xrel_inline_isolation",
                                    rel,
                                    format!(
                                        "cross-release leakage: expected [{expected_code}], got {codes:?}"
                                    ),
                                    json!({ "expected": expected_code, "got": codes }),
                                ));
                            }
                        }
                        Ok(v) => results.push(MetaCheckResult::fail(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "xrel_inline_isolation",
                            rel,
                            format!("HTTP {}", resp.status),
                            json!({ "body": v }),
                        )),
                        Err(e) => results.push(MetaCheckResult::fail(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "xrel_inline_isolation",
                            rel,
                            e,
                            json!({}),
                        )),
                    }
                }
            }
        }

        // Also interleave built-in canonical ValueSet URL across releases and verify each matches its own baseline!
        let builtin_url = "http://hl7.org/fhir/ValueSet/resource-types";
        let mut baselines: BTreeMap<String, Value> = BTreeMap::new();
        for rel in releases {
            let u = client.cfg.rust_release_url(rel);
            let req = FuzzCase::get(
                "xrel-builtin",
                "metamorphic",
                "xrel_builtin",
                rel,
                format!("/ValueSet/$expand?url={builtin_url}&count=15"),
            );
            let resp = client.send(&u, &req).await;
            if resp.status == 200
                && let Ok(v) = parse_json_body(&resp)
            {
                baselines.insert(rel.clone(), normalize_for_xml_json_cmp(&v, &[]));
            }
        }
        if baselines.len() >= 2 {
            let mut js = JoinSet::new();
            for round in 0..4 {
                for rel in baselines.keys() {
                    let c = client.clone();
                    let rel_owned = rel.clone();
                    let u = client.cfg.rust_release_url(rel);
                    let req = FuzzCase::get(
                        "xrel-builtin",
                        "metamorphic",
                        "xrel_builtin",
                        rel,
                        format!("/ValueSet/$expand?url={builtin_url}&count=15"),
                    );
                    js.spawn(async move {
                        let resp = c.send(&u, &req).await;
                        (round, rel_owned, resp)
                    });
                }
            }
            while let Some(joined) = js.join_next().await {
                if let Ok((round, rel, resp)) = joined {
                    let cid = format!("det-xrel-builtin-r{round}-{rel}");
                    let expected = &baselines[&rel];
                    match parse_json_body(&resp) {
                        Ok(v) if resp.status == 200 => {
                            let canon = normalize_for_xml_json_cmp(&v, &[]);
                            if strict_json_equal(expected, &canon) {
                                results.push(MetaCheckResult::pass(
                                    cid,
                                    InvariantKind::DeterminismIsolation,
                                    "xrel_builtin_isolation",
                                    rel,
                                ));
                            } else {
                                let diffs = find_diffs(expected, &canon, "$", 5);
                                results.push(MetaCheckResult::fail(
                                    cid,
                                    InvariantKind::DeterminismIsolation,
                                    "xrel_builtin_isolation",
                                    rel,
                                    format!(
                                        "built-in canonical ValueSet drifted across interleaved releases ({} diff(s))",
                                        diffs.len()
                                    ),
                                    json!({ "diffs": diffs }),
                                ));
                            }
                        }
                        _ => results.push(MetaCheckResult::fail(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "xrel_builtin_isolation",
                            rel,
                            format!("unexpected status {}", resp.status),
                            json!({}),
                        )),
                    }
                }
            }
        }
    }

    // 5c. X-Cache-Id session isolation (concurrent interleaved sessions with same canonical URL)
    for rel in releases {
        let rust_url = client.cfg.rust_release_url(rel);
        let start_session = || async {
            let r = client
                .post_params(
                    &rust_url,
                    rel,
                    "/$cache-control?mode=start",
                    vec![],
                    BTreeMap::new(),
                )
                .await;
            if r.status == 200
                && let Ok(v) = parse_json_body(&r)
            {
                param_str(&v, "cache-id").map(str::to_string)
            } else {
                None
            }
        };
        let (Some(sess_a), Some(sess_b)) = (start_session().await, start_session().await) else {
            continue;
        };
        let sess_cs_url = format!("http://example.org/fhir/CodeSystem/meta-sess-{rel}-{seed}");
        let sess_vs_url = format!("http://example.org/fhir/ValueSet/meta-sess-{rel}-{seed}");

        let make_sess_req = |cache_id: &str, token: &str| {
            let cs = json!({
                "resourceType": "CodeSystem",
                "url": sess_cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [{ "code": token, "display": format!("Session {token}") }]
            });
            let vs = inline_vs_include(&sess_vs_url, &sess_cs_url, None, vec![], vec![]);
            FuzzCase::post(
                "sess",
                "metamorphic",
                "session_isolation",
                rel,
                "/ValueSet/$expand",
                json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        p_res("tx-resource", cs),
                        p_res("valueSet", vs)
                    ]
                }),
            )
            .with_header("X-Cache-Id", cache_id)
        };

        let mut js = JoinSet::new();
        for i in 0..4 {
            for (sid, tok) in [(&sess_a, "TOK-ALPHA"), (&sess_b, "TOK-BETA")] {
                let c = client.clone();
                let u = client.cfg.rust_release_url(rel);
                let req = make_sess_req(sid, tok);
                let tok_s = tok.to_string();
                js.spawn(async move {
                    let resp = c.send(&u, &req).await;
                    (i, tok_s, resp)
                });
            }
        }
        while let Some(joined) = js.join_next().await {
            if let Ok((i, tok, resp)) = joined {
                let cid = format!("det-sess-{rel}-r{i}-{tok}");
                match parse_json_body(&resp) {
                    Ok(v) if resp.status == 200 => {
                        let codes: Vec<String> =
                            flatten_contains(&v).into_iter().map(|c| c.code).collect();
                        if codes == vec![tok.clone()] {
                            results.push(MetaCheckResult::pass(
                                cid,
                                InvariantKind::DeterminismIsolation,
                                "x_cache_id_isolation",
                                rel,
                            ));
                        } else {
                            results.push(MetaCheckResult::fail(
                                cid,
                                InvariantKind::DeterminismIsolation,
                                "x_cache_id_isolation",
                                rel,
                                format!("X-Cache-Id session leak: expected [{tok}], got {codes:?}"),
                                json!({ "expected": tok, "got": codes }),
                            ));
                        }
                    }
                    _ => results.push(MetaCheckResult::fail(
                        cid,
                        InvariantKind::DeterminismIsolation,
                        "x_cache_id_isolation",
                        rel,
                        format!("session request failed HTTP {}", resp.status),
                        json!({}),
                    )),
                }
            }
        }
    }

    // 5c2. Interleaved language & flag isolation on the exact same ValueSet (zero cache bleed)
    let ml_cs_iso = fixture_multilang_cs();
    let inact_cs_iso = fixture_inactive_cs();
    for rel in releases {
        let rust_url = client.cfg.rust_release_url(rel);
        let vs_ml = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-iso-ml",
            "http://example.org/fhir/CodeSystem/meta-multilang",
            None,
            vec![],
            vec![],
        );
        let vs_inact = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-iso-inact",
            "http://example.org/fhir/CodeSystem/meta-inactive",
            None,
            vec![],
            vec![],
        );
        let mut js = JoinSet::new();
        for round in 0..3 {
            for (lang, prefix) in [("de", "Deutscher"), ("fr", "Terme"), ("es", "Termino")] {
                let c = client.clone();
                let u = rust_url.clone();
                let rel_s = rel.clone();
                let cs_c = ml_cs_iso.clone();
                let vs_c = vs_ml.clone();
                js.spawn(async move {
                    let resp = c
                        .post_params(
                            &u,
                            &rel_s,
                            "/ValueSet/$expand",
                            vec![
                                p_res("tx-resource", cs_c),
                                p_res("valueSet", vs_c),
                                p_code("displayLanguage", lang),
                            ],
                            BTreeMap::new(),
                        )
                        .await;
                    (
                        format!("det-langiso-{rel_s}-r{round}-{lang}"),
                        rel_s,
                        prefix,
                        resp,
                    )
                });
            }
        }
        while let Some(Ok((cid, rel_s, prefix, resp))) = js.join_next().await {
            match parse_json_body(&resp) {
                Ok(v) if resp.status == 200 => {
                    let concepts = flatten_contains(&v);
                    let all_match = !concepts.is_empty()
                        && concepts
                            .iter()
                            .all(|c| c.display.as_deref().is_some_and(|d| d.starts_with(prefix)));
                    if all_match {
                        results.push(MetaCheckResult::pass(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "language_cache_isolation",
                            rel_s,
                        ));
                    } else {
                        results.push(MetaCheckResult::fail(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "language_cache_isolation",
                            rel_s,
                            format!("displayLanguage cache bleed: expected prefix '{prefix}'"),
                            json!({ "sample": concepts.first() }),
                        ));
                    }
                }
                _ => results.push(MetaCheckResult::fail(
                    cid,
                    InvariantKind::DeterminismIsolation,
                    "language_cache_isolation",
                    rel_s,
                    format!("HTTP {}", resp.status),
                    json!({}),
                )),
            }
        }

        // Interleave activeOnly=true (10 concepts) vs activeOnly=false (15 concepts)
        let mut js2 = JoinSet::new();
        for round in 0..3 {
            for (ao, expected_n) in [(true, 10usize), (false, 15usize)] {
                let c = client.clone();
                let u = rust_url.clone();
                let rel_s = rel.clone();
                let cs_c = inact_cs_iso.clone();
                let vs_c = vs_inact.clone();
                js2.spawn(async move {
                    let resp = c
                        .post_params(
                            &u,
                            &rel_s,
                            "/ValueSet/$expand",
                            vec![
                                p_res("tx-resource", cs_c),
                                p_res("valueSet", vs_c),
                                p_bool("activeOnly", ao),
                            ],
                            BTreeMap::new(),
                        )
                        .await;
                    (
                        format!("det-aoiso-{rel_s}-r{round}-{ao}"),
                        rel_s,
                        expected_n,
                        resp,
                    )
                });
            }
        }
        while let Some(Ok((cid, rel_s, expected_n, resp))) = js2.join_next().await {
            match parse_json_body(&resp) {
                Ok(v) if resp.status == 200 => {
                    let got = flatten_contains(&v).len();
                    if got == expected_n {
                        results.push(MetaCheckResult::pass(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "activeOnly_cache_isolation",
                            rel_s,
                        ));
                    } else {
                        results.push(MetaCheckResult::fail(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "activeOnly_cache_isolation",
                            rel_s,
                            format!("activeOnly cache bleed: expected {expected_n}, got {got}"),
                            json!({ "expected": expected_n, "got": got }),
                        ));
                    }
                }
                _ => results.push(MetaCheckResult::fail(
                    cid,
                    InvariantKind::DeterminismIsolation,
                    "activeOnly_cache_isolation",
                    rel_s,
                    format!("HTTP {}", resp.status),
                    json!({}),
                )),
            }
        }
    }

    // 5d. Interleaved & concurrent `$closure` session isolation
    let closure_releases: Vec<String> = releases
        .iter()
        .filter(|r| *r == "r4" || *r == "r5")
        .cloned()
        .collect();
    for rel in &closure_releases {
        let rust_url = client.cfg.rust_release_url(rel);
        let tables = [
            (
                format!("meta-clo-A-{rel}-{seed}"),
                vec!["73211009", "44054006", "46635009"], // Diabetes cluster
            ),
            (
                format!("meta-clo-B-{rel}-{seed}"),
                vec!["22298006", "57054005", "53741008"], // Ischemic heart cluster
            ),
            (
                format!("meta-clo-C-{rel}-{seed}"),
                vec!["71388002", "387713003"], // Procedure cluster
            ),
        ];

        // Initialize all 3 tables concurrently
        let mut init_js = JoinSet::new();
        for (name, _) in &tables {
            let c = client.clone();
            let u = rust_url.clone();
            let rel_s = rel.clone();
            let nm = name.clone();
            init_js.spawn(async move {
                c.post_params(
                    &u,
                    &rel_s,
                    "/$closure",
                    vec![p_str("name", &nm), p_bool("reset", true)],
                    BTreeMap::new(),
                )
                .await
            });
        }
        let mut closure_enabled = true;
        while let Some(r) = init_js.join_next().await {
            if let Ok(resp) = r
                && resp.status == 501
            {
                closure_enabled = false;
            }
        }
        if !closure_enabled {
            continue;
        }

        // Concurrently add disjoint concept sets to each table
        let mut add_js = JoinSet::new();
        for (name, codes) in &tables {
            for &code in codes {
                let c = client.clone();
                let u = rust_url.clone();
                let rel_s = rel.clone();
                let nm = name.clone();
                let code_s = code.to_string();
                add_js.spawn(async move {
                    c.post_params(
                        &u,
                        &rel_s,
                        "/$closure",
                        vec![
                            p_str("name", &nm),
                            json!({ "name": "concept", "valueCoding": { "system": SCT, "code": code_s } }),
                        ],
                        BTreeMap::new(),
                    )
                    .await
                });
            }
        }
        while add_js.join_next().await.is_some() {}

        // Replay version=0 twice on each table and verify zero cross-table leakage + replay determinism
        for (idx, (name, own_codes)) in tables.iter().enumerate() {
            let foreign_codes: BTreeSet<&str> = tables
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != idx)
                .flat_map(|(_, (_, cs))| cs.iter().copied())
                .collect();

            let r1 = client
                .post_params(
                    &rust_url,
                    rel,
                    "/$closure",
                    vec![p_str("name", name), p_str("version", "0")],
                    BTreeMap::new(),
                )
                .await;
            let r2 = client
                .post_params(
                    &rust_url,
                    rel,
                    "/$closure",
                    vec![p_str("name", name), p_str("version", "0")],
                    BTreeMap::new(),
                )
                .await;

            let cid_iso = format!("det-closure-iso-{rel}-t{idx}");
            let cid_rep = format!("det-closure-replay-{rel}-t{idx}");
            match (parse_json_body(&r1), parse_json_body(&r2)) {
                (Ok(v1), Ok(v2)) if r1.status == 200 && r2.status == 200 => {
                    let mentioned = collect_conceptmap_codes(&v1);
                    let leaked: Vec<String> = mentioned
                        .iter()
                        .filter(|c| foreign_codes.contains(c.as_str()))
                        .cloned()
                        .collect();
                    if !leaked.is_empty() {
                        results.push(MetaCheckResult::fail(
                            cid_iso,
                            InvariantKind::DeterminismIsolation,
                            "closure_session_isolation",
                            rel,
                            format!(
                                "$closure table {name} leaked foreign codes {leaked:?} (expected subset of {own_codes:?})"
                            ),
                            json!({ "table": name, "leaked": leaked, "mentioned": mentioned }),
                        ));
                    } else {
                        results.push(MetaCheckResult::pass(
                            cid_iso,
                            InvariantKind::DeterminismIsolation,
                            "closure_session_isolation",
                            rel,
                        ));
                    }

                    let c1 = normalize_for_xml_json_cmp(&v1, &[]);
                    let c2 = normalize_for_xml_json_cmp(&v2, &[]);
                    if strict_json_equal(&c1, &c2) {
                        results.push(MetaCheckResult::pass(
                            cid_rep,
                            InvariantKind::DeterminismIsolation,
                            "closure_replay_determinism",
                            rel,
                        ));
                    } else {
                        let diffs = find_diffs(&c1, &c2, "$", 5);
                        results.push(MetaCheckResult::fail(
                            cid_rep,
                            InvariantKind::DeterminismIsolation,
                            "closure_replay_determinism",
                            rel,
                            format!(
                                "$closure version=0 replay non-deterministic ({} diffs)",
                                diffs.len()
                            ),
                            json!({ "diffs": diffs }),
                        ));
                    }
                }
                _ => {
                    results.push(MetaCheckResult::fail(
                        cid_iso,
                        InvariantKind::DeterminismIsolation,
                        "closure_session_isolation",
                        rel,
                        format!(
                            "$closure version=0 failed: statuses {}, {}",
                            r1.status, r2.status
                        ),
                        json!({}),
                    ));
                }
            }
        }
    }

    // 5e. Cross-release `$closure` table format translation (`/r4` -> `/r5` resync)
    // Closure tables are intentionally shared across `/r4` and `/r5` (matching upstream
    // `closure-store.js`), so initializing+adding on `/r4` and resyncing `version=0` on `/r5`
    // MUST emit valid R5 `ConceptMap` (`relationship`, NOT R4 `equivalence`) in both JSON and XML.
    if closure_releases.iter().any(|r| r == "r4") && closure_releases.iter().any(|r| r == "r5") {
        let shared_name = format!("meta-clo-xrel-fmt-{seed}");
        let r4_url = client.cfg.rust_release_url("r4");
        let r5_url = client.cfg.rust_release_url("r5");
        let i4 = client
            .post_params(
                &r4_url,
                "r4",
                "/$closure",
                vec![p_str("name", &shared_name), p_bool("reset", true)],
                BTreeMap::new(),
            )
            .await;
        if i4.status == 200 {
            let _ = client
                .post_params(
                    &r4_url,
                    "r4",
                    "/$closure",
                    vec![
                        p_str("name", &shared_name),
                        json!({ "name": "concept", "valueCoding": { "system": SCT, "code": "73211009" } }),
                        json!({ "name": "concept", "valueCoding": { "system": SCT, "code": "44054006" } }),
                    ],
                    BTreeMap::new(),
                )
                .await;
            let rep5 = client
                .post_params(
                    &r5_url,
                    "r5",
                    "/$closure",
                    vec![p_str("name", &shared_name), p_str("version", "0")],
                    BTreeMap::new(),
                )
                .await;
            let cid = "det-closure-xrel-r4-to-r5-format".to_string();
            match parse_json_body(&rep5) {
                Ok(v) if rep5.status == 200 => {
                    let s = v.to_string();
                    if s.contains("\"relationship\"") && !s.contains("\"equivalence\"") {
                        results.push(MetaCheckResult::pass(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "closure_xrel_r4_to_r5_format",
                            "r5",
                        ));
                    } else {
                        results.push(MetaCheckResult::fail(
                            cid,
                            InvariantKind::DeterminismIsolation,
                            "closure_xrel_r4_to_r5_format",
                            "r5",
                            "R5 $closure resync of R4 table did not emit R5 relationship / leaked R4 equivalence",
                            json!({ "body": v }),
                        ));
                    }
                }
                _ => results.push(MetaCheckResult::fail(
                    cid,
                    InvariantKind::DeterminismIsolation,
                    "closure_xrel_r4_to_r5_format",
                    "r5",
                    format!("R5 $closure resync returned HTTP {}", rep5.status),
                    json!({}),
                )),
            }
        }
    }

    results
}
