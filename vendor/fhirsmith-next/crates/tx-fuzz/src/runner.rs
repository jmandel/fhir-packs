//! Async stateless execution runner and run-artifact writer for `tx-fuzz`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::analysis::RunSummary;
use crate::stateful::{build_case_record, send_request};
use crate::types::{CaseRecord, ComparisonResult, DiffItem, FuzzCase, HttpResponse, Tier};

/// Resolve the Rust server base URL for `case` (handling `FhirVersion::R3`/`R4`/`R5`
/// prefixes and `root_relative` / `/VCL` endpoints).
pub fn rust_endpoint_for(rust_base: &str, case: &FuzzCase) -> String {
    let trimmed = rust_base.trim_end_matches('/');
    if case.root_relative || case.path.to_ascii_lowercase().starts_with("/vcl") {
        trimmed.to_string()
    } else {
        format!("{trimmed}{}", case.release_prefix())
    }
}

/// Resolve the JS oracle base URL for `case` (normalized by `FhirVersion` slug when recognized).
pub fn js_endpoint_for(js_urls: &BTreeMap<String, String>, case: &FuzzCase) -> Option<String> {
    let key = case
        .fhir_version()
        .map(|v| v.as_str().to_string())
        .unwrap_or_else(|| {
            case.release
                .trim()
                .trim_start_matches('/')
                .to_ascii_lowercase()
        });
    js_urls
        .get(&key)
        .or_else(|| js_urls.get(&case.release))
        .map(|u| u.trim_end_matches('/').to_string())
}

/// Abort the run if this many consecutive JS oracle requests fail at the transport layer
/// (indicating the JS oracle server likely crashed or died mid-run).
pub const MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES: usize = 10;

/// One counter per JS process. A successful R4 call says nothing about R5.
#[derive(Default)]
pub struct OracleFailures(BTreeMap<String, usize>);

impl OracleFailures {
    pub fn observe(
        &mut self,
        release: &str,
        case_id: &str,
        error: Option<&str>,
    ) -> Result<(), String> {
        let Some(error) = error else {
            self.0.remove(release);
            return Ok(());
        };
        let count = self.0.entry(release.to_owned()).or_default();
        *count += 1;
        if *count >= MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES {
            return Err(format!(
                "Aborted run: {count} consecutive JS oracle transport failures on {release} (latest case '{case_id}': {error})"
            ));
        }
        Ok(())
    }
}

/// Top-level configuration for a `tx-fuzz` campaign run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunnerConfig {
    pub concurrency: usize,
    pub out_dir: PathBuf,
    pub allow_extra_properties: bool,
    pub strict_coverage: bool,
    pub fail_on_diff: bool,
    pub seed: u64,
    pub scale: usize,
    pub profile: String,
    pub upstream_order: bool,
    pub releases: Vec<String>,
}

/// Output of `execute_stateless`, explicitly tracking any failed or dropped worker tasks (C7).
#[derive(Clone, Debug, Default)]
pub struct StatelessRunOutput {
    pub records: Vec<CaseRecord>,
    pub failed_tasks: usize,
    pub dropped_tasks: usize,
}

/// Check a slice of `CaseRecord`s for `>= MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES` consecutive
/// `Tier::OracleTransportError` outcomes (used to catch mid-run JS oracle crashes in stateful
/// and concurrency suites as well).
pub fn check_consecutive_js_transport_failures(records: &[CaseRecord]) -> Result<(), String> {
    let mut failures = OracleFailures::default();
    for rec in records {
        failures.observe(
            &rec.release,
            &rec.case_id,
            (rec.tier == Tier::OracleTransportError).then_some(rec.signature.as_str()),
        )?;
    }
    Ok(())
}

/// Execute all stateless `cases` against Rust and JS servers with bounded concurrency
/// (`tokio::sync::Semaphore`), sending the Rust and JS requests in parallel for each case.
///
/// Aborts early with an `Err` if `>= MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES` consecutive
/// JS oracle transport failures occur (C3), and never silently drops failed tasks (C7).
pub async fn execute_stateless(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    cases: &[FuzzCase],
    concurrency: usize,
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Result<StatelessRunOutput, String> {
    if cases.is_empty() {
        return Ok(StatelessRunOutput::default());
    }

    let limit = concurrency.max(1);
    let sem = Arc::new(Semaphore::new(limit));
    let rust_trimmed = rust_base.trim_end_matches('/').to_string();

    let mut join_set: JoinSet<(usize, HttpResponse, HttpResponse)> = JoinSet::new();
    let mut records: Vec<Option<CaseRecord>> = vec![None; cases.len()];
    let mut failed_tasks: usize = 0;
    let mut failures = OracleFailures::default();

    for (idx, case) in cases.iter().enumerate() {
        // Acquire a concurrency permit before spawning so in-flight requests stay bounded.
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .expect("runner semaphore unexpectedly closed");

        // Drain any already-completed tasks to bound memory usage and detect oracle crashes early.
        while let Some(joined) = join_set.try_join_next() {
            if let Err(abort_err) = record_joined(
                joined,
                cases,
                compare,
                &mut records,
                &mut failed_tasks,
                &mut failures,
            ) {
                join_set.abort_all();
                return Err(abort_err);
            }
        }

        let client_c = client.clone();
        let case_c = case.clone();
        let r_ep = rust_endpoint_for(&rust_trimmed, case);
        let j_ep = js_endpoint_for(js_urls, case);

        join_set.spawn(async move {
            let _permit = permit;
            let (r_resp, j_resp) = match j_ep {
                Some(js_url) => tokio::join!(
                    send_request(&client_c, &r_ep, &case_c),
                    send_request(&client_c, &js_url, &case_c),
                ),
                None => {
                    let r = send_request(&client_c, &r_ep, &case_c).await;
                    let j = HttpResponse {
                        transport_error: Some(format!(
                            "no JS URL configured for release '{}'",
                            case_c.release
                        )),
                        ..Default::default()
                    };
                    (r, j)
                }
            };
            (idx, r_resp, j_resp)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        if let Err(abort_err) = record_joined(
            joined,
            cases,
            compare,
            &mut records,
            &mut failed_tasks,
            &mut failures,
        ) {
            join_set.abort_all();
            return Err(abort_err);
        }
    }

    // Never silently drop any task: count missing slots and synthesize explicit error records.
    let mut dropped_tasks = 0usize;
    let mut final_records = Vec::with_capacity(cases.len());
    for (idx, slot) in records.into_iter().enumerate() {
        match slot {
            Some(rec) => final_records.push(rec),
            None => {
                dropped_tasks += 1;
                let case = &cases[idx];
                eprintln!(
                    "[tx-fuzz] ERROR: stateless task for case '{}' ({} {}) was dropped/failed",
                    case.case_id, case.method, case.path
                );
                let err_cmp = ComparisonResult {
                    tier: Tier::RustServerError,
                    signature: "RUNNER_TASK_FAILED:dropped_or_panicked".to_string(),
                    key_order_exact: false,
                    content_type_exact: false,
                    diffs: vec![DiffItem {
                        path: "$".to_string(),
                        kind: "runner_task_error".to_string(),
                        rust: None,
                        js: None,
                        detail: Some(
                            "worker task panicked or was dropped before producing a result"
                                .to_string(),
                        ),
                    }],
                    oracle_issue: None,
                };
                final_records.push(build_case_record(
                    case,
                    &HttpResponse::default(),
                    &HttpResponse::default(),
                    err_cmp,
                ));
            }
        }
    }

    Ok(StatelessRunOutput {
        records: final_records,
        failed_tasks,
        dropped_tasks,
    })
}

fn record_joined(
    joined: Result<(usize, HttpResponse, HttpResponse), tokio::task::JoinError>,
    cases: &[FuzzCase],
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
    records: &mut [Option<CaseRecord>],
    failed_tasks: &mut usize,
    failures: &mut OracleFailures,
) -> Result<(), String> {
    match joined {
        Ok((idx, r_resp, j_resp)) => {
            if let Some(case) = cases.get(idx) {
                failures.observe(
                    &case.release,
                    &case.case_id,
                    j_resp.transport_error.as_deref(),
                )?;
                let cmp = compare(case, &r_resp, &j_resp);
                records[idx] = Some(build_case_record(case, &r_resp, &j_resp, cmp));
            }
            Ok(())
        }
        Err(join_err) => {
            *failed_tasks += 1;
            eprintln!("[tx-fuzz] ERROR: stateless worker task failed: {join_err}");
            Ok(())
        }
    }
}

/// Write `summary.json`, `results.json`, `diffs.json`, and `report.md` into `out_dir`.
///
/// Exact-match records (`BYTE_EXACT` and `CANONICAL_EXACT`) have `body`, `rust_body`,
/// and `js_body` stripped in `results.json` to keep output files compact, while `diffs.json`
/// links each non-exact record to its full comparison inputs.
pub fn write_run_artifacts(
    out_dir: &Path,
    summary: &RunSummary,
    records: &[CaseRecord],
) -> Result<(), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| {
        format!(
            "failed to create output directory '{}': {e}",
            out_dir.display()
        )
    })?;

    let mut sorted: Vec<&CaseRecord> = records.iter().collect();
    sorted.sort_by(|a, b| a.case_id.cmp(&b.case_id));

    let opts = crate::comparator::CompareOptions {
        js_sqlite_v2: summary.js_sqlite_v2,
        allow_extra_properties: summary.allow_extra_properties,
    };
    // Stream both reports instead of retaining a second corpus and two JSON strings.
    use serde::ser::{SerializeSeq, Serializer};
    use std::io::{BufWriter, Write};
    let output = |name: &str| {
        std::fs::File::create(out_dir.join(name))
            .map(BufWriter::new)
            .map_err(|e| format!("{name}: {e}"))
    };
    let mut results = serde_json::Serializer::pretty(output("results.json")?);
    let mut diffs = serde_json::Serializer::pretty(output("diffs.json")?);
    let mut all = results.serialize_seq(None).map_err(|e| e.to_string())?;
    let mut different = diffs.serialize_seq(None).map_err(|e| e.to_string())?;
    let replay_dir = format!("replay-{}", uuid::Uuid::new_v4());
    for (idx, r) in sorted.into_iter().enumerate() {
        let mut rec = r.clone();
        if matches!(rec.tier, Tier::ByteExact | Tier::CanonicalExact) {
            rec.body = None;
            rec.headers.clear();
            rec.rust_body = None;
            rec.js_body = None;
        } else if rec.capture.is_some() {
            std::fs::create_dir_all(out_dir.join(&replay_dir)).map_err(|e| e.to_string())?;
            rec.replay_file = Some(format!("{replay_dir}/{idx:06}.json"));
            crate::replay::save(out_dir, &rec, opts)?;
        }
        if !matches!(rec.tier, Tier::ByteExact | Tier::CanonicalExact) {
            different
                .serialize_element(&rec)
                .map_err(|e| e.to_string())?;
        }
        all.serialize_element(&rec).map_err(|e| e.to_string())?;
    }
    all.end().map_err(|e| e.to_string())?;
    different.end().map_err(|e| e.to_string())?;
    results.into_inner().flush().map_err(|e| e.to_string())?;
    diffs.into_inner().flush().map_err(|e| e.to_string())?;
    let report_md = summary.render_markdown();
    let mut summary_file = output("summary.json")?;
    serde_json::to_writer_pretty(&mut summary_file, summary).map_err(|e| e.to_string())?;
    summary_file.flush().map_err(|e| e.to_string())?;
    std::fs::write(out_dir.join("report.md"), report_md)
        .map_err(|e| format!("failed to write report.md: {e}"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparator::{CompareOptions, compare_responses};
    use crate::types::FhirVersion;

    fn make_tier_record(id: &str, tier: Tier) -> CaseRecord {
        CaseRecord {
            capture: None,
            replay_file: None,
            case_id: id.to_string(),
            family: "test".to_string(),
            subkind: "sub".to_string(),
            release: "r4".to_string(),
            method: "GET".to_string(),
            path: "/metadata".to_string(),
            tier,
            signature: tier.as_str().to_string(),
            rust_status: 200,
            js_status: 0,
            key_order_exact: false,
            content_type_exact: true,
            rust_ms: 1.0,
            js_ms: 1.0,
            oracle_issue: None,
            diffs: Vec::new(),
            body: None,
            headers: BTreeMap::new(),
            rust_body: None,
            js_body: None,
        }
    }

    #[test]
    fn successes_only_reset_their_own_release() {
        let mut failures = OracleFailures::default();
        for _ in 1..MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES {
            failures.observe("r4", "ok", None).unwrap();
            failures.observe("r5", "bad", Some("timeout")).unwrap();
        }
        failures.observe("r4", "ok", None).unwrap();
        assert!(failures.observe("r5", "bad", Some("timeout")).is_err());
    }

    #[test]
    fn test_check_consecutive_js_transport_failures_aborts_at_threshold() {
        let mut ok_recs: Vec<CaseRecord> = (0..(MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES - 1))
            .map(|i| make_tier_record(&format!("c{i}"), Tier::OracleTransportError))
            .collect();
        ok_recs.push(make_tier_record("ok", Tier::ByteExact));
        ok_recs.extend(
            (0..(MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES - 1))
                .map(|i| make_tier_record(&format!("d{i}"), Tier::OracleTransportError)),
        );
        assert!(check_consecutive_js_transport_failures(&ok_recs).is_ok());

        let bad_recs: Vec<CaseRecord> = (0..MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES)
            .map(|i| make_tier_record(&format!("e{i}"), Tier::OracleTransportError))
            .collect();
        let err = check_consecutive_js_transport_failures(&bad_recs).unwrap_err();
        assert!(err.contains("consecutive JS oracle transport failures"));
    }

    #[tokio::test]
    async fn test_execute_stateless_aborts_on_consecutive_js_transport_failures() {
        // Unconfigured JS URL triggers immediate transport_error for every JS request
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let cases: Vec<FuzzCase> = (0..(MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES + 5))
            .map(|i| FuzzCase::get(format!("c{i}"), "test", "sub", "r4", "/metadata"))
            .collect();
        let js_urls = BTreeMap::new();
        let opts = CompareOptions::strict();
        let res = execute_stateless(
            &client,
            "http://127.0.0.1:1",
            &js_urls,
            &cases,
            2,
            &|c, r, j| compare_responses(c, r, j, &opts),
        )
        .await;
        let err = res.unwrap_err();
        assert!(err.contains("consecutive JS oracle transport failures"));
    }

    #[test]
    fn test_r3_r4_r5_endpoint_routing() {
        let mut js_urls = BTreeMap::new();
        js_urls.insert("r3".to_string(), "http://127.0.0.1:19303/r3/".to_string());
        js_urls.insert("r4".to_string(), "http://127.0.0.1:19304/r4".to_string());
        js_urls.insert("r5".to_string(), "http://127.0.0.1:19305/r5".to_string());

        let r3_xml = FuzzCase {
            case_id: "stu3-xml-1".into(),
            family: "stu3_r3_deep".into(),
            subkind: "xml/expand".into(),
            release: FhirVersion::R3.as_str().into(),
            method: "POST".into(),
            path: "/ValueSet/$expand".into(),
            body: None,
            raw_body: Some(r#"<Parameters xmlns="http://hl7.org/fhir"/>"#.into()),
            headers: BTreeMap::from([
                ("Content-Type".into(), "application/fhir+xml".into()),
                ("Accept".into(), "application/fhir+xml".into()),
            ]),
            root_relative: false,
        };
        assert_eq!(
            rust_endpoint_for("http://127.0.0.1:9000/", &r3_xml),
            "http://127.0.0.1:9000/r3"
        );
        assert_eq!(
            js_endpoint_for(&js_urls, &r3_xml).as_deref(),
            Some("http://127.0.0.1:19303/r3")
        );

        let vcl = FuzzCase::get("v1", "vcl", "root", "r3", "/VCL?vcl=a").with_root_relative();
        assert_eq!(
            rust_endpoint_for("http://127.0.0.1:9000", &vcl),
            "http://127.0.0.1:9000"
        );
    }
}
