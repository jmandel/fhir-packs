//! Invariant 9: `$closure` Batching-Order Invariance runner.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::truncate_chars;
use crate::fhir_params::{p_bool, p_str};
use crate::types::{FuzzCorpus, Rng};

use super::super::client::{MetaClient, parse_json_body};
use super::super::fixtures::{ACT_CODE, ADMIN_GENDER, ROLE_CODE, SCT};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{
    ClosureEdge, extract_closure_edges, make_shuffled_batches, verify_closure_order_invariance,
};

#[derive(Clone, Debug)]
struct ClosureOrderCase {
    id: String,
    subkind: String,
    release: String,
    concepts: Vec<(String, String)>,
    seed: u64,
}

fn build_closure_order_cases(
    releases: &[String],
    corpus: &FuzzCorpus,
    seed: u64,
) -> Vec<ClosureOrderCase> {
    let mut cases = Vec::new();
    let has_sct = corpus.by_system.contains_key(SCT);

    for (idx, rel) in releases.iter().enumerate() {
        let rel_seed = seed.wrapping_add((idx as u64 + 1) * 7919);

        // 1. THO v3-ActCode multi-level hierarchy + siblings + unrelated branch
        cases.push(ClosureOrderCase {
            id: format!("clo-order-{rel}-tho-actcode"),
            subkind: "tho_actcode_hierarchy".to_string(),
            release: rel.clone(),
            concepts: vec![
                (ACT_CODE.to_string(), "_ActEncounterCode".to_string()),
                (ACT_CODE.to_string(), "IMP".to_string()),
                (ACT_CODE.to_string(), "ACUTE".to_string()),
                (ACT_CODE.to_string(), "NONAC".to_string()),
                (ACT_CODE.to_string(), "AMB".to_string()),
                (ACT_CODE.to_string(), "EMER".to_string()),
                (ACT_CODE.to_string(), "_ActAccountCode".to_string()),
                (ACT_CODE.to_string(), "ACCTRECEIVABLE".to_string()),
            ],
            seed: rel_seed ^ 0x1111,
        });

        // 2. THO v3-RoleCode hierarchy
        cases.push(ClosureOrderCase {
            id: format!("clo-order-{rel}-tho-rolecode"),
            subkind: "tho_rolecode_hierarchy".to_string(),
            release: rel.clone(),
            concepts: vec![
                (
                    ROLE_CODE.to_string(),
                    "_PersonalRelationshipRoleType".to_string(),
                ),
                (ROLE_CODE.to_string(), "FAMMEMB".to_string()),
                (ROLE_CODE.to_string(), "CHILD".to_string()),
                (ROLE_CODE.to_string(), "SON".to_string()),
                (ROLE_CODE.to_string(), "DAU".to_string()),
                (ROLE_CODE.to_string(), "PRN".to_string()),
                (ROLE_CODE.to_string(), "MTH".to_string()),
            ],
            seed: rel_seed ^ 0x2222,
        });

        // 3. SNOMED CT multi-level & diamond hierarchy + duplicates
        if has_sct {
            cases.push(ClosureOrderCase {
                id: format!("clo-order-{rel}-snomed-diabetes"),
                subkind: "snomed_hierarchy".to_string(),
                release: rel.clone(),
                concepts: vec![
                    (SCT.to_string(), "64572001".to_string()),  // Disease
                    (SCT.to_string(), "73211009".to_string()),  // Diabetes mellitus
                    (SCT.to_string(), "44054006".to_string()),  // Type 2 diabetes mellitus
                    (SCT.to_string(), "46635009".to_string()),  // Type 1 diabetes mellitus
                    (SCT.to_string(), "38341003".to_string()),  // Hypertensive disorder
                    (SCT.to_string(), "59621000".to_string()),  // Essential hypertension
                    (SCT.to_string(), "195967001".to_string()), // Asthma
                    (SCT.to_string(), "44054006".to_string()),  // Intentional duplicate
                ],
                seed: rel_seed ^ 0x3333,
            });

            // 4. Multi-system mixed closure (SNOMED + THO ActCode + UCUM)
            cases.push(ClosureOrderCase {
                id: format!("clo-order-{rel}-multisystem"),
                subkind: "multisystem_mixed".to_string(),
                release: rel.clone(),
                concepts: vec![
                    (SCT.to_string(), "73211009".to_string()),
                    (SCT.to_string(), "44054006".to_string()),
                    (ACT_CODE.to_string(), "_ActEncounterCode".to_string()),
                    (ACT_CODE.to_string(), "IMP".to_string()),
                    (ACT_CODE.to_string(), "ACUTE".to_string()),
                    (ADMIN_GENDER.to_string(), "male".to_string()),
                    (ADMIN_GENDER.to_string(), "female".to_string()),
                ],
                seed: rel_seed ^ 0x4444,
            });
        }
    }

    cases
}

async fn execute_closure_schedule(
    client: &MetaClient,
    base_url: &str,
    release: &str,
    table_name: &str,
    batches: &[Vec<(String, String)>],
) -> Result<(BTreeSet<ClosureEdge>, BTreeSet<ClosureEdge>), (String, Value)> {
    // 1. Initialize/reset table
    let init = client
        .post_params(
            base_url,
            release,
            "/$closure",
            vec![p_str("name", table_name), p_bool("reset", true)],
            BTreeMap::new(),
        )
        .await;
    if let Some(ref e) = init.transport_error {
        return Err((format!("$closure init transport error: {e}"), json!({})));
    }
    if init.status != 200 {
        return Err((
            format!("$closure init returned HTTP {}", init.status),
            json!({ "status": init.status, "body": truncate_chars(&init.raw_body, 300) }),
        ));
    }

    // 2. Submit batches sequentially and collect union of incremental deltas
    let mut delta_union: BTreeSet<ClosureEdge> = BTreeSet::new();
    for (b_idx, batch) in batches.iter().enumerate() {
        let mut params = vec![p_str("name", table_name)];
        for (sys, code) in batch {
            params.push(json!({
                "name": "concept",
                "valueCoding": { "system": sys, "code": code }
            }));
        }
        let resp = client
            .post_params(base_url, release, "/$closure", params, BTreeMap::new())
            .await;
        if let Some(ref e) = resp.transport_error {
            return Err((
                format!("$closure batch[{b_idx}] transport error: {e}"),
                json!({}),
            ));
        }
        if resp.status != 200 {
            return Err((
                format!("$closure batch[{b_idx}] returned HTTP {}", resp.status),
                json!({ "status": resp.status, "body": truncate_chars(&resp.raw_body, 300) }),
            ));
        }
        let cm = parse_json_body(&resp).map_err(|e| {
            (
                format!("$closure batch[{b_idx}] JSON error: {e}"),
                json!({}),
            )
        })?;
        let edges = extract_closure_edges(&cm).map_err(|e| (e, json!({ "body": cm })))?;
        delta_union.extend(edges);
    }

    // 3. Full resync via version=0
    let resync = client
        .post_params(
            base_url,
            release,
            "/$closure",
            vec![p_str("name", table_name), p_str("version", "0")],
            BTreeMap::new(),
        )
        .await;
    if let Some(ref e) = resync.transport_error {
        return Err((format!("$closure resync transport error: {e}"), json!({})));
    }
    if resync.status != 200 {
        return Err((
            format!("$closure resync returned HTTP {}", resync.status),
            json!({ "status": resync.status, "body": truncate_chars(&resync.raw_body, 300) }),
        ));
    }
    let resync_cm = parse_json_body(&resync)
        .map_err(|e| (format!("$closure resync JSON error: {e}"), json!({})))?;
    let resync_edges =
        extract_closure_edges(&resync_cm).map_err(|e| (e, json!({ "body": resync_cm })))?;

    Ok((resync_edges, delta_union))
}

async fn run_one_closure_order_on_server(
    client: &MetaClient,
    base_url: &str,
    case: &ClosureOrderCase,
    tag: &str,
) -> Result<(), (String, Value)> {
    let mut rng = Rng::seed(case.seed);
    let one_by_one: Vec<Vec<(String, String)>> =
        case.concepts.iter().map(|c| vec![c.clone()]).collect();
    let single_batch: Vec<Vec<(String, String)>> = vec![case.concepts.clone()];
    let shuffled = make_shuffled_batches(&case.concepts, &mut rng);
    let reverse: Vec<Vec<(String, String)>> = case
        .concepts
        .iter()
        .rev()
        .map(|c| vec![c.clone()])
        .collect();

    let pfx = format!("meta-co-{}-{tag}-{}", case.id, case.seed % 100_000);
    let t_one = format!("{pfx}-1");
    let t_batch = format!("{pfx}-b");
    let t_shuf = format!("{pfx}-s");
    let t_rev = format!("{pfx}-r");
    let ((r_one, d_one), (r_single, _d_single), (r_shuf, d_shuf), (r_rev, _d_rev)) = tokio::try_join!(
        execute_closure_schedule(client, base_url, &case.release, &t_one, &one_by_one),
        execute_closure_schedule(client, base_url, &case.release, &t_batch, &single_batch),
        execute_closure_schedule(client, base_url, &case.release, &t_shuf, &shuffled),
        execute_closure_schedule(client, base_url, &case.release, &t_rev, &reverse),
    )?;

    verify_closure_order_invariance(&r_one, &d_one, &r_single, &r_shuf, &d_shuf, &r_rev).map_err(
        |e| {
            (
                e,
                json!({
                    "one_by_one_count": r_one.len(),
                    "single_batch_count": r_single.len(),
                    "shuffled_count": r_shuf.len(),
                    "reverse_count": r_rev.len(),
                }),
            )
        },
    )
}

pub(in crate::metamorphic) async fn run_closure_order_invariance(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
    seed: u64,
) -> Vec<MetaCheckResult> {
    // Probe whether $closure is enabled on each active release (skip HTTP 501)
    let mut enabled_releases = Vec::new();
    for rel in releases {
        let rust_url = client.cfg.rust_release_url(rel);
        let probe = client
            .post_params(
                &rust_url,
                rel,
                "/$closure",
                vec![
                    p_str("name", format!("meta-co-probe-{rel}-{}", seed % 10_000)),
                    p_bool("reset", true),
                ],
                BTreeMap::new(),
            )
            .await;
        if probe.status != 501 {
            enabled_releases.push(rel.clone());
        }
    }

    let cases = build_closure_order_cases(&enabled_releases, corpus, seed);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for case in cases {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&case.release);
            let js_url = client.cfg.js_release_url(&case.release);
            match run_one_closure_order_on_server(&client, &rust_url, &case, "r").await {
                Ok(()) => Some(MetaCheckResult::pass(
                    case.id,
                    InvariantKind::ClosureOrderInvariance,
                    case.subkind,
                    case.release,
                )),
                Err((msg, details)) => {
                    let js_res = if let Some(ref ju) = js_url {
                        Some(run_one_closure_order_on_server(&client, ju, &case, "j").await)
                    } else {
                        None
                    };
                    let mut r = MetaCheckResult::fail(
                        case.id,
                        InvariantKind::ClosureOrderInvariance,
                        case.subkind,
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

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            results.push(item);
        }
    }
    results
}
