//! Concurrency, stateful contention, cache-isolation, and adversarial latency stress runner
//! (`tx-fuzz stress`) for `fhirsmith-next` (Rust) and upstream `FHIRsmith` (JS).
//!
//! Executes 4 stress phases with per-request latency histograms (p50/p95/p99/max),
//! per-request watchdog timeouts, HTTP 5xx / transport-error tracking, and Linux
//! `/proc/<pid>/status` `VmRSS` memory sampling:
//!   1. **Phase 1 — Parallel `$closure` Mutation Storm**: disjoint per-worker tables plus
//!      shared-table concurrent mutation & `version=0` replay contention.
//!   2. **Phase 2 — Concurrent Determinism & Heavy Mix Storm**: single-threaded golden
//!      baselines (with Rust-vs-JS `compare_responses`), followed by concurrent shuffled
//!      storms asserting strict per-request determinism on Rust.
//!   3. **Phase 3 — Cross-Request `tx-resource` Session & Cache Churn**: concurrent workers
//!      defining the same canonical CodeSystem/ValueSet URLs with distinct worker-specific
//!      codes/displays across omitted, unique, shared-unsealed, and shared-sealed
//!      `X-Cache-Id` headers, asserting zero cross-worker cache bleed.
//!   4. **Phase 4 — Adversarial Pathological Latency & Crash Watchdog**: deeply nested
//!      ECL/VCL parens, 5-hop ValueSet cycles, huge counts/offsets/codes, escaped control
//!      strings, invalid/catastrophic regexes, plus a post-storm health probe.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Barrier;

use crate::comparator::{
    CompareOptions, canonicalize_value, compare_responses, detect_duplicate_json_keys, find_diffs,
    mask_raw_text, strict_json_equal,
};
use crate::sampler::sample_corpus;
use crate::server_pair::{
    RunningServers, ServerPairConfig, default_fuzz_out_dir, default_js_root, default_rust_bin,
    matched_editions,
};
use crate::stateful::send_request;
use crate::types::{FuzzCase, FuzzCorpus, HttpResponse, Rng, Tier};

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
const ADMIN_GENDER: &str = "http://hl7.org/fhir/administrative-gender";
const ADMIN_GENDER_VS: &str = "http://hl7.org/fhir/ValueSet/administrative-gender";
const ACT_CODE: &str = "http://terminology.hl7.org/CodeSystem/v3-ActCode";

pub const STRESS_SHARED_CS_URL: &str = "http://example.org/fhir/CodeSystem/stress-shared-cs";
pub const STRESS_SHARED_VS_URL: &str = "http://example.org/fhir/ValueSet/stress-shared-vs";

const MAX_FAILURE_SAMPLES_PER_PHASE: usize = 40;

// ---------------------------------------------------------------------------
// Public configuration & report types
// ---------------------------------------------------------------------------

/// CLI / programmatic configuration for `tx-fuzz stress`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StressConfig {
    pub out_dir: PathBuf,
    pub seed: u64,
    pub workers: usize,
    pub rounds: usize,
    pub timeout_ms: u64,
    pub releases: Vec<String>,
    #[serde(default)]
    pub include_r3: bool,
    pub profile: String,
    #[serde(default)]
    pub port_base: Option<u16>,
    pub rust_bin: PathBuf,
    pub js_root: PathBuf,
    pub js_sqlite_v2: bool,
    pub non_english_editions: bool,
    pub rust_only: bool,
}

impl StressConfig {
    /// Deduplicated release list including `"r3"` when `include_r3` is enabled.
    pub fn effective_releases(&self) -> Vec<String> {
        let mut out = Vec::new();
        for rel in &self.releases {
            let norm = rel.trim().to_ascii_lowercase();
            if !norm.is_empty() && !out.contains(&norm) {
                out.push(norm);
            }
        }
        if self.include_r3 && !out.iter().any(|r| r == "r3") {
            out.push("r3".to_string());
        }
        out
    }
}

impl Default for StressConfig {
    fn default() -> Self {
        Self {
            out_dir: default_fuzz_out_dir("stress-run"),
            seed: 20261206,
            workers: 16,
            rounds: 3,
            timeout_ms: 15_000,
            releases: vec!["r4".to_string(), "r5".to_string()],
            include_r3: false,
            profile: "full".to_string(),
            port_base: None,
            rust_bin: default_rust_bin(),
            js_root: default_js_root(),
            js_sqlite_v2: false,
            non_english_editions: false,
            rust_only: false,
        }
    }
}

/// Latency distribution summary in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LatencyStats {
    pub count: usize,
    pub min_ms: f64,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
}

/// Process resident set size (VmRSS) snapshot across a phase window, in MiB.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RssSummary {
    pub before_mb: Option<f64>,
    pub peak_mb: Option<f64>,
    pub after_mb: Option<f64>,
    pub delta_mb: Option<f64>,
    pub samples: usize,
}

/// Captured diagnostic record for one stress failure or unexplained diff.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FailureSample {
    pub target: String,
    pub kind: String,
    pub case_id: String,
    pub release: String,
    pub status: u16,
    pub elapsed_ms: f64,
    pub detail: String,
}

/// Metrics and diagnostic results for one stress phase.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PhaseReport {
    pub phase: String,
    pub description: String,
    pub elapsed_sec: f64,
    pub rust_requests: usize,
    pub js_requests: usize,
    pub rust_5xx: usize,
    pub js_5xx: usize,
    pub rust_timeouts: usize,
    pub js_timeouts: usize,
    pub rust_transport_errors: usize,
    pub js_transport_errors: usize,
    pub rust_schema_errors: usize,
    pub js_schema_errors: usize,
    pub determinism_mismatches: usize,
    pub js_determinism_mismatches: usize,
    pub cache_bleed_errors: usize,
    pub js_cache_bleed_errors: usize,
    pub differential_total: usize,
    pub differential_unexplained: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub differential_tiers: BTreeMap<String, usize>,
    pub rust_latency: LatencyStats,
    pub js_latency: LatencyStats,
    pub rust_rss: RssSummary,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub js_rss: BTreeMap<String, RssSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_samples: Vec<FailureSample>,
}

/// Complete stress-run summary serialized to `stress-summary.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StressSummary {
    pub passed: bool,
    pub config: StressConfig,
    pub total_elapsed_sec: f64,
    pub rust_requests: usize,
    pub js_requests: usize,
    pub rust_5xx: usize,
    pub js_5xx: usize,
    pub rust_timeouts: usize,
    pub js_timeouts: usize,
    pub rust_transport_errors: usize,
    pub js_transport_errors: usize,
    pub rust_schema_errors: usize,
    pub js_schema_errors: usize,
    pub determinism_mismatches: usize,
    pub js_determinism_mismatches: usize,
    pub cache_bleed_errors: usize,
    pub js_cache_bleed_errors: usize,
    pub differential_unexplained: usize,
    pub rust_latency: LatencyStats,
    pub js_latency: LatencyStats,
    pub rust_peak_rss_mb: Option<f64>,
    pub js_peak_rss_mb: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub js_peak_rss_by_release_mb: BTreeMap<String, f64>,
    pub health_probe_ok: bool,
    pub phases: Vec<PhaseReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_reasons: Vec<String>,
}

// ---------------------------------------------------------------------------
// Pure helpers: RSS parsing, latency percentiles, determinism & cache-bleed checks
// ---------------------------------------------------------------------------

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Parse `VmRSS:` in kilobytes from Linux `/proc/<pid>/status` text.
pub fn parse_proc_status_vm_rss_kb(status_text: &str) -> Option<u64> {
    for line in status_text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let token = rest.split_whitespace().next()?;
            return token.parse::<u64>().ok();
        }
    }
    None
}

/// Read resident set size (`VmRSS`) in MiB for `pid` via `/proc/<pid>/status`.
pub fn read_process_rss_mb(pid: u32) -> Option<f64> {
    if pid == 0 {
        return None;
    }
    let path = format!("/proc/{pid}/status");
    let text = fs::read_to_string(path).ok()?;
    let kb = parse_proc_status_vm_rss_kb(&text)?;
    Some(round2(kb as f64 / 1024.0))
}

/// Compute percentile `pct` in `[0.0, 100.0]` on a pre-sorted non-NaN slice using linear
/// interpolation between adjacent ranks. Returns `0.0` for an empty slice.
pub fn compute_percentile(sorted: &[f64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return round2(sorted[0]);
    }
    let clamped = pct.clamp(0.0, 100.0);
    let rank = (clamped / 100.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    let frac = rank - lo as f64;
    let val = sorted[lo] + frac * (sorted[hi] - sorted[lo]);
    round2(val)
}

/// Compute latency summary statistics (count, min, mean, p50, p95, p99, max) in ms.
pub fn compute_latency_stats(samples: &[f64]) -> LatencyStats {
    if samples.is_empty() {
        return LatencyStats::default();
    }
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return LatencyStats::default();
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let sum: f64 = sorted.iter().sum();
    let mean = sum / sorted.len() as f64;
    LatencyStats {
        count: sorted.len(),
        min_ms: round2(sorted[0]),
        mean_ms: round2(mean),
        p50_ms: compute_percentile(&sorted, 50.0),
        p95_ms: compute_percentile(&sorted, 95.0),
        p99_ms: compute_percentile(&sorted, 99.0),
        max_ms: round2(*sorted.last().unwrap_or(&0.0)),
    }
}

fn mask_xml_dynamic(raw: &str) -> String {
    static XML_UUID_URN: OnceLock<Regex> = OnceLock::new();
    static XML_TS: OnceLock<Regex> = OnceLock::new();
    static XML_LAST_UPD: OnceLock<Regex> = OnceLock::new();
    static XML_DATE: OnceLock<Regex> = OnceLock::new();
    static XML_UUID_ID: OnceLock<Regex> = OnceLock::new();

    let r_uuid_urn = XML_UUID_URN.get_or_init(|| {
        Regex::new(r#"<identifier\s+value="urn:uuid:[^"]+"\s*/?>"#).expect("valid regex")
    });
    let r_ts = XML_TS
        .get_or_init(|| Regex::new(r#"<timestamp\s+value="[^"]+"\s*/?>"#).expect("valid regex"));
    let r_lu = XML_LAST_UPD
        .get_or_init(|| Regex::new(r#"<lastUpdated\s+value="[^"]+"\s*/?>"#).expect("valid regex"));
    let r_date =
        XML_DATE.get_or_init(|| Regex::new(r#"<date\s+value="[^"]+"\s*/?>"#).expect("valid regex"));
    let r_id = XML_UUID_ID.get_or_init(|| {
        Regex::new(r#"<id\s+value="[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"\s*/?>"#)
            .expect("valid regex")
    });

    let s = r_uuid_urn.replace_all(raw, r#"<identifier value="<UUID_URN>"/>"#);
    let s = r_ts.replace_all(&s, r#"<timestamp value="<TIMESTAMP>"/>"#);
    let s = r_lu.replace_all(&s, r#"<lastUpdated value="<TIMESTAMP>"/>"#);
    let s = r_date.replace_all(&s, r#"<date value="<TIMESTAMP>"/>"#);
    r_id.replace_all(&s, r#"<id value="<UUID>"/>"#).into_owned()
}

/// Check concurrency determinism between a single-threaded golden `baseline` and a
/// concurrent `actual` HTTP response on the same server.
///
/// Compares status code, rejects duplicate JSON keys, and compares dynamic-masked JSON
/// (`canonicalize_value` + `strict_json_equal`) or dynamic-masked XML/raw text for non-JSON payloads.
pub fn check_determinism(baseline: &HttpResponse, actual: &HttpResponse) -> Result<(), String> {
    if actual.transport_error.is_some() {
        return Err(format!(
            "transport error on concurrent response: {:?}",
            actual.transport_error
        ));
    }
    if baseline.status != actual.status {
        return Err(format!(
            "status mismatch: baseline={} actual={}",
            baseline.status, actual.status
        ));
    }
    let dup_keys = detect_duplicate_json_keys(&actual.raw_body);
    if !dup_keys.is_empty() {
        return Err(format!(
            "duplicate JSON keys in concurrent response: {}",
            dup_keys.join(", ")
        ));
    }

    match (
        serde_json::from_str::<Value>(&baseline.raw_body),
        serde_json::from_str::<Value>(&actual.raw_body),
    ) {
        (Ok(base_val), Ok(act_val)) => {
            let mask_r3_term_date = |mut v: Value| -> Value {
                if v.get("resourceType").and_then(Value::as_str) == Some("Parameters")
                    && let Some(params) = v
                        .as_object_mut()
                        .and_then(|m| m.get_mut("parameter"))
                        .and_then(Value::as_array_mut)
                {
                    for p in params {
                        if p.get("name").and_then(Value::as_str) == Some("date")
                            && p.get("valueDateTime").and_then(Value::as_str).is_some()
                        {
                            p["valueDateTime"] = Value::String("<TIMESTAMP>".to_string());
                        }
                    }
                }
                v
            };
            let norm_base = canonicalize_value(&mask_r3_term_date(base_val));
            let norm_act = canonicalize_value(&mask_r3_term_date(act_val));
            if strict_json_equal(&norm_base, &norm_act) {
                Ok(())
            } else {
                let diffs = find_diffs(&norm_act, &norm_base, "$", 5);
                let summary: Vec<String> = diffs
                    .iter()
                    .map(|d| format!("{} ({})", d.path, d.kind))
                    .collect();
                Err(format!(
                    "JSON body diverged from baseline ({} diff(s)): {}",
                    diffs.len(),
                    summary.join("; ")
                ))
            }
        }
        (Err(_), Err(_)) => {
            let base_masked = mask_raw_text(&mask_xml_dynamic(&baseline.raw_body));
            let act_masked = mask_raw_text(&mask_xml_dynamic(&actual.raw_body));
            if base_masked == act_masked {
                Ok(())
            } else {
                Err("non-JSON response body diverged from baseline".to_string())
            }
        }
        (Ok(_), Err(e)) => Err(format!(
            "baseline was valid JSON but concurrent response was invalid JSON: {e}"
        )),
        (Err(_), Ok(_)) => {
            Err("baseline was non-JSON but concurrent response was valid JSON".to_string())
        }
    }
}

/// Specific violation detected by the Phase 3 cross-request cache-bleed checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheBleedViolation {
    UnexpectedStatus {
        expected: u16,
        actual: u16,
    },
    InvalidJson(String),
    ForeignWorkerLeak {
        own_worker: usize,
        foreign_token: String,
    },
    MissingOwnCode {
        expected_code: String,
    },
    WrongDisplay {
        expected_display: String,
        actual_display: Option<String>,
    },
    WrongValidationResult {
        expected: bool,
        actual: Option<bool>,
    },
}

impl std::fmt::Display for CacheBleedViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnexpectedStatus { expected, actual } => {
                write!(f, "expected HTTP {expected}, got HTTP {actual}")
            }
            Self::InvalidJson(err) => write!(f, "invalid JSON body: {err}"),
            Self::ForeignWorkerLeak {
                own_worker,
                foreign_token,
            } => write!(
                f,
                "worker {own_worker} saw foreign worker token `{foreign_token}`"
            ),
            Self::MissingOwnCode { expected_code } => {
                write!(f, "missing expected own code `{expected_code}`")
            }
            Self::WrongDisplay {
                expected_display,
                actual_display,
            } => write!(
                f,
                "expected display `{expected_display}`, got `{}`",
                actual_display.as_deref().unwrap_or("<none>")
            ),
            Self::WrongValidationResult { expected, actual } => {
                write!(f, "expected validation result={expected}, got {:?}", actual)
            }
        }
    }
}

/// Scan `raw_body` for any Phase 3 worker marker (`code-w<N>-` or `Worker <N> `) belonging
/// to a worker `N != own_worker`. Optionally skips an explicitly probed foreign code token.
pub fn find_foreign_worker_leak(
    raw_body: &str,
    own_worker: usize,
    allowed_probed_code: Option<&str>,
) -> Option<String> {
    let scrubbed = match allowed_probed_code {
        Some(tok) if !tok.is_empty() => raw_body.replace(tok, "<PROBED_CODE>"),
        _ => raw_body.to_string(),
    };
    for prefix in ["code-w", "Worker "] {
        let mut rest = scrubbed.as_str();
        while let Some(idx) = rest.find(prefix) {
            let after = &rest[idx + prefix.len()..];
            let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_len > 0 {
                let digits = &after[..digits_len];
                let tail = &after[digits_len..];
                let valid_delim = (prefix == "code-w" && tail.starts_with('-'))
                    || (prefix == "Worker " && tail.starts_with(' '));
                if valid_delim
                    && let Ok(found_worker) = digits.parse::<usize>()
                    && found_worker != own_worker
                {
                    let end = (digits_len + 16).min(after.len());
                    let snippet = &after[..end];
                    return Some(format!("{prefix}{snippet}"));
                }
            }
            rest = &rest[idx + prefix.len()..];
        }
    }
    None
}

/// Verify a Phase 3 `$expand` response for `own_worker`:
/// - HTTP 200 valid JSON `ValueSet`
/// - Zero foreign worker codes/displays leaked anywhere in the response
/// - Every expected `(code, display)` for `own_worker` is present in `expansion.contains`.
pub fn check_expand_cache_bleed(
    resp: &HttpResponse,
    own_worker: usize,
    expected_codes: &[(&str, &str)],
) -> Vec<CacheBleedViolation> {
    let mut violations = Vec::new();
    if resp.status != 200 {
        violations.push(CacheBleedViolation::UnexpectedStatus {
            expected: 200,
            actual: resp.status,
        });
        return violations;
    }
    if let Some(tok) = find_foreign_worker_leak(&resp.raw_body, own_worker, None) {
        violations.push(CacheBleedViolation::ForeignWorkerLeak {
            own_worker,
            foreign_token: tok,
        });
    }
    let doc: Value = match serde_json::from_str(&resp.raw_body) {
        Ok(v) => v,
        Err(e) => {
            violations.push(CacheBleedViolation::InvalidJson(e.to_string()));
            return violations;
        }
    };
    let contains = doc
        .get("expansion")
        .and_then(|e| e.get("contains"))
        .and_then(Value::as_array);
    let Some(items) = contains else {
        for (code, _) in expected_codes {
            violations.push(CacheBleedViolation::MissingOwnCode {
                expected_code: (*code).to_string(),
            });
        }
        return violations;
    };
    for (exp_code, exp_disp) in expected_codes {
        let found = items
            .iter()
            .find(|c| c.get("code").and_then(Value::as_str) == Some(*exp_code));
        match found {
            None => violations.push(CacheBleedViolation::MissingOwnCode {
                expected_code: (*exp_code).to_string(),
            }),
            Some(entry) => {
                let actual_disp = entry.get("display").and_then(Value::as_str);
                if actual_disp != Some(*exp_disp) {
                    violations.push(CacheBleedViolation::WrongDisplay {
                        expected_display: (*exp_disp).to_string(),
                        actual_display: actual_disp.map(ToOwned::to_owned),
                    });
                }
            }
        }
    }
    violations
}

/// Verify a Phase 3 positive `$validate-code` response for `own_worker`'s own code:
/// - HTTP 200 valid JSON `Parameters`
/// - `result == true` and `display == expected_display`
/// - Zero foreign worker tokens leaked anywhere in the response.
pub fn check_validate_positive_cache_bleed(
    resp: &HttpResponse,
    own_worker: usize,
    expected_display: &str,
) -> Vec<CacheBleedViolation> {
    let mut violations = Vec::new();
    if resp.status != 200 {
        violations.push(CacheBleedViolation::UnexpectedStatus {
            expected: 200,
            actual: resp.status,
        });
        return violations;
    }
    if let Some(tok) = find_foreign_worker_leak(&resp.raw_body, own_worker, None) {
        violations.push(CacheBleedViolation::ForeignWorkerLeak {
            own_worker,
            foreign_token: tok,
        });
    }
    let doc: Value = match serde_json::from_str(&resp.raw_body) {
        Ok(v) => v,
        Err(e) => {
            violations.push(CacheBleedViolation::InvalidJson(e.to_string()));
            return violations;
        }
    };
    let result = param_bool(&doc, "result");
    if result != Some(true) {
        violations.push(CacheBleedViolation::WrongValidationResult {
            expected: true,
            actual: result,
        });
    }
    let actual_disp = param_str(&doc, "display");
    if actual_disp != Some(expected_display) {
        violations.push(CacheBleedViolation::WrongDisplay {
            expected_display: expected_display.to_string(),
            actual_display: actual_disp.map(ToOwned::to_owned),
        });
    }
    violations
}

/// Verify a Phase 3 negative `$validate-code` response where `own_worker` probes
/// `probed_foreign_code` against `own_worker`'s `tx-resource`:
/// - HTTP 200 valid JSON `Parameters`
/// - `result == false` (must NEVER validate a foreign worker's code as valid!)
/// - Zero foreign worker display or non-probed foreign tokens leaked.
pub fn check_validate_negative_cache_bleed(
    resp: &HttpResponse,
    own_worker: usize,
    probed_foreign_code: &str,
) -> Vec<CacheBleedViolation> {
    let mut violations = Vec::new();
    if resp.status != 200 {
        violations.push(CacheBleedViolation::UnexpectedStatus {
            expected: 200,
            actual: resp.status,
        });
        return violations;
    }
    if let Some(tok) =
        find_foreign_worker_leak(&resp.raw_body, own_worker, Some(probed_foreign_code))
    {
        violations.push(CacheBleedViolation::ForeignWorkerLeak {
            own_worker,
            foreign_token: tok,
        });
    }
    let doc: Value = match serde_json::from_str(&resp.raw_body) {
        Ok(v) => v,
        Err(e) => {
            violations.push(CacheBleedViolation::InvalidJson(e.to_string()));
            return violations;
        }
    };
    let result = param_bool(&doc, "result");
    if result != Some(false) {
        violations.push(CacheBleedViolation::WrongValidationResult {
            expected: false,
            actual: result,
        });
    }
    violations
}

// ---------------------------------------------------------------------------
// FHIR Parameters / URL helpers
// ---------------------------------------------------------------------------

use crate::fhir_params::{
    p_bool, p_code, p_coding_pair as p_coding, p_int, p_res, p_str, p_uri, param_bool, param_str,
    params,
};
use crate::generators::{ecl_implicit_url, vcl_implicit_url};

fn xml_post_case(
    case_id: String,
    family: &str,
    subkind: &str,
    release: &str,
    path: &str,
    raw_xml: String,
) -> FuzzCase {
    FuzzCase {
        case_id,
        family: family.to_string(),
        subkind: subkind.to_string(),
        release: release.to_string(),
        method: "POST".to_string(),
        path: path.to_string(),
        body: None,
        raw_body: Some(raw_xml),
        headers: BTreeMap::from([
            (
                "Content-Type".to_string(),
                "application/fhir+xml".to_string(),
            ),
            ("Accept".to_string(), "application/fhir+xml".to_string()),
        ]),
        root_relative: false,
    }
}

fn release_ep(rust_base: &str, release: &str) -> String {
    format!("{}/{release}", rust_base.trim_end_matches('/'))
}

// ---------------------------------------------------------------------------
// Background RSS monitor
// ---------------------------------------------------------------------------

type RssBgResult = (Option<f64>, usize, BTreeMap<String, (Option<f64>, usize)>);

struct RssMonitor {
    stop: Arc<AtomicBool>,
    rust_pid: u32,
    js_pids: BTreeMap<String, u32>,
    rust_before: Option<f64>,
    js_before: BTreeMap<String, Option<f64>>,
    handle: tokio::task::JoinHandle<RssBgResult>,
}

impl RssMonitor {
    fn start(rust_pid: u32, js_pids: BTreeMap<String, u32>) -> Self {
        let rust_before = read_process_rss_mb(rust_pid);
        let mut js_before = BTreeMap::new();
        for (rel, pid) in &js_pids {
            js_before.insert(rel.clone(), read_process_rss_mb(*pid));
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let js_pids_bg = js_pids.clone();
        let init_rust_peak = rust_before;
        let init_js_peaks: BTreeMap<String, (Option<f64>, usize)> = js_before
            .iter()
            .map(|(k, v)| (k.clone(), (*v, usize::from(v.is_some()))))
            .collect();

        let handle = tokio::spawn(async move {
            let mut rust_peak = init_rust_peak;
            let mut rust_samples = usize::from(init_rust_peak.is_some());
            let mut js_peaks = init_js_peaks;

            while !stop_bg.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if let Some(mb) = read_process_rss_mb(rust_pid) {
                    rust_samples += 1;
                    rust_peak = Some(rust_peak.map_or(mb, |p| p.max(mb)));
                }
                for (rel, pid) in &js_pids_bg {
                    if let Some(mb) = read_process_rss_mb(*pid) {
                        let entry = js_peaks.entry(rel.clone()).or_insert((None, 0));
                        entry.1 += 1;
                        entry.0 = Some(entry.0.map_or(mb, |p| p.max(mb)));
                    }
                }
            }
            (rust_peak, rust_samples, js_peaks)
        });

        Self {
            stop,
            rust_pid,
            js_pids,
            rust_before,
            js_before,
            handle,
        }
    }

    async fn finish(self) -> (RssSummary, BTreeMap<String, RssSummary>) {
        self.stop.store(true, Ordering::Relaxed);
        let (mut rust_peak, mut rust_samples, mut js_peaks) =
            self.handle.await.unwrap_or_else(|_| {
                (
                    self.rust_before,
                    usize::from(self.rust_before.is_some()),
                    BTreeMap::new(),
                )
            });

        let rust_after = read_process_rss_mb(self.rust_pid);
        if let Some(mb) = rust_after {
            rust_samples += 1;
            rust_peak = Some(rust_peak.map_or(mb, |p| p.max(mb)));
        }
        let rust_delta = match (self.rust_before, rust_after) {
            (Some(b), Some(a)) => Some(round2(a - b)),
            _ => None,
        };
        let rust_summary = RssSummary {
            before_mb: self.rust_before,
            peak_mb: rust_peak,
            after_mb: rust_after,
            delta_mb: rust_delta,
            samples: rust_samples,
        };

        let mut js_summaries = BTreeMap::new();
        for (rel, pid) in &self.js_pids {
            let before = self.js_before.get(rel).copied().flatten();
            let after = read_process_rss_mb(*pid);
            let (mut peak, mut samples) = js_peaks.remove(rel).unwrap_or((before, 0));
            if let Some(mb) = after {
                samples += 1;
                peak = Some(peak.map_or(mb, |p| p.max(mb)));
            }
            let delta = match (before, after) {
                (Some(b), Some(a)) => Some(round2(a - b)),
                _ => None,
            };
            js_summaries.insert(
                rel.clone(),
                RssSummary {
                    before_mb: before,
                    peak_mb: peak,
                    after_mb: after,
                    delta_mb: delta,
                    samples,
                },
            );
        }

        (rust_summary, js_summaries)
    }
}

// ---------------------------------------------------------------------------
// Watchdog HTTP helper & per-target metric accumulator
// ---------------------------------------------------------------------------

struct WatchedResponse {
    resp: HttpResponse,
    timed_out: bool,
}

async fn send_with_watchdog(
    client: &reqwest::Client,
    base_url: &str,
    case: &FuzzCase,
    timeout_ms: u64,
) -> WatchedResponse {
    let t0 = Instant::now();
    match tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        send_request(client, base_url, case),
    )
    .await
    {
        Ok(resp) => {
            let timed_out = resp.elapsed_ms > timeout_ms as f64
                || resp
                    .transport_error
                    .as_deref()
                    .is_some_and(|e| e.to_ascii_lowercase().contains("timed out"));
            WatchedResponse { resp, timed_out }
        }
        Err(_) => {
            let elapsed_ms = round2(t0.elapsed().as_secs_f64() * 1000.0);
            WatchedResponse {
                resp: HttpResponse {
                    status: 0,
                    headers: BTreeMap::new(),
                    raw_body: String::new(),
                    elapsed_ms,
                    non_utf8: None,
                    transport_error: Some(format!("watchdog timeout exceeded ({timeout_ms}ms)")),
                },
                timed_out: true,
            }
        }
    }
}

#[derive(Default)]
struct TargetAccum {
    requests: usize,
    http_5xx: usize,
    timeouts: usize,
    transport_errors: usize,
    schema_errors: usize,
    determinism_mismatches: usize,
    cache_bleed_errors: usize,
    latencies: Vec<f64>,
    failures: Vec<FailureSample>,
}

impl TargetAccum {
    fn record_http(&mut self, target: &str, case: &FuzzCase, wr: &WatchedResponse) {
        self.requests += 1;
        self.latencies.push(wr.resp.elapsed_ms);
        if wr.timed_out {
            self.timeouts += 1;
            self.push_failure(FailureSample {
                target: target.to_string(),
                kind: "timeout".to_string(),
                case_id: case.case_id.clone(),
                release: case.release.clone(),
                status: wr.resp.status,
                elapsed_ms: wr.resp.elapsed_ms,
                detail: wr.resp.transport_error.clone().unwrap_or_else(|| {
                    format!("elapsed {}ms exceeded watchdog", wr.resp.elapsed_ms)
                }),
            });
        } else if let Some(ref err) = wr.resp.transport_error {
            self.transport_errors += 1;
            self.push_failure(FailureSample {
                target: target.to_string(),
                kind: "transport_error".to_string(),
                case_id: case.case_id.clone(),
                release: case.release.clone(),
                status: wr.resp.status,
                elapsed_ms: wr.resp.elapsed_ms,
                detail: err.clone(),
            });
        } else if wr.resp.status >= 500 {
            self.http_5xx += 1;
            self.push_failure(FailureSample {
                target: target.to_string(),
                kind: "http_5xx".to_string(),
                case_id: case.case_id.clone(),
                release: case.release.clone(),
                status: wr.resp.status,
                elapsed_ms: wr.resp.elapsed_ms,
                detail: truncate_snippet(&wr.resp.raw_body, 280),
            });
        }
    }

    fn push_failure(&mut self, sample: FailureSample) {
        if self.failures.len() < MAX_FAILURE_SAMPLES_PER_PHASE {
            self.failures.push(sample);
        }
    }

    fn merge(&mut self, other: Self) {
        self.requests += other.requests;
        self.http_5xx += other.http_5xx;
        self.timeouts += other.timeouts;
        self.transport_errors += other.transport_errors;
        self.schema_errors += other.schema_errors;
        self.determinism_mismatches += other.determinism_mismatches;
        self.cache_bleed_errors += other.cache_bleed_errors;
        self.latencies.extend(other.latencies);
        for f in other.failures {
            self.push_failure(f);
        }
    }
}

fn truncate_snippet(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let p: String = trimmed.chars().take(max_chars).collect();
        format!("{p}...")
    }
}

// ---------------------------------------------------------------------------
// Phase 1: Parallel $closure Mutation Storm
// ---------------------------------------------------------------------------

struct ClosureConceptPool {
    shared_overlap: Vec<(String, String)>,
    per_worker: Vec<(String, String)>,
}

fn build_closure_concept_pool(corpus: &FuzzCorpus, seed: u64) -> ClosureConceptPool {
    let mut rng = Rng::seed(seed ^ 0xC105_0001);
    let mut shared_overlap: Vec<(String, String)> = vec![
        (ADMIN_GENDER.to_string(), "male".to_string()),
        (ADMIN_GENDER.to_string(), "female".to_string()),
        (ACT_CODE.to_string(), "AMB".to_string()),
        (ACT_CODE.to_string(), "IMP".to_string()),
    ];
    let mut per_worker: Vec<(String, String)> = vec![
        (ADMIN_GENDER.to_string(), "other".to_string()),
        (ADMIN_GENDER.to_string(), "unknown".to_string()),
        (ACT_CODE.to_string(), "EMER".to_string()),
        (ACT_CODE.to_string(), "OBSENC".to_string()),
        (ACT_CODE.to_string(), "PRENC".to_string()),
        (ACT_CODE.to_string(), "SS".to_string()),
    ];

    if let Some(sct) = corpus.by_system.get(SCT).and_then(|v| v.first()) {
        let mut pairs = sct.parent_child.clone();
        rng.shuffle(&mut pairs);
        for (child, parent) in pairs.iter().take(4) {
            shared_overlap.push((SCT.to_string(), parent.clone()));
            shared_overlap.push((SCT.to_string(), child.clone()));
        }
        for (child, parent) in pairs.iter().skip(4).take(40) {
            per_worker.push((SCT.to_string(), parent.clone()));
            per_worker.push((SCT.to_string(), child.clone()));
        }
    }
    if let Some(loinc) = corpus.by_system.get(LOINC).and_then(|v| v.first()) {
        let mut codes = loinc.active_codes.clone();
        rng.shuffle(&mut codes);
        for (code, _) in codes.iter().take(2) {
            shared_overlap.push((LOINC.to_string(), code.clone()));
        }
        for (code, _) in codes.iter().skip(2).take(32) {
            per_worker.push((LOINC.to_string(), code.clone()));
        }
    }
    if let Some(rx) = corpus.by_system.get(RXNORM).and_then(|v| v.first()) {
        let mut codes = rx.active_codes.clone();
        rng.shuffle(&mut codes);
        for (code, _) in codes.iter().take(2) {
            shared_overlap.push((RXNORM.to_string(), code.clone()));
        }
        for (code, _) in codes.iter().skip(2).take(32) {
            per_worker.push((RXNORM.to_string(), code.clone()));
        }
    }

    ClosureConceptPool {
        shared_overlap,
        per_worker,
    }
}

fn validate_closure_response(wr: &WatchedResponse, allow_429_busy: bool) -> Result<(), String> {
    if wr.timed_out || wr.resp.transport_error.is_some() || wr.resp.status >= 500 {
        // Already counted in record_http; avoid double counting as schema error.
        return Ok(());
    }
    if wr.resp.status == 429 && allow_429_busy {
        let doc: Value = serde_json::from_str(&wr.resp.raw_body)
            .map_err(|e| format!("429 response was not valid JSON: {e}"))?;
        if doc.get("resourceType").and_then(Value::as_str) == Some("OperationOutcome") {
            return Ok(());
        }
        return Err(format!(
            "429 response expected OperationOutcome, got {:?}",
            doc.get("resourceType")
        ));
    }
    if wr.resp.status != 200 {
        return Err(format!(
            "expected HTTP 200 ConceptMap, got HTTP {}: {}",
            wr.resp.status,
            truncate_snippet(&wr.resp.raw_body, 200)
        ));
    }
    let doc: Value = serde_json::from_str(&wr.resp.raw_body)
        .map_err(|e| format!("200 response was not valid JSON: {e}"))?;
    let rt = doc.get("resourceType").and_then(Value::as_str);
    if rt != Some("ConceptMap") {
        return Err(format!("expected resourceType=ConceptMap, got {rt:?}"));
    }
    Ok(())
}

/// Pre-filter `(worker_idx, release, endpoint)` pairs to those with an active endpoint so
/// `tokio::sync::Barrier::new(assignments.len())` always matches the exact number of spawned tasks.
fn active_worker_assignments(
    workers: usize,
    releases: &[String],
    endpoints: &BTreeMap<String, String>,
) -> Vec<(usize, String, String)> {
    if releases.is_empty() || endpoints.is_empty() {
        return Vec::new();
    }
    (0..workers)
        .filter_map(|w| {
            let rel = &releases[w % releases.len()];
            endpoints.get(rel).map(|ep| (w, rel.clone(), ep.clone()))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn run_phase1_target(
    target_name: &str,
    shared_closure_across_releases: bool,
    client: &reqwest::Client,
    endpoints: &BTreeMap<String, String>,
    releases: &[String],
    pool: Arc<ClosureConceptPool>,
    nonce: &str,
    workers: usize,
    rounds: usize,
    timeout_ms: u64,
) -> TargetAccum {
    let mut accum = TargetAccum::default();
    let assignments = active_worker_assignments(workers, releases, endpoints);
    if assignments.is_empty() {
        return accum;
    }

    // Sub-phase 1a: Disjoint per-worker tables (`stress-disjoint-{nonce}-w{w}`)
    let barrier_disjoint = Arc::new(Barrier::new(assignments.len()));
    let mut handles = Vec::with_capacity(assignments.len());
    for (w, rel, ep) in assignments.iter().cloned() {
        let client = client.clone();
        let pool = Arc::clone(&pool);
        let barrier = Arc::clone(&barrier_disjoint);
        let tname = format!("stress-disjoint-{nonce}-w{w}");
        let target_label = target_name.to_string();

        handles.push(tokio::spawn(async move {
            let mut local = TargetAccum::default();
            for r in 0..rounds {
                barrier.wait().await;
                if r == 0 {
                    let init_case = FuzzCase::post(
                        format!("p1-disjoint-w{w}-init"),
                        "stress_closure",
                        "disjoint/init",
                        &rel,
                        "/$closure",
                        params(vec![p_str("name", &tname)]),
                    );
                    let wr = send_with_watchdog(&client, &ep, &init_case, timeout_ms).await;
                    local.record_http(&target_label, &init_case, &wr);
                    if let Err(detail) = validate_closure_response(&wr, false) {
                        local.schema_errors += 1;
                        local.push_failure(FailureSample {
                            target: target_label.clone(),
                            kind: "closure_schema_error".to_string(),
                            case_id: init_case.case_id,
                            release: rel.clone(),
                            status: wr.resp.status,
                            elapsed_ms: wr.resp.elapsed_ms,
                            detail,
                        });
                    }
                }

                // Multi-step overlapping + worker-specific adds
                for step in 0..2usize {
                    let mut p_items = vec![p_str("name", &tname)];
                    let ov_idx = (w + r + step) % pool.shared_overlap.len();
                    let (sys1, code1) = &pool.shared_overlap[ov_idx];
                    p_items.push(p_coding("concept", sys1, code1));

                    let pw_idx = (w * 3 + r * 2 + step) % pool.per_worker.len();
                    let (sys2, code2) = &pool.per_worker[pw_idx];
                    p_items.push(p_coding("concept", sys2, code2));

                    let pw_idx2 = (pw_idx + 1) % pool.per_worker.len();
                    let (sys3, code3) = &pool.per_worker[pw_idx2];
                    p_items.push(p_coding("concept", sys3, code3));

                    let add_case = FuzzCase::post(
                        format!("p1-disjoint-w{w}-r{r}-add{step}"),
                        "stress_closure",
                        "disjoint/add",
                        &rel,
                        "/$closure",
                        params(p_items),
                    );
                    let wr = send_with_watchdog(&client, &ep, &add_case, timeout_ms).await;
                    local.record_http(&target_label, &add_case, &wr);
                    if let Err(detail) = validate_closure_response(&wr, false) {
                        local.schema_errors += 1;
                        local.push_failure(FailureSample {
                            target: target_label.clone(),
                            kind: "closure_schema_error".to_string(),
                            case_id: add_case.case_id,
                            release: rel.clone(),
                            status: wr.resp.status,
                            elapsed_ms: wr.resp.elapsed_ms,
                            detail,
                        });
                    }
                }

                // Full replay at version=0
                let replay_case = FuzzCase::post(
                    format!("p1-disjoint-w{w}-r{r}-replay-v0"),
                    "stress_closure",
                    "disjoint/replay-v0",
                    &rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "0")]),
                );
                let wr = send_with_watchdog(&client, &ep, &replay_case, timeout_ms).await;
                local.record_http(&target_label, &replay_case, &wr);
                if let Err(detail) = validate_closure_response(&wr, false) {
                    local.schema_errors += 1;
                    local.push_failure(FailureSample {
                        target: target_label.clone(),
                        kind: "closure_schema_error".to_string(),
                        case_id: replay_case.case_id,
                        release: rel.clone(),
                        status: wr.resp.status,
                        elapsed_ms: wr.resp.elapsed_ms,
                        detail,
                    });
                }
            }

            // Dispose table cleanly at end of disjoint storm
            let disp_case = FuzzCase::post(
                format!("p1-disjoint-w{w}-dispose"),
                "stress_closure",
                "disjoint/dispose",
                &rel,
                "/$closure",
                params(vec![p_str("name", &tname), p_bool("dispose", true)]),
            );
            let wr = send_with_watchdog(&client, &ep, &disp_case, timeout_ms).await;
            local.record_http(&target_label, &disp_case, &wr);
            if let Err(detail) = validate_closure_response(&wr, false) {
                local.schema_errors += 1;
                local.push_failure(FailureSample {
                    target: target_label,
                    kind: "closure_schema_error".to_string(),
                    case_id: disp_case.case_id,
                    release: rel,
                    status: wr.resp.status,
                    elapsed_ms: wr.resp.elapsed_ms,
                    detail,
                });
            }
            local
        }));
    }
    for h in handles {
        if let Ok(local) = h.await {
            accum.merge(local);
        }
    }

    // Sub-phase 1b: Shared table contention (`stress-shared-{nonce}-0`, `stress-shared-{nonce}-1`)
    // Rust shares one closure store across `/r4` and `/r5`, so initialize each shared table once.
    // JS runs one server process per release, so initialize on each active release endpoint.
    let init_releases: &[String] = if shared_closure_across_releases {
        &releases[..1]
    } else {
        releases
    };
    for table_idx in 0..2usize {
        let tname = format!("stress-shared-{nonce}-{table_idx}");
        for rel in init_releases {
            let Some(ep) = endpoints.get(rel) else {
                continue;
            };
            let init_case = FuzzCase::post(
                format!("p1-shared-{table_idx}-{rel}-init"),
                "stress_closure",
                "shared/init",
                rel,
                "/$closure",
                params(vec![p_str("name", &tname)]),
            );
            let wr = send_with_watchdog(client, ep, &init_case, timeout_ms).await;
            accum.record_http(target_name, &init_case, &wr);
            if let Err(detail) = validate_closure_response(&wr, false) {
                accum.schema_errors += 1;
                accum.push_failure(FailureSample {
                    target: target_name.to_string(),
                    kind: "closure_schema_error".to_string(),
                    case_id: init_case.case_id,
                    release: rel.clone(),
                    status: wr.resp.status,
                    elapsed_ms: wr.resp.elapsed_ms,
                    detail,
                });
            }
        }
    }

    // Default closure max_queue is 10 per table; when > 10 workers contend on one table
    // simultaneously (workers > 20 across 2 tables), HTTP 429 OperationOutcome is valid backpressure.
    let allow_429_busy = assignments.len() > 20;
    let barrier_shared = Arc::new(Barrier::new(assignments.len()));
    let mut shared_handles = Vec::with_capacity(assignments.len());
    for (w, rel, ep) in assignments {
        let client = client.clone();
        let pool = Arc::clone(&pool);
        let barrier = Arc::clone(&barrier_shared);
        let table_idx = w % 2;
        let tname = format!("stress-shared-{nonce}-{table_idx}");
        let target_label = target_name.to_string();

        shared_handles.push(tokio::spawn(async move {
            let mut local = TargetAccum::default();
            for r in 0..rounds {
                barrier.wait().await;
                // Interleave concurrent concept writes and version=0 reads on the SAME table
                let ov_idx = (w + r) % pool.shared_overlap.len();
                let pw_idx = (w * 5 + r * 3) % pool.per_worker.len();
                let (s1, c1) = &pool.shared_overlap[ov_idx];
                let (s2, c2) = &pool.per_worker[pw_idx];

                let add_case = FuzzCase::post(
                    format!("p1-shared-{table_idx}-w{w}-r{r}-add"),
                    "stress_closure",
                    "shared/add",
                    &rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_coding("concept", s1, c1),
                        p_coding("concept", s2, c2),
                    ]),
                );
                let replay_case = FuzzCase::post(
                    format!("p1-shared-{table_idx}-w{w}-r{r}-replay-v0"),
                    "stress_closure",
                    "shared/replay-v0",
                    &rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "0")]),
                );

                // Even workers write-then-read; odd workers read-then-write for maximum overlap.
                let ordered = if w.is_multiple_of(2) {
                    [add_case, replay_case]
                } else {
                    [replay_case, add_case]
                };

                for case in ordered {
                    let wr = send_with_watchdog(&client, &ep, &case, timeout_ms).await;
                    local.record_http(&target_label, &case, &wr);
                    if let Err(detail) = validate_closure_response(&wr, allow_429_busy) {
                        local.schema_errors += 1;
                        local.push_failure(FailureSample {
                            target: target_label.clone(),
                            kind: "closure_schema_error".to_string(),
                            case_id: case.case_id,
                            release: rel.clone(),
                            status: wr.resp.status,
                            elapsed_ms: wr.resp.elapsed_ms,
                            detail,
                        });
                    }
                }
            }
            local
        }));
    }
    for h in shared_handles {
        if let Ok(local) = h.await {
            accum.merge(local);
        }
    }

    accum
}

// ---------------------------------------------------------------------------
// Phase 2: Concurrent Determinism & Heavy Mix Storm
// ---------------------------------------------------------------------------

/// Deterministically build the seeded Phase 2 heavy/tricky R4 & R5 workload pool covering:
/// 1. ECL with role groups, cardinality, and history
/// 2. SCG `$lookup`, `$validate-code`, and `$subsumes`
/// 3. VCL `$expand`
/// 4. LOINC multi-axis `$expand`
/// 5. Multilingual SNOMED `$expand`
/// 6. `$translate`
/// 7. Stored-expansion `$validate-code`
pub fn build_phase2_workload(corpus: &FuzzCorpus, seed: u64, releases: &[String]) -> Vec<FuzzCase> {
    let mut rng = Rng::seed(seed ^ 0x5EED_0002);
    let mut cases = Vec::new();
    let has_sct = corpus.by_system.get(SCT).is_some_and(|v| !v.is_empty());
    let has_loinc = corpus.by_system.get(LOINC).is_some_and(|v| !v.is_empty());

    // Detect any non-English SNOMED edition loaded in the corpus
    let non_en_sct_lang: Option<&'static str> = corpus.by_system.get(SCT).and_then(|eds| {
        eds.iter().find_map(|ed| {
            let ver = ed.version.as_deref().unwrap_or("");
            if ver.contains("/11000146104/") || ed.name.contains("sct-nl") {
                Some("nl")
            } else if ver.contains("/449081005/") || ed.name.contains("sct-es") {
                Some("es")
            } else if ver.contains("/83821000000107/") || ed.name.contains("sct-uk") {
                Some("en-GB")
            } else {
                None
            }
        })
    });

    let sampled_sct_pair: Option<(String, String)> = corpus
        .by_system
        .get(SCT)
        .and_then(|eds| eds.first())
        .and_then(|ed| rng.choose(&ed.parent_child).cloned());

    let mut seq = 0usize;
    let mut next_id = |tag: &str, rel: &str| {
        seq += 1;
        format!("p2-{rel}-{tag}-{seq:02}")
    };

    for rel in releases {
        // 1. ECL with role groups, cardinality, and history
        if has_sct {
            let ecl_rg_card = "<< 73211009 : [0..1] { [1..*] 363698007 = << 113331007 }";
            cases.push(FuzzCase::post(
                next_id("ecl-rolegroup-card", rel),
                "stress_heavy_mix",
                "ecl/rolegroup-cardinality",
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_uri("url", ecl_implicit_url(ecl_rg_card)),
                    p_int("count", 15),
                ]),
            ));

            let ecl_history =
                "(<< 73211009 {{ + HISTORY-MIN }}) MINUS (<< 44054006 {{ + HISTORY-MIN }})";
            cases.push(FuzzCase::post(
                next_id("ecl-history", rel),
                "stress_heavy_mix",
                "ecl/history",
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_uri("url", ecl_implicit_url(ecl_history)),
                    p_int("count", 15),
                ]),
            ));

            // 2. SCG $lookup / $validate-code / $subsumes
            let scg_expr = "64572001:{363698007=39057004}";
            cases.push(FuzzCase::post(
                next_id("scg-lookup", rel),
                "stress_heavy_mix",
                "scg/lookup",
                rel,
                "/CodeSystem/$lookup",
                params(vec![p_uri("system", SCT), p_code("code", scg_expr)]),
            ));
            cases.push(FuzzCase::post(
                next_id("scg-validate", rel),
                "stress_heavy_mix",
                "scg/validate-code",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", SCT), p_code("code", scg_expr)]),
            ));
            cases.push(FuzzCase::post(
                next_id("scg-subsumes", rel),
                "stress_heavy_mix",
                "scg/subsumes",
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", SCT),
                    p_code("codeA", "64572001"),
                    p_code("codeB", scg_expr),
                ]),
            ));
        } else {
            // Minimal profile fallback: rich inline hierarchy filter & subsumes
            let inline_cs = json!({
                "resourceType": "CodeSystem",
                "url": "http://example.org/fhir/CodeSystem/stress-hier-fallback",
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "hierarchyMeaning": "is-a",
                "concept": [{
                    "code": "root",
                    "display": "Clinical Root",
                    "concept": [
                        { "code": "branch-a", "display": "Branch A", "concept": [{ "code": "leaf-a1", "display": "Leaf A1" }] },
                        { "code": "branch-b", "display": "Branch B" }
                    ]
                }]
            });
            let inline_vs = json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/fhir/ValueSet/stress-hier-fallback-vs",
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": "http://example.org/fhir/CodeSystem/stress-hier-fallback",
                        "filter": [{ "property": "concept", "op": "is-a", "value": "root" }]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id("inline-hier-expand", rel),
                "stress_heavy_mix",
                "ecl/fallback-inline-hier",
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", inline_vs),
                    p_res("tx-resource", inline_cs),
                ]),
            ));
        }

        // 3. VCL $expand (always available via core package + SNOMED when loaded)
        let vcl_expr = if has_sct {
            "($http://snomed.info/sct)(<<73211009)".to_string()
        } else {
            format!("(${ADMIN_GENDER})(male,female)")
        };
        cases.push(FuzzCase::post(
            next_id("vcl-expand", rel),
            "stress_heavy_mix",
            "vcl/expand",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", vcl_implicit_url(&vcl_expr)),
                p_int("count", 15),
            ]),
        ));

        // 4. LOINC multi-axis $expand
        if has_loinc {
            let loinc_vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/ValueSet/stress-loinc-multiaxis-{rel}"),
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": LOINC,
                        "filter": [
                            { "property": "COMPONENT", "op": "=", "value": "Glucose" },
                            { "property": "SYSTEM", "op": "=", "value": "Ser/Plas" },
                            { "property": "SCALE_TYP", "op": "=", "value": "Qn" }
                        ]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id("loinc-multiaxis", rel),
                "stress_heavy_mix",
                "loinc/multi-axis-expand",
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", loinc_vs), p_int("count", 15)]),
            ));
        }

        // 5. Multilingual SNOMED $expand
        if has_sct {
            let focus_parent = sampled_sct_pair
                .as_ref()
                .map(|(_, p)| p.as_str())
                .unwrap_or("73211009");
            let lang = non_en_sct_lang.unwrap_or("en-US");
            let accept_lang = if let Some(non_en) = non_en_sct_lang {
                format!("{non_en}, en-US;q=0.7, en;q=0.5")
            } else {
                "en-US, en-GB;q=0.8, en;q=0.5".to_string()
            };
            cases.push(
                FuzzCase::post(
                    next_id("sct-multilingual", rel),
                    "stress_heavy_mix",
                    "snomed/multilingual-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ecl_implicit_url(&format!("<< {focus_parent}"))),
                        p_code("displayLanguage", lang),
                        p_bool("includeDesignations", true),
                        p_int("count", 15),
                    ]),
                )
                .with_header("Accept-Language", accept_lang),
            );
        }

        // 6. $translate (release-appropriate R4 equivalence vs R5 relationship)
        let target_rel_field = if rel == "r5" {
            ("relationship", "equivalent")
        } else {
            ("equivalence", "equivalent")
        };
        let cm_url = format!("http://example.org/fhir/ConceptMap/stress-translate-{rel}");
        let cm = json!({
            "resourceType": "ConceptMap",
            "url": cm_url,
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": ADMIN_GENDER,
                "target": ACT_CODE,
                "element": [
                    {
                        "code": "male",
                        "target": [{
                            "code": "AMB",
                            target_rel_field.0: target_rel_field.1
                        }]
                    },
                    {
                        "code": "female",
                        "target": [{
                            "code": "IMP",
                            target_rel_field.0: target_rel_field.1
                        }]
                    }
                ]
            }]
        });
        cases.push(FuzzCase::post(
            next_id("translate", rel),
            "stress_heavy_mix",
            "translate/inline-cm",
            rel,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_url),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
                p_res("tx-resource", cm),
            ]),
        ));

        // 7. Stored-expansion $validate-code (present + absent codes)
        let stored_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/ValueSet/stress-stored-exp-{rel}"),
            "version": "1.0",
            "status": "active",
            "expansion": {
                "identifier": "urn:uuid:22222222-3333-4444-8555-666666666666",
                "timestamp": "2026-06-01T00:00:00Z",
                "parameter": [
                    { "name": "displayLanguage", "valueCode": "en" }
                ],
                "contains": [
                    {
                        "system": "http://example.org/fhir/CodeSystem/stress-stored-cs",
                        "code": "S1",
                        "display": "Stored Concept One",
                        "contains": [
                            {
                                "system": "http://example.org/fhir/CodeSystem/stress-stored-cs",
                                "code": "S1-CHILD",
                                "display": "Stored Nested Child"
                            }
                        ]
                    },
                    {
                        "system": "http://example.org/fhir/CodeSystem/stress-stored-cs",
                        "code": "S2",
                        "display": "Stored Concept Two"
                    }
                ]
            }
        });
        cases.push(FuzzCase::post(
            next_id("stored-exp-vc-hit", rel),
            "stress_heavy_mix",
            "stored-expansion/validate-code-hit",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", stored_vs.clone()),
                p_uri(
                    "system",
                    "http://example.org/fhir/CodeSystem/stress-stored-cs",
                ),
                p_code("code", "S1-CHILD"),
                p_str("display", "Stored Nested Child"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id("stored-exp-vc-miss", rel),
            "stress_heavy_mix",
            "stored-expansion/validate-code-miss",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", stored_vs),
                p_uri(
                    "system",
                    "http://example.org/fhir/CodeSystem/stress-stored-cs",
                ),
                p_code("code", "NONEXISTENT"),
            ]),
        ));

        // 8. XML content-negotiation & XML POST operations ($expand / $validate-code / $lookup / metadata)
        cases.push(
            FuzzCase::get(
                next_id("xml-metadata", rel),
                "stress_heavy_mix",
                "xml/metadata-get",
                rel,
                "/metadata",
            )
            .with_header("Accept", "application/fhir+xml"),
        );
        cases.push(xml_post_case(
            next_id("xml-expand", rel),
            "stress_heavy_mix",
            "xml/expand-post",
            rel,
            "/ValueSet/$expand",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="url"/>
    <valueUri value="{ADMIN_GENDER_VS}"/>
  </parameter>
  <parameter>
    <name value="count"/>
    <valueInteger value="10"/>
  </parameter>
</Parameters>"#
            ),
        ));
        cases.push(xml_post_case(
            next_id("xml-validate-code", rel),
            "stress_heavy_mix",
            "xml/validate-code-post",
            rel,
            "/CodeSystem/$validate-code",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="url"/>
    <valueUri value="{ADMIN_GENDER}"/>
  </parameter>
  <parameter>
    <name value="code"/>
    <valueCode value="male"/>
  </parameter>
</Parameters>"#
            ),
        ));
        cases.push(xml_post_case(
            next_id("xml-lookup", rel),
            "stress_heavy_mix",
            "xml/lookup-post",
            rel,
            "/CodeSystem/$lookup",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="system"/>
    <valueUri value="{ADMIN_GENDER}"/>
  </parameter>
  <parameter>
    <name value="code"/>
    <valueCode value="female"/>
  </parameter>
</Parameters>"#
            ),
        ));

        // 9. STU3 (/r3) dedicated wire-conversion & operation mix
        if rel == "r3" {
            cases.push(FuzzCase::get(
                next_id("stu3-metadata", rel),
                "stress_heavy_mix",
                "stu3/metadata-get",
                rel,
                "/metadata",
            ));
            cases.push(FuzzCase::get(
                next_id("stu3-metadata-term", rel),
                "stress_heavy_mix",
                "stu3/metadata-terminology",
                rel,
                "/metadata?mode=terminology",
            ));
            let stu3_cs_url = "http://example.org/fhir/r3/CodeSystem/stress-stu3-cs";
            let stu3_cs = json!({
                "resourceType": "CodeSystem",
                "url": stu3_cs_url,
                "version": "1.0.0",
                "status": "active",
                "identifier": { "system": "urn:ietf:rfc:3986", "value": "urn:stress:stu3:cs" },
                "hierarchyMeaning": "is-a",
                "content": "complete",
                "concept": [
                    {
                        "code": "animal",
                        "display": "Animal",
                        "modifierExtension": [{
                            "url": "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes",
                            "valueCode": "dog"
                        }]
                    },
                    { "code": "dog", "display": "Dog" },
                    { "code": "cat", "display": "Cat" }
                ]
            });
            let stu3_vs = json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/fhir/r3/ValueSet/stress-stu3-vs",
                "version": "1.0.0",
                "status": "active",
                "extensible": true,
                "compose": {
                    "include": [{
                        "system": stu3_cs_url,
                        "filter": [{ "property": "concept", "op": "is-a", "value": "animal" }]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id("stu3-expand", rel),
                "stress_heavy_mix",
                "stu3/expand-inline",
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", stu3_vs.clone()),
                    p_res("tx-resource", stu3_cs.clone()),
                ]),
            ));
            cases.push(FuzzCase::post(
                next_id("stu3-validate-code", rel),
                "stress_heavy_mix",
                "stu3/validate-code",
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", stu3_vs),
                    p_coding("coding", stu3_cs_url, "dog"),
                    p_res("tx-resource", stu3_cs.clone()),
                ]),
            ));
            cases.push(FuzzCase::post(
                next_id("stu3-lookup", rel),
                "stress_heavy_mix",
                "stu3/lookup",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", stu3_cs_url),
                    p_code("code", "dog"),
                    p_res("tx-resource", stu3_cs.clone()),
                ]),
            ));
            let stu3_cm_url = "http://example.org/fhir/r3/ConceptMap/stress-stu3-cm";
            let stu3_cm = json!({
                "resourceType": "ConceptMap",
                "url": stu3_cm_url,
                "version": "1.0.0",
                "status": "active",
                "identifier": { "system": "urn:ietf:rfc:3986", "value": "urn:stress:stu3:cm" },
                "sourceUri": "http://example.org/fhir/r3/ValueSet/stress-stu3-vs",
                "targetUri": "http://example.org/fhir/r3/ValueSet/stress-stu3-dst",
                "group": [{
                    "source": stu3_cs_url,
                    "target": "http://example.org/fhir/r3/CodeSystem/stress-stu3-dst",
                    "element": [{
                        "code": "dog",
                        "target": [{
                            "code": "canine",
                            "equivalence": "equivalent",
                            "product": [{
                                "property": "http://example.org/r3/attr/family",
                                "system": "http://example.org/r3/cs/family",
                                "code": "canidae"
                            }]
                        }]
                    }]
                }]
            });
            cases.push(FuzzCase::post(
                next_id("stu3-translate", rel),
                "stress_heavy_mix",
                "stu3/translate",
                rel,
                "/ConceptMap/$translate",
                params(vec![
                    p_uri("url", stu3_cm_url),
                    p_uri("system", stu3_cs_url),
                    p_code("code", "dog"),
                    p_res("tx-resource", stu3_cm),
                    p_res("tx-resource", stu3_cs),
                ]),
            ));
            cases.push(xml_post_case(
                next_id("stu3-xml-expand", rel),
                "stress_heavy_mix",
                "stu3/xml-expand-post",
                rel,
                "/ValueSet/$expand",
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="valueSet"/>
    <resource>
      <ValueSet xmlns="http://hl7.org/fhir">
        <url value="http://example.org/fhir/r3/ValueSet/stress-stu3-xml"/>
        <status value="active"/>
        <extensible value="true"/>
        <compose>
          <include>
            <system value="{ADMIN_GENDER}"/>
            <concept><code value="male"/></concept>
          </include>
        </compose>
      </ValueSet>
    </resource>
  </parameter>
</Parameters>"#
                ),
            ));
        }
    }

    // Shuffle pool deterministically using seed so pool ordering is seed-sensitive & reproducible.
    rng.shuffle(&mut cases);
    cases
}

/// Deterministic per-worker, per-round index schedule for concurrent workload storms.
pub fn build_worker_schedule(
    pool_len: usize,
    seed: u64,
    worker: usize,
    round: usize,
) -> Vec<usize> {
    let mut idxs: Vec<usize> = (0..pool_len).collect();
    let mix = seed
        ^ ((worker as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ ((round as u64 + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9));
    let mut rng = Rng::seed(mix);
    rng.shuffle(&mut idxs);
    idxs
}

fn is_unexplained_diff_tier(tier: Tier) -> bool {
    !matches!(
        tier,
        Tier::ByteExact
            | Tier::CanonicalExact
            | Tier::ExtraPropsOnlyDiff
            | Tier::RefsetListSortedVsLegacyCache
            | Tier::KnownNonSemanticVariation
            | Tier::UpstreamJsBug
    )
}

#[allow(clippy::too_many_arguments)]
async fn run_phase2(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    corpus: &FuzzCorpus,
    cfg: &StressConfig,
    rust_pid: u32,
    js_pids: BTreeMap<String, u32>,
) -> (PhaseReport, Vec<f64>, Vec<f64>) {
    let t0 = Instant::now();
    let rss_mon = RssMonitor::start(rust_pid, js_pids);
    let effective_releases = cfg.effective_releases();
    let cases = Arc::new(build_phase2_workload(corpus, cfg.seed, &effective_releases));

    let mut rust_acc = TargetAccum::default();
    let mut js_acc = TargetAccum::default();
    let mut diff_tiers: BTreeMap<String, usize> = BTreeMap::new();
    let mut diff_total = 0usize;
    let mut diff_unexplained = 0usize;

    // Step 2a: Single-threaded golden baselines
    let mut rust_baselines: Vec<HttpResponse> = Vec::with_capacity(cases.len());
    let mut js_baselines: Vec<Option<HttpResponse>> = Vec::with_capacity(cases.len());
    let cmp_opts = CompareOptions {
        allow_extra_properties: false,
        js_sqlite_v2: cfg.js_sqlite_v2,
    };

    for case in cases.iter() {
        let r_ep = release_ep(rust_base, &case.release);
        let r_wr = send_with_watchdog(client, &r_ep, case, cfg.timeout_ms).await;
        rust_acc.record_http("rust", case, &r_wr);
        let r_resp = r_wr.resp;

        if !cfg.rust_only
            && let Some(j_ep) = js_urls.get(&case.release)
        {
            let j_wr = send_with_watchdog(client, j_ep, case, cfg.timeout_ms).await;
            js_acc.record_http("js", case, &j_wr);
            let j_resp = j_wr.resp;

            let cmp = compare_responses(case, &r_resp, &j_resp, &cmp_opts);
            diff_total += 1;
            *diff_tiers.entry(cmp.tier.as_str().to_string()).or_insert(0) += 1;
            if is_unexplained_diff_tier(cmp.tier) {
                diff_unexplained += 1;
                rust_acc.push_failure(FailureSample {
                    target: "diff".to_string(),
                    kind: format!("differential_{}", cmp.tier.as_str()),
                    case_id: case.case_id.clone(),
                    release: case.release.clone(),
                    status: r_resp.status,
                    elapsed_ms: r_resp.elapsed_ms,
                    detail: format!(
                        "tier={} sig={} rust_status={} js_status={}",
                        cmp.tier.as_str(),
                        cmp.signature,
                        r_resp.status,
                        j_resp.status
                    ),
                });
            }
            js_baselines.push(Some(j_resp));
        } else {
            js_baselines.push(None);
        }
        rust_baselines.push(r_resp);
    }

    let rust_baselines = Arc::new(rust_baselines);
    let js_baselines = Arc::new(js_baselines);

    // Step 2b: Concurrent storm against Rust
    let barrier_r = Arc::new(Barrier::new(cfg.workers));
    let mut r_handles = Vec::with_capacity(cfg.workers);
    for w in 0..cfg.workers {
        let client = client.clone();
        let rust_base = rust_base.to_string();
        let cases = Arc::clone(&cases);
        let baselines = Arc::clone(&rust_baselines);
        let barrier = Arc::clone(&barrier_r);
        let seed = cfg.seed;
        let rounds = cfg.rounds;
        let timeout_ms = cfg.timeout_ms;

        r_handles.push(tokio::spawn(async move {
            let mut local = TargetAccum::default();
            for r in 0..rounds {
                let schedule = build_worker_schedule(cases.len(), seed, w, r);
                barrier.wait().await;
                for idx in schedule {
                    let case = &cases[idx];
                    let ep = release_ep(&rust_base, &case.release);
                    let wr = send_with_watchdog(&client, &ep, case, timeout_ms).await;
                    local.record_http("rust", case, &wr);
                    if !wr.timed_out
                        && wr.resp.transport_error.is_none()
                        && let Err(detail) = check_determinism(&baselines[idx], &wr.resp)
                    {
                        local.determinism_mismatches += 1;
                        local.push_failure(FailureSample {
                            target: "rust".to_string(),
                            kind: "determinism_mismatch".to_string(),
                            case_id: format!("{} (w{w}-r{r})", case.case_id),
                            release: case.release.clone(),
                            status: wr.resp.status,
                            elapsed_ms: wr.resp.elapsed_ms,
                            detail,
                        });
                    }
                }
            }
            local
        }));
    }
    for h in r_handles {
        if let Ok(local) = h.await {
            rust_acc.merge(local);
        }
    }

    // Step 2c: Concurrent storm against JS (when enabled)
    if !cfg.rust_only && !js_urls.is_empty() {
        let barrier_j = Arc::new(Barrier::new(cfg.workers));
        let mut j_handles = Vec::with_capacity(cfg.workers);
        for w in 0..cfg.workers {
            let client = client.clone();
            let js_urls = js_urls.clone();
            let cases = Arc::clone(&cases);
            let baselines = Arc::clone(&js_baselines);
            let barrier = Arc::clone(&barrier_j);
            let seed = cfg.seed;
            let rounds = cfg.rounds;
            let timeout_ms = cfg.timeout_ms;

            j_handles.push(tokio::spawn(async move {
                let mut local = TargetAccum::default();
                for r in 0..rounds {
                    let schedule = build_worker_schedule(cases.len(), seed, w, r);
                    barrier.wait().await;
                    for idx in schedule {
                        let case = &cases[idx];
                        let Some(ep) = js_urls.get(&case.release) else {
                            continue;
                        };
                        let wr = send_with_watchdog(&client, ep, case, timeout_ms).await;
                        local.record_http("js", case, &wr);
                        if !wr.timed_out
                            && wr.resp.transport_error.is_none()
                            && let Some(ref base_resp) = baselines[idx]
                            && let Err(detail) = check_determinism(base_resp, &wr.resp)
                        {
                            local.determinism_mismatches += 1;
                            local.push_failure(FailureSample {
                                target: "js".to_string(),
                                kind: "js_determinism_mismatch".to_string(),
                                case_id: format!("{} (w{w}-r{r})", case.case_id),
                                release: case.release.clone(),
                                status: wr.resp.status,
                                elapsed_ms: wr.resp.elapsed_ms,
                                detail,
                            });
                        }
                    }
                }
                local
            }));
        }
        for h in j_handles {
            if let Ok(local) = h.await {
                js_acc.merge(local);
            }
        }
    }

    let (rust_rss, js_rss) = rss_mon.finish().await;
    let mut failure_samples = rust_acc.failures;
    for f in js_acc.failures {
        if failure_samples.len() < MAX_FAILURE_SAMPLES_PER_PHASE {
            failure_samples.push(f);
        }
    }

    let report = PhaseReport {
        phase: "phase2_determinism_mix".to_string(),
        description:
            "Concurrent Determinism & Heavy Mix Storm (ECL/SCG/VCL/LOINC/multilingual/$translate/stored-expansion/XML/STU3)"
                .to_string(),
        elapsed_sec: round2(t0.elapsed().as_secs_f64()),
        rust_requests: rust_acc.requests,
        js_requests: js_acc.requests,
        rust_5xx: rust_acc.http_5xx,
        js_5xx: js_acc.http_5xx,
        rust_timeouts: rust_acc.timeouts,
        js_timeouts: js_acc.timeouts,
        rust_transport_errors: rust_acc.transport_errors,
        js_transport_errors: js_acc.transport_errors,
        rust_schema_errors: rust_acc.schema_errors,
        js_schema_errors: js_acc.schema_errors,
        determinism_mismatches: rust_acc.determinism_mismatches,
        js_determinism_mismatches: js_acc.determinism_mismatches,
        cache_bleed_errors: 0,
        js_cache_bleed_errors: 0,
        differential_total: diff_total,
        differential_unexplained: diff_unexplained,
        differential_tiers: diff_tiers,
        rust_latency: compute_latency_stats(&rust_acc.latencies),
        js_latency: compute_latency_stats(&js_acc.latencies),
        rust_rss,
        js_rss,
        failure_samples,
    };
    (report, rust_acc.latencies, js_acc.latencies)
}

// ---------------------------------------------------------------------------
// Phase 3: Cross-Request tx-resource Session & Cache Churn
// ---------------------------------------------------------------------------

async fn start_cache_session(
    client: &reqwest::Client,
    ep: &str,
    rel: &str,
    sealed: bool,
    timeout_ms: u64,
) -> Option<String> {
    let mut body_params = vec![p_code("mode", "start")];
    if sealed {
        body_params.push(p_bool("sealed", true));
    }
    let case = FuzzCase::post(
        format!("p3-start-session-{rel}-sealed-{sealed}"),
        "stress_cache_churn",
        "cache-control/start",
        rel,
        "/$cache-control",
        params(body_params),
    );
    let wr = send_with_watchdog(client, ep, &case, timeout_ms).await;
    if wr.resp.status != 200 {
        return None;
    }
    let doc: Value = serde_json::from_str(&wr.resp.raw_body).ok()?;
    for p in doc.get("parameter")?.as_array()? {
        if p.get("name").and_then(Value::as_str) == Some("cache-id")
            && let Some(obj) = p.as_object()
        {
            for (k, v) in obj {
                if k.starts_with("value")
                    && let Some(s) = v.as_str()
                {
                    return Some(s.to_string());
                }
            }
        }
    }
    None
}

fn build_worker_cs_vs(
    worker: usize,
    round: usize,
) -> (Value, Value, String, String, String, String) {
    let code_a = format!("code-w{worker}-r{round}-a");
    let disp_a = format!("Worker {worker} Round {round} Alpha");
    let code_b = format!("code-w{worker}-r{round}-b");
    let disp_b = format!("Worker {worker} Round {round} Beta");

    let cs = json!({
        "resourceType": "CodeSystem",
        "url": STRESS_SHARED_CS_URL,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            { "code": code_a, "display": disp_a },
            { "code": code_b, "display": disp_b }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": STRESS_SHARED_VS_URL,
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": STRESS_SHARED_CS_URL,
                "version": "1.0"
            }]
        }
    });
    (cs, vs, code_a, disp_a, code_b, disp_b)
}

async fn run_phase3_target(
    target_name: &str,
    client: &reqwest::Client,
    endpoints: &BTreeMap<String, String>,
    releases: &[String],
    workers: usize,
    rounds: usize,
    timeout_ms: u64,
) -> TargetAccum {
    let mut accum = TargetAccum::default();
    if releases.is_empty() || endpoints.is_empty() {
        return accum;
    }

    // Pre-create shared unsealed & shared sealed X-Cache-Id sessions per release
    let mut shared_unsealed: BTreeMap<String, String> = BTreeMap::new();
    let mut shared_sealed: BTreeMap<String, String> = BTreeMap::new();
    for rel in releases {
        if let Some(ep) = endpoints.get(rel) {
            if let Some(cid) = start_cache_session(client, ep, rel, false, timeout_ms).await {
                shared_unsealed.insert(rel.clone(), cid);
            }
            if let Some(cid) = start_cache_session(client, ep, rel, true, timeout_ms).await {
                shared_sealed.insert(rel.clone(), cid);
            }
        }
    }

    let assignments = active_worker_assignments(workers, releases, endpoints);
    if assignments.is_empty() {
        return accum;
    }

    let barrier = Arc::new(Barrier::new(assignments.len()));
    let mut handles = Vec::with_capacity(assignments.len());

    for (w, rel, ep) in assignments {
        let client = client.clone();
        let shared_unsealed_id = shared_unsealed.get(&rel).cloned();
        let shared_sealed_id = shared_sealed.get(&rel).cloned();
        let barrier = Arc::clone(&barrier);
        let target_label = target_name.to_string();

        handles.push(tokio::spawn(async move {
            let mut local = TargetAccum::default();
            // Mix X-Cache-Id modes across workers:
            //   w % 4 == 0 => omitted (pure stateless inline tx-resource)
            //   w % 4 == 1 => unique per-worker X-Cache-Id
            //   w % 4 == 2 => shared unsealed X-Cache-Id
            //   w % 4 == 3 => shared sealed X-Cache-Id
            let (mode_name, cache_id) = match w % 4 {
                0 => ("omitted", None),
                1 => (
                    "unique",
                    start_cache_session(&client, &ep, &rel, false, timeout_ms).await,
                ),
                2 => ("shared-unsealed", shared_unsealed_id),
                _ => ("shared-sealed", shared_sealed_id),
            };

            let foreign_worker = if workers > 1 {
                (w + 1) % workers
            } else {
                w + 1
            };

            for r in 0..rounds {
                let (cs, vs, code_a, disp_a, code_b, disp_b) = build_worker_cs_vs(w, r);
                let foreign_code = format!("code-w{foreign_worker}-r{r}-a");

                barrier.wait().await;

                // 1. $expand on shared canonical URL with worker-specific tx-resource overrides
                let mut exp_case = FuzzCase::post(
                    format!("p3-expand-w{w}-r{r}-{mode_name}"),
                    "stress_cache_churn",
                    format!("expand/{mode_name}"),
                    &rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", STRESS_SHARED_VS_URL),
                        p_str("valueSetVersion", "1.0"),
                        p_res("tx-resource", cs.clone()),
                        p_res("tx-resource", vs.clone()),
                    ]),
                );
                if let Some(ref cid) = cache_id {
                    exp_case = exp_case.with_header("X-Cache-Id", cid);
                }
                let wr_exp = send_with_watchdog(&client, &ep, &exp_case, timeout_ms).await;
                local.record_http(&target_label, &exp_case, &wr_exp);
                if !wr_exp.timed_out
                    && wr_exp.resp.transport_error.is_none()
                    && wr_exp.resp.status < 500
                {
                    let violations = check_expand_cache_bleed(
                        &wr_exp.resp,
                        w,
                        &[(&code_a, &disp_a), (&code_b, &disp_b)],
                    );
                    if !violations.is_empty() {
                        local.cache_bleed_errors += 1;
                        local.push_failure(FailureSample {
                            target: target_label.clone(),
                            kind: "cache_bleed_expand".to_string(),
                            case_id: exp_case.case_id,
                            release: rel.clone(),
                            status: wr_exp.resp.status,
                            elapsed_ms: wr_exp.resp.elapsed_ms,
                            detail: violations
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("; "),
                        });
                    }
                }

                // 2. Positive $validate-code on own code
                let mut vc_pos_case = FuzzCase::post(
                    format!("p3-vc-pos-w{w}-r{r}-{mode_name}"),
                    "stress_cache_churn",
                    format!("validate-pos/{mode_name}"),
                    &rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", STRESS_SHARED_VS_URL),
                        p_str("valueSetVersion", "1.0"),
                        p_uri("system", STRESS_SHARED_CS_URL),
                        p_str("systemVersion", "1.0"),
                        p_code("code", &code_a),
                        p_res("tx-resource", cs.clone()),
                        p_res("tx-resource", vs.clone()),
                    ]),
                );
                if let Some(ref cid) = cache_id {
                    vc_pos_case = vc_pos_case.with_header("X-Cache-Id", cid);
                }
                let wr_pos = send_with_watchdog(&client, &ep, &vc_pos_case, timeout_ms).await;
                local.record_http(&target_label, &vc_pos_case, &wr_pos);
                if !wr_pos.timed_out
                    && wr_pos.resp.transport_error.is_none()
                    && wr_pos.resp.status < 500
                {
                    let violations = check_validate_positive_cache_bleed(&wr_pos.resp, w, &disp_a);
                    if !violations.is_empty() {
                        local.cache_bleed_errors += 1;
                        local.push_failure(FailureSample {
                            target: target_label.clone(),
                            kind: "cache_bleed_validate_pos".to_string(),
                            case_id: vc_pos_case.case_id,
                            release: rel.clone(),
                            status: wr_pos.resp.status,
                            elapsed_ms: wr_pos.resp.elapsed_ms,
                            detail: violations
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("; "),
                        });
                    }
                }

                // 3. Negative $validate-code probing another worker's code against own tx-resource
                let mut vc_neg_case = FuzzCase::post(
                    format!("p3-vc-neg-w{w}-r{r}-{mode_name}"),
                    "stress_cache_churn",
                    format!("validate-neg/{mode_name}"),
                    &rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", STRESS_SHARED_CS_URL),
                        p_str("version", "1.0"),
                        p_code("code", &foreign_code),
                        p_res("tx-resource", cs),
                    ]),
                );
                if let Some(ref cid) = cache_id {
                    vc_neg_case = vc_neg_case.with_header("X-Cache-Id", cid);
                }
                let wr_neg = send_with_watchdog(&client, &ep, &vc_neg_case, timeout_ms).await;
                local.record_http(&target_label, &vc_neg_case, &wr_neg);
                if !wr_neg.timed_out
                    && wr_neg.resp.transport_error.is_none()
                    && wr_neg.resp.status < 500
                {
                    let violations =
                        check_validate_negative_cache_bleed(&wr_neg.resp, w, &foreign_code);
                    if !violations.is_empty() {
                        local.cache_bleed_errors += 1;
                        local.push_failure(FailureSample {
                            target: target_label.clone(),
                            kind: "cache_bleed_validate_neg".to_string(),
                            case_id: vc_neg_case.case_id,
                            release: rel.clone(),
                            status: wr_neg.resp.status,
                            elapsed_ms: wr_neg.resp.elapsed_ms,
                            detail: violations
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("; "),
                        });
                    }
                }
            }
            local
        }));
    }

    for h in handles {
        if let Ok(local) = h.await {
            accum.merge(local);
        }
    }
    accum
}

// ---------------------------------------------------------------------------
// Phase 4: Adversarial Pathological Latency & Crash Watchdog
// ---------------------------------------------------------------------------

/// Deterministically build the Phase 4 adversarial/pathological workload covering:
/// 1. Deeply nested parens in ECL (balanced & unbalanced)
/// 2. Deeply nested parens in VCL (balanced & unbalanced)
/// 3. 5-hop ValueSet cycles via `tx-resource`
/// 4. Large `count=100000` with small CodeSystem
/// 5. `count=0` and `offset=99999999`
/// 6. Malformed UTF-8-safe escaped strings (control chars, quotes, SQL-like, astral Unicode)
/// 7. Huge code strings (24 KiB)
/// 8. Invalid / adversarial regex filters
pub fn build_phase4_workload(seed: u64, releases: &[String]) -> Vec<FuzzCase> {
    let mut rng = Rng::seed(seed ^ 0xBAD0_0004);
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = |tag: &str, rel: &str| {
        seq += 1;
        format!("p4-{rel}-{tag}-{seq:02}")
    };

    let small_cs_url = "http://example.org/fhir/CodeSystem/stress-tiny-cs";
    let small_cs = json!({
        "resourceType": "CodeSystem",
        "url": small_cs_url,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            { "code": "A1", "display": "Alpha One" },
            { "code": "B2", "display": "Beta Two" },
            { "code": "C3", "display": "Gamma Three" }
        ]
    });

    let huge_code = "X".repeat(24 * 1024);

    for rel in releases {
        // 1. Deeply nested parens in ECL (balanced + unbalanced)
        let nested_ecl_bal = format!("{}<< 73211009{}", "(".repeat(36), ")".repeat(36));
        cases.push(FuzzCase::post(
            next_id("ecl-deep-parens-bal", rel),
            "stress_pathological",
            "ecl/deep-parens-balanced",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", ecl_implicit_url(&nested_ecl_bal)),
                p_int("count", 5),
            ]),
        ));
        let nested_ecl_unbal = format!("{}<< 73211009", "(".repeat(48));
        cases.push(FuzzCase::post(
            next_id("ecl-deep-parens-unbal", rel),
            "stress_pathological",
            "ecl/deep-parens-unbalanced",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", ecl_implicit_url(&nested_ecl_unbal)),
                p_int("count", 5),
            ]),
        ));

        // 2. Deeply nested parens in VCL (balanced + unbalanced)
        let nested_vcl_bal = format!(
            "(${ADMIN_GENDER}){}male,female{}",
            "(".repeat(36),
            ")".repeat(36)
        );
        cases.push(FuzzCase::post(
            next_id("vcl-deep-parens-bal", rel),
            "stress_pathological",
            "vcl/deep-parens-balanced",
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", vcl_implicit_url(&nested_vcl_bal))]),
        ));
        let nested_vcl_unbal = format!("{}male", "(".repeat(48));
        cases.push(FuzzCase::post(
            next_id("vcl-deep-parens-unbal", rel),
            "stress_pathological",
            "vcl/deep-parens-unbalanced",
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", vcl_implicit_url(&nested_vcl_unbal))]),
        ));

        // 3. 5-hop ValueSet cycle (vs0 -> vs1 -> vs2 -> vs3 -> vs4 -> vs0)
        let cycle_urls: Vec<String> = (0..5)
            .map(|i| format!("http://example.org/fhir/ValueSet/stress-cycle-{rel}-{i}"))
            .collect();
        let mut cycle_params = vec![p_uri("url", &cycle_urls[0])];
        for i in 0..5 {
            let next_url = &cycle_urls[(i + 1) % 5];
            let vs = json!({
                "resourceType": "ValueSet",
                "url": cycle_urls[i],
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [{ "valueSet": [next_url] }]
                }
            });
            cycle_params.push(p_res("tx-resource", vs));
        }
        cases.push(FuzzCase::post(
            next_id("vs-5hop-cycle", rel),
            "stress_pathological",
            "valueset/5-hop-cycle",
            rel,
            "/ValueSet/$expand",
            params(cycle_params),
        ));

        // 4. Large count=100000 with small CodeSystem
        let small_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/ValueSet/stress-tiny-vs-{rel}"),
            "version": "1.0",
            "status": "active",
            "compose": { "include": [{ "system": small_cs_url }] }
        });
        cases.push(FuzzCase::post(
            next_id("large-count-small-cs", rel),
            "stress_pathological",
            "paging/count-100000-small-cs",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", small_vs),
                p_res("tx-resource", small_cs.clone()),
                p_int("count", 100_000),
            ]),
        ));

        // 5. count=0 and offset=99999999
        cases.push(FuzzCase::post(
            next_id("count-zero-huge-offset", rel),
            "stress_pathological",
            "paging/count-0-offset-99999999",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", ADMIN_GENDER_VS),
                p_int("count", 0),
                p_int("offset", 99_999_999),
            ]),
        ));

        // 6. Malformed UTF-8-safe escaped strings (NUL/control/quotes/SQL/astral Unicode)
        let weird_code = "abc\u{0000}\u{0007}\u{001F}'\"; DROP TABLE concepts; -- 🚀🔥𐍈\\n\\r";
        cases.push(FuzzCase::post(
            next_id("escaped-weird-code", rel),
            "stress_pathological",
            "strings/escaped-control-unicode",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", ADMIN_GENDER),
                p_code("code", weird_code),
                p_str("display", weird_code),
            ]),
        ));

        // 7. Huge code string (24 KiB)
        cases.push(FuzzCase::post(
            next_id("huge-code-lookup", rel),
            "stress_pathological",
            "strings/huge-code-24kb",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ADMIN_GENDER),
                p_code("code", &huge_code),
            ]),
        ));

        // 8. Invalid & adversarial regex filters on inline CodeSystem
        for (tag, bad_regex) in [
            ("regex-unclosed", "[unclosed(group"),
            ("regex-redos", "((((((a+)+)+)+)+)+)$"),
        ] {
            let regex_vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/ValueSet/stress-{tag}-{rel}"),
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": small_cs_url,
                        "filter": [{
                            "property": "code",
                            "op": "regex",
                            "value": bad_regex
                        }]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id(tag, rel),
                "stress_pathological",
                format!("regex/{tag}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", regex_vs),
                    p_res("tx-resource", small_cs.clone()),
                ]),
            ));
        }

        // 9. Adversarial XML watchdog cases (malformed XML, deeply nested XML tags, 24 KiB XML attr)
        cases.push(xml_post_case(
            next_id("xml-malformed-unclosed", rel),
            "stress_pathological",
            "xml/malformed-unclosed",
            rel,
            "/ValueSet/$expand",
            r#"<?xml version="1.0" encoding="UTF-8"?><Parameters xmlns="http://hl7.org/fhir"><parameter><name value="url"/><valueUri value="http://example.org/unclosed""#.to_string(),
        ));
        let deep_xml_open = r#"<extension url="http://example.org/e">"#.repeat(40);
        let deep_xml_close = "</extension>".repeat(40);
        cases.push(xml_post_case(
            next_id("xml-deep-nested", rel),
            "stress_pathological",
            "xml/deeply-nested-tags",
            rel,
            "/CodeSystem/$lookup",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Parameters xmlns="http://hl7.org/fhir"><parameter><name value="system"/><valueUri value="{ADMIN_GENDER}"/></parameter><parameter><name value="code"/><valueCode value="male">{deep_xml_open}{deep_xml_close}</valueCode></parameter></Parameters>"#
            ),
        ));
        cases.push(xml_post_case(
            next_id("xml-huge-code", rel),
            "stress_pathological",
            "xml/huge-code-24kb",
            rel,
            "/CodeSystem/$lookup",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Parameters xmlns="http://hl7.org/fhir"><parameter><name value="system"/><valueUri value="{ADMIN_GENDER}"/></parameter><parameter><name value="code"/><valueCode value="{huge_code}"/></parameter></Parameters>"#
            ),
        ));

        // 10. STU3 (/r3) adversarial watchdog cases
        if rel == "r3" {
            cases.push(xml_post_case(
                next_id("stu3-malformed-xml", rel),
                "stress_pathological",
                "stu3/malformed-xml",
                rel,
                "/CodeSystem/$validate-code",
                r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="code"/><<<bad>>>"#.to_string(),
            ));
            cases.push(FuzzCase::post(
                next_id("stu3-invalid-translate", rel),
                "stress_pathological",
                "stu3/invalid-translate-params",
                rel,
                "/ConceptMap/$translate",
                params(vec![
                    p_uri("url", "http://example.org/r3/ConceptMap/missing"),
                    p_str("bogusR3Param", "invalid"),
                ]),
            ));
            cases.push(
                FuzzCase::get(
                    next_id("stu3-metadata-xml", rel),
                    "stress_pathological",
                    "stu3/metadata-xml-watchdog",
                    rel,
                    "/metadata?mode=terminology&_format=application/fhir%2Bxml",
                )
                .with_header("Accept", "*/*"),
            );
        }
    }

    rng.shuffle(&mut cases);
    cases
}

#[allow(clippy::too_many_arguments)]
async fn run_phase4_target(
    target_name: &str,
    client: &reqwest::Client,
    endpoints: &BTreeMap<String, String>,
    cases: Arc<Vec<FuzzCase>>,
    seed: u64,
    workers: usize,
    rounds: usize,
    timeout_ms: u64,
) -> TargetAccum {
    let mut accum = TargetAccum::default();
    if endpoints.is_empty() || cases.is_empty() {
        return accum;
    }

    let barrier = Arc::new(Barrier::new(workers));
    let mut handles = Vec::with_capacity(workers);
    for w in 0..workers {
        let client = client.clone();
        let endpoints = endpoints.clone();
        let cases = Arc::clone(&cases);
        let barrier = Arc::clone(&barrier);
        let target_label = target_name.to_string();

        handles.push(tokio::spawn(async move {
            let mut local = TargetAccum::default();
            for r in 0..rounds {
                let schedule = build_worker_schedule(cases.len(), seed ^ 0x4444, w, r);
                barrier.wait().await;
                for idx in schedule {
                    let case = &cases[idx];
                    let Some(ep) = endpoints.get(&case.release) else {
                        continue;
                    };
                    let wr = send_with_watchdog(&client, ep, case, timeout_ms).await;
                    local.record_http(&target_label, case, &wr);
                }
            }
            local
        }));
    }
    for h in handles {
        if let Ok(local) = h.await {
            accum.merge(local);
        }
    }
    accum
}

async fn run_health_probe(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    rust_only: bool,
    timeout_ms: u64,
    rust_acc: &mut TargetAccum,
    js_acc: &mut TargetAccum,
) -> bool {
    let meta_case = FuzzCase::get(
        "p4-health-r4-metadata",
        "stress_health",
        "health/r4-metadata",
        "r4",
        "/metadata",
    );
    let lookup_case = FuzzCase::get(
        "p4-health-r4-lookup",
        "stress_health",
        "health/r4-lookup",
        "r4",
        "/CodeSystem/$lookup?system=http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender&code=male",
    );

    let r4_ep = release_ep(rust_base, "r4");
    let mut rust_ok = true;

    for (case, expected_rt) in [
        (&meta_case, "CapabilityStatement"),
        (&lookup_case, "Parameters"),
    ] {
        let wr = send_with_watchdog(client, &r4_ep, case, timeout_ms).await;
        rust_acc.record_http("rust", case, &wr);
        let body_rt = serde_json::from_str::<Value>(&wr.resp.raw_body)
            .ok()
            .and_then(|v| {
                v.get("resourceType")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            });
        if wr.timed_out
            || wr.resp.transport_error.is_some()
            || wr.resp.status != 200
            || body_rt.as_deref() != Some(expected_rt)
        {
            rust_ok = false;
            rust_acc.schema_errors += 1;
            rust_acc.push_failure(FailureSample {
                target: "rust".to_string(),
                kind: "health_probe_failed".to_string(),
                case_id: case.case_id.clone(),
                release: "r4".to_string(),
                status: wr.resp.status,
                elapsed_ms: wr.resp.elapsed_ms,
                detail: format!(
                    "expected HTTP 200 {expected_rt}, got status={} rt={body_rt:?}",
                    wr.resp.status
                ),
            });
        }
    }

    if !rust_only && let Some(js_r4) = js_urls.get("r4") {
        for (case, expected_rt) in [
            (&meta_case, "CapabilityStatement"),
            (&lookup_case, "Parameters"),
        ] {
            let wr = send_with_watchdog(client, js_r4, case, timeout_ms).await;
            js_acc.record_http("js", case, &wr);
            let body_rt = serde_json::from_str::<Value>(&wr.resp.raw_body)
                .ok()
                .and_then(|v| {
                    v.get("resourceType")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                });
            if wr.timed_out
                || wr.resp.transport_error.is_some()
                || wr.resp.status != 200
                || body_rt.as_deref() != Some(expected_rt)
            {
                js_acc.schema_errors += 1;
                js_acc.push_failure(FailureSample {
                    target: "js".to_string(),
                    kind: "js_health_probe_failed".to_string(),
                    case_id: case.case_id.clone(),
                    release: "r4".to_string(),
                    status: wr.resp.status,
                    elapsed_ms: wr.resp.elapsed_ms,
                    detail: format!(
                        "expected HTTP 200 {expected_rt}, got status={} rt={body_rt:?}",
                        wr.resp.status
                    ),
                });
            }
        }
    }

    rust_ok
}

// ---------------------------------------------------------------------------
// Orchestrator & Report rendering
// ---------------------------------------------------------------------------

fn build_rust_endpoints(rust_base: &str, releases: &[String]) -> BTreeMap<String, String> {
    releases
        .iter()
        .map(|rel| (rel.clone(), release_ep(rust_base, rel)))
        .collect()
}

/// Render human-readable Markdown report (`stress-report.md`).
pub fn render_stress_markdown(summary: &StressSummary) -> String {
    let mut md = String::new();
    let status_badge = if summary.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(md, "# `tx-fuzz stress` Report — **{status_badge}**\n");
    let _ = writeln!(
        md,
        "- **Seed**: `{}` | **Workers**: `{}` | **Rounds**: `{}` | **Watchdog Timeout**: `{}ms`",
        summary.config.seed,
        summary.config.workers,
        summary.config.rounds,
        summary.config.timeout_ms
    );
    let _ = writeln!(
        md,
        "- **Profile**: `{}` | **Releases**: `{}` | **Mode**: `{}` | **Total Elapsed**: `{:.2}s`\n",
        summary.config.profile,
        summary.config.releases.join(","),
        if summary.config.rust_only {
            "rust-only"
        } else {
            "rust+js"
        },
        summary.total_elapsed_sec
    );

    let _ = writeln!(md, "## Headline Counters\n");
    let _ = writeln!(md, "| Metric | Rust | JS |");
    let _ = writeln!(md, "| --- | ---: | ---: |");
    let _ = writeln!(
        md,
        "| Total Requests | {} | {} |",
        summary.rust_requests, summary.js_requests
    );
    let _ = writeln!(
        md,
        "| HTTP 5xx (`rust_5xx` / `js_5xx`) | {} | {} |",
        summary.rust_5xx, summary.js_5xx
    );
    let _ = writeln!(
        md,
        "| Timeouts (`rust_timeouts` / `js_timeouts`) | {} | {} |",
        summary.rust_timeouts, summary.js_timeouts
    );
    let _ = writeln!(
        md,
        "| Transport Errors (`rust_transport_errors`) | {} | {} |",
        summary.rust_transport_errors, summary.js_transport_errors
    );
    let _ = writeln!(
        md,
        "| Schema / Health Errors | {} | {} |",
        summary.rust_schema_errors, summary.js_schema_errors
    );
    let _ = writeln!(
        md,
        "| Determinism Mismatches (`determinism_mismatches`) | {} | {} |",
        summary.determinism_mismatches, summary.js_determinism_mismatches
    );
    let _ = writeln!(
        md,
        "| Cache-Bleed Errors (`cache_bleed_errors`) | {} | {} |",
        summary.cache_bleed_errors, summary.js_cache_bleed_errors
    );
    let _ = writeln!(
        md,
        "| Differential Unexplained (`differential_unexplained`) | {} | — |",
        summary.differential_unexplained
    );
    let _ = writeln!(
        md,
        "| Latency p50 / p95 / p99 / max (ms) | {:.1} / {:.1} / {:.1} / {:.1} | {:.1} / {:.1} / {:.1} / {:.1} |",
        summary.rust_latency.p50_ms,
        summary.rust_latency.p95_ms,
        summary.rust_latency.p99_ms,
        summary.rust_latency.max_ms,
        summary.js_latency.p50_ms,
        summary.js_latency.p95_ms,
        summary.js_latency.p99_ms,
        summary.js_latency.max_ms,
    );
    let _ = writeln!(
        md,
        "| Peak VmRSS (MiB) | {} | {} |",
        summary
            .rust_peak_rss_mb
            .map_or_else(|| "n/a".to_string(), |v| format!("{v:.2}")),
        summary
            .js_peak_rss_mb
            .map_or_else(|| "n/a".to_string(), |v| format!("{v:.2}")),
    );
    let _ = writeln!(
        md,
        "| Post-Storm Health Probe | {} | — |\n",
        if summary.health_probe_ok {
            "OK"
        } else {
            "FAILED"
        }
    );

    if !summary.failure_reasons.is_empty() {
        let _ = writeln!(md, "## Failure Reasons\n");
        for reason in &summary.failure_reasons {
            let _ = writeln!(md, "- {reason}");
        }
        let _ = writeln!(md);
    }

    let _ = writeln!(md, "## Per-Phase Breakdown\n");
    let _ = writeln!(
        md,
        "| Phase | Elapsed (s) | Rust Req | Rust 5xx | Rust TO | Determ | Bleed | Rust p50/p95/p99/max (ms) | Rust RSS before→peak→after (MiB) |"
    );
    let _ = writeln!(
        md,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    for p in &summary.phases {
        let rss_str = format!(
            "{}→{}→{}",
            p.rust_rss
                .before_mb
                .map_or_else(|| "n/a".to_string(), |v| format!("{v:.1}")),
            p.rust_rss
                .peak_mb
                .map_or_else(|| "n/a".to_string(), |v| format!("{v:.1}")),
            p.rust_rss
                .after_mb
                .map_or_else(|| "n/a".to_string(), |v| format!("{v:.1}")),
        );
        let _ = writeln!(
            md,
            "| `{}` | {:.2} | {} | {} | {} | {} | {} | {:.1}/{:.1}/{:.1}/{:.1} | {} |",
            p.phase,
            p.elapsed_sec,
            p.rust_requests,
            p.rust_5xx,
            p.rust_timeouts,
            p.determinism_mismatches,
            p.cache_bleed_errors,
            p.rust_latency.p50_ms,
            p.rust_latency.p95_ms,
            p.rust_latency.p99_ms,
            p.rust_latency.max_ms,
            rss_str
        );
    }
    let _ = writeln!(md);

    for p in &summary.phases {
        if !p.differential_tiers.is_empty() {
            let _ = writeln!(
                md,
                "### {} — Rust vs JS Baseline Differential Tiers (total={}, unexplained={})\n",
                p.phase, p.differential_total, p.differential_unexplained
            );
            for (tier, count) in &p.differential_tiers {
                let _ = writeln!(md, "- `{tier}`: {count}");
            }
            let _ = writeln!(md);
        }
        if !p.failure_samples.is_empty() {
            let _ = writeln!(
                md,
                "### {} — Diagnostic Samples ({})\n",
                p.phase,
                p.failure_samples.len()
            );
            for s in &p.failure_samples {
                let _ = writeln!(
                    md,
                    "- `[{}]` `{}` `{}` ({}, HTTP {}, {:.1}ms): {}",
                    s.target, s.kind, s.case_id, s.release, s.status, s.elapsed_ms, s.detail
                );
            }
            let _ = writeln!(md);
        }
    }

    md
}

/// Write `stress-summary.json` and `stress-report.md` into `out_dir`.
pub fn write_stress_artifacts(out_dir: &Path, summary: &StressSummary) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let json_path = out_dir.join("stress-summary.json");
    let md_path = out_dir.join("stress-report.md");

    let json_str = serde_json::to_string_pretty(summary)
        .map_err(|e| format!("serialize stress-summary.json: {e}"))?;
    fs::write(&json_path, format!("{json_str}\n"))
        .map_err(|e| format!("write {}: {e}", json_path.display()))?;

    let md = render_stress_markdown(summary);
    fs::write(&md_path, md).map_err(|e| format!("write {}: {e}", md_path.display()))?;
    Ok(())
}

/// Run the full 4-phase concurrency & stateful stress suite end-to-end.
pub async fn run_stress(cfg: &StressConfig) -> Result<StressSummary, String> {
    if cfg.workers == 0 {
        return Err("--workers must be >= 1".to_string());
    }
    if cfg.rounds == 0 {
        return Err("--rounds must be >= 1".to_string());
    }
    if cfg.timeout_ms == 0 {
        return Err("--timeout-ms must be >= 1".to_string());
    }
    let effective_releases = cfg.effective_releases();
    if effective_releases.is_empty() {
        return Err("--releases must contain at least one release (e.g. r4,r5)".to_string());
    }
    let include_r3 = cfg.include_r3 || effective_releases.iter().any(|r| r == "r3");

    let t_total = Instant::now();
    let editions = matched_editions(
        &cfg.profile,
        false,
        cfg.js_sqlite_v2,
        cfg.non_english_editions,
    );
    eprintln!(
        "[tx-fuzz stress] Sampling corpus (profile={}, editions={}, releases={}, include_r3={}, seed={}, workers={}, rounds={}, timeout_ms={}, rust_only={})...",
        cfg.profile,
        editions.len(),
        effective_releases.join(","),
        include_r3,
        cfg.seed,
        cfg.workers,
        cfg.rounds,
        cfg.timeout_ms,
        cfg.rust_only
    );
    let corpus = sample_corpus(&editions, cfg.seed, &effective_releases);

    fs::create_dir_all(&cfg.out_dir).map_err(|e| format!("{}: {e}", cfg.out_dir.display()))?;
    let mut srv_cfg = ServerPairConfig::with_options(
        cfg.out_dir.clone(),
        &cfg.profile,
        false,
        cfg.js_sqlite_v2,
        cfg.non_english_editions,
    );
    srv_cfg.rust_bin = cfg.rust_bin.clone();
    srv_cfg.js_root = cfg.js_root.clone();
    srv_cfg.releases = effective_releases.clone();
    srv_cfg.include_r3 = include_r3;
    srv_cfg.port_base = cfg.port_base;
    srv_cfg.editions = editions;

    eprintln!(
        "[tx-fuzz stress] Starting {}...",
        if cfg.rust_only {
            "Rust server (--rust-only)"
        } else {
            "Rust + JS server pair"
        }
    );
    let mut servers = if cfg.rust_only {
        RunningServers::start_rust_only(&srv_cfg)?
    } else {
        RunningServers::start(&srv_cfg)?
    };
    let rust_pid = servers.rust_pid();
    let js_pids = servers.js_pids();
    eprintln!(
        "[tx-fuzz stress] Ready: rust={} (pid={}) js={:?} (js_pids={:?}, {:.1}s)",
        servers.rust_base_url,
        rust_pid,
        servers.js_urls,
        js_pids,
        t_total.elapsed().as_secs_f64()
    );

    // Client timeout slightly above watchdog so watchdog cleanly attributes timeouts.
    let client_timeout = Duration::from_millis(cfg.timeout_ms.saturating_add(5_000));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(client_timeout)
        .pool_max_idle_per_host(cfg.workers * 2 + 16)
        .build()
        .map_err(|e| {
            servers.shutdown();
            format!("reqwest client: {e}")
        })?;

    let rust_endpoints = build_rust_endpoints(&servers.rust_base_url, &effective_releases);
    let run_nonce = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();

    let mut phases: Vec<PhaseReport> = Vec::with_capacity(4);
    let mut all_rust_latencies: Vec<f64> = Vec::new();
    let mut all_js_latencies: Vec<f64> = Vec::new();

    // ---------------- Phase 1: Parallel $closure Mutation Storm ----------------
    eprintln!("[tx-fuzz stress] Phase 1/4: Parallel $closure Mutation Storm...");
    {
        let t_p1 = Instant::now();
        let rss_mon = RssMonitor::start(rust_pid, js_pids.clone());
        let closure_pool = Arc::new(build_closure_concept_pool(&corpus, cfg.seed));

        let rust_acc = run_phase1_target(
            "rust",
            true,
            &client,
            &rust_endpoints,
            &effective_releases,
            Arc::clone(&closure_pool),
            &run_nonce,
            cfg.workers,
            cfg.rounds,
            cfg.timeout_ms,
        )
        .await;

        let js_acc = if !cfg.rust_only && !servers.js_urls.is_empty() {
            run_phase1_target(
                "js",
                false,
                &client,
                &servers.js_urls,
                &effective_releases,
                closure_pool,
                &run_nonce,
                cfg.workers,
                cfg.rounds,
                cfg.timeout_ms,
            )
            .await
        } else {
            TargetAccum::default()
        };

        let (rust_rss, js_rss) = rss_mon.finish().await;
        all_rust_latencies.extend(&rust_acc.latencies);
        all_js_latencies.extend(&js_acc.latencies);
        let mut failure_samples = rust_acc.failures;
        for f in js_acc.failures {
            if failure_samples.len() < MAX_FAILURE_SAMPLES_PER_PHASE {
                failure_samples.push(f);
            }
        }
        let p1 = PhaseReport {
            phase: "phase1_closure_storm".to_string(),
            description:
                "Parallel $closure Mutation Storm (disjoint tables + shared-table contention)"
                    .to_string(),
            elapsed_sec: round2(t_p1.elapsed().as_secs_f64()),
            rust_requests: rust_acc.requests,
            js_requests: js_acc.requests,
            rust_5xx: rust_acc.http_5xx,
            js_5xx: js_acc.http_5xx,
            rust_timeouts: rust_acc.timeouts,
            js_timeouts: js_acc.timeouts,
            rust_transport_errors: rust_acc.transport_errors,
            js_transport_errors: js_acc.transport_errors,
            rust_schema_errors: rust_acc.schema_errors,
            js_schema_errors: js_acc.schema_errors,
            determinism_mismatches: 0,
            js_determinism_mismatches: 0,
            cache_bleed_errors: 0,
            js_cache_bleed_errors: 0,
            differential_total: 0,
            differential_unexplained: 0,
            differential_tiers: BTreeMap::new(),
            rust_latency: compute_latency_stats(&rust_acc.latencies),
            js_latency: compute_latency_stats(&js_acc.latencies),
            rust_rss,
            js_rss,
            failure_samples,
        };
        eprintln!(
            "[tx-fuzz stress] Phase 1 done in {:.2}s (rust_req={}, rust_5xx={}, rust_to={}, schema_err={})",
            p1.elapsed_sec, p1.rust_requests, p1.rust_5xx, p1.rust_timeouts, p1.rust_schema_errors
        );
        phases.push(p1);
    }

    // ---------------- Phase 2: Concurrent Determinism & Heavy Mix Storm ----------------
    eprintln!("[tx-fuzz stress] Phase 2/4: Concurrent Determinism & Heavy Mix Storm...");
    {
        let (p2, p2_rust_lat, p2_js_lat) = run_phase2(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            &corpus,
            cfg,
            rust_pid,
            js_pids.clone(),
        )
        .await;
        all_rust_latencies.extend(p2_rust_lat);
        all_js_latencies.extend(p2_js_lat);
        eprintln!(
            "[tx-fuzz stress] Phase 2 done in {:.2}s (rust_req={}, rust_5xx={}, determ_err={}, diff_unexplained={})",
            p2.elapsed_sec,
            p2.rust_requests,
            p2.rust_5xx,
            p2.determinism_mismatches,
            p2.differential_unexplained
        );
        phases.push(p2);
    }

    // ---------------- Phase 3: Cross-Request tx-resource Session & Cache Churn ----------------
    eprintln!("[tx-fuzz stress] Phase 3/4: Cross-Request tx-resource Session & Cache Churn...");
    {
        let t_p3 = Instant::now();
        let rss_mon = RssMonitor::start(rust_pid, js_pids.clone());

        let rust_acc = run_phase3_target(
            "rust",
            &client,
            &rust_endpoints,
            &effective_releases,
            cfg.workers,
            cfg.rounds,
            cfg.timeout_ms,
        )
        .await;

        let js_acc = if !cfg.rust_only && !servers.js_urls.is_empty() {
            run_phase3_target(
                "js",
                &client,
                &servers.js_urls,
                &effective_releases,
                cfg.workers,
                cfg.rounds,
                cfg.timeout_ms,
            )
            .await
        } else {
            TargetAccum::default()
        };

        let (rust_rss, js_rss) = rss_mon.finish().await;
        all_rust_latencies.extend(&rust_acc.latencies);
        all_js_latencies.extend(&js_acc.latencies);
        let mut failure_samples = rust_acc.failures;
        for f in js_acc.failures {
            if failure_samples.len() < MAX_FAILURE_SAMPLES_PER_PHASE {
                failure_samples.push(f);
            }
        }
        let p3 = PhaseReport {
            phase: "phase3_tx_resource_churn".to_string(),
            description:
                "Cross-Request tx-resource Session & Cache Churn (shared canonical URLs, mixed X-Cache-Id)"
                    .to_string(),
            elapsed_sec: round2(t_p3.elapsed().as_secs_f64()),
            rust_requests: rust_acc.requests,
            js_requests: js_acc.requests,
            rust_5xx: rust_acc.http_5xx,
            js_5xx: js_acc.http_5xx,
            rust_timeouts: rust_acc.timeouts,
            js_timeouts: js_acc.timeouts,
            rust_transport_errors: rust_acc.transport_errors,
            js_transport_errors: js_acc.transport_errors,
            rust_schema_errors: rust_acc.schema_errors,
            js_schema_errors: js_acc.schema_errors,
            determinism_mismatches: 0,
            js_determinism_mismatches: 0,
            cache_bleed_errors: rust_acc.cache_bleed_errors,
            js_cache_bleed_errors: js_acc.cache_bleed_errors,
            differential_total: 0,
            differential_unexplained: 0,
            differential_tiers: BTreeMap::new(),
            rust_latency: compute_latency_stats(&rust_acc.latencies),
            js_latency: compute_latency_stats(&js_acc.latencies),
            rust_rss,
            js_rss,
            failure_samples,
        };
        eprintln!(
            "[tx-fuzz stress] Phase 3 done in {:.2}s (rust_req={}, rust_5xx={}, cache_bleed={})",
            p3.elapsed_sec, p3.rust_requests, p3.rust_5xx, p3.cache_bleed_errors
        );
        phases.push(p3);
    }

    // ---------------- Phase 4: Adversarial Pathological Latency & Crash Watchdog ----------------
    eprintln!("[tx-fuzz stress] Phase 4/4: Adversarial Pathological Latency & Crash Watchdog...");
    let health_probe_ok: bool;
    {
        let t_p4 = Instant::now();
        let rss_mon = RssMonitor::start(rust_pid, js_pids.clone());
        let p4_cases = Arc::new(build_phase4_workload(cfg.seed, &effective_releases));

        let mut rust_acc = run_phase4_target(
            "rust",
            &client,
            &rust_endpoints,
            Arc::clone(&p4_cases),
            cfg.seed,
            cfg.workers,
            cfg.rounds,
            cfg.timeout_ms,
        )
        .await;

        let mut js_acc = if !cfg.rust_only && !servers.js_urls.is_empty() {
            run_phase4_target(
                "js",
                &client,
                &servers.js_urls,
                p4_cases,
                cfg.seed,
                cfg.workers,
                cfg.rounds,
                cfg.timeout_ms,
            )
            .await
        } else {
            TargetAccum::default()
        };

        health_probe_ok = run_health_probe(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            cfg.rust_only,
            cfg.timeout_ms,
            &mut rust_acc,
            &mut js_acc,
        )
        .await;

        let (rust_rss, js_rss) = rss_mon.finish().await;
        all_rust_latencies.extend(&rust_acc.latencies);
        all_js_latencies.extend(&js_acc.latencies);
        let mut failure_samples = rust_acc.failures;
        for f in js_acc.failures {
            if failure_samples.len() < MAX_FAILURE_SAMPLES_PER_PHASE {
                failure_samples.push(f);
            }
        }
        let p4 = PhaseReport {
            phase: "phase4_pathological_watchdog".to_string(),
            description:
                "Adversarial Pathological Latency & Crash Watchdog + Post-Storm Health Probe"
                    .to_string(),
            elapsed_sec: round2(t_p4.elapsed().as_secs_f64()),
            rust_requests: rust_acc.requests,
            js_requests: js_acc.requests,
            rust_5xx: rust_acc.http_5xx,
            js_5xx: js_acc.http_5xx,
            rust_timeouts: rust_acc.timeouts,
            js_timeouts: js_acc.timeouts,
            rust_transport_errors: rust_acc.transport_errors,
            js_transport_errors: js_acc.transport_errors,
            rust_schema_errors: rust_acc.schema_errors,
            js_schema_errors: js_acc.schema_errors,
            determinism_mismatches: 0,
            js_determinism_mismatches: 0,
            cache_bleed_errors: 0,
            js_cache_bleed_errors: 0,
            differential_total: 0,
            differential_unexplained: 0,
            differential_tiers: BTreeMap::new(),
            rust_latency: compute_latency_stats(&rust_acc.latencies),
            js_latency: compute_latency_stats(&js_acc.latencies),
            rust_rss,
            js_rss,
            failure_samples,
        };
        eprintln!(
            "[tx-fuzz stress] Phase 4 done in {:.2}s (rust_req={}, rust_5xx={}, rust_to={}, health_ok={})",
            p4.elapsed_sec, p4.rust_requests, p4.rust_5xx, p4.rust_timeouts, health_probe_ok
        );
        phases.push(p4);
    }

    servers.shutdown();

    // Aggregate headline counters across all 4 phases
    let rust_requests: usize = phases.iter().map(|p| p.rust_requests).sum();
    let js_requests: usize = phases.iter().map(|p| p.js_requests).sum();
    let rust_5xx: usize = phases.iter().map(|p| p.rust_5xx).sum();
    let js_5xx: usize = phases.iter().map(|p| p.js_5xx).sum();
    let rust_timeouts: usize = phases.iter().map(|p| p.rust_timeouts).sum();
    let js_timeouts: usize = phases.iter().map(|p| p.js_timeouts).sum();
    let rust_transport_errors: usize = phases.iter().map(|p| p.rust_transport_errors).sum();
    let js_transport_errors: usize = phases.iter().map(|p| p.js_transport_errors).sum();
    let rust_schema_errors: usize = phases.iter().map(|p| p.rust_schema_errors).sum();
    let js_schema_errors: usize = phases.iter().map(|p| p.js_schema_errors).sum();
    let determinism_mismatches: usize = phases.iter().map(|p| p.determinism_mismatches).sum();
    let js_determinism_mismatches: usize = phases.iter().map(|p| p.js_determinism_mismatches).sum();
    let cache_bleed_errors: usize = phases.iter().map(|p| p.cache_bleed_errors).sum();
    let js_cache_bleed_errors: usize = phases.iter().map(|p| p.js_cache_bleed_errors).sum();
    let differential_unexplained: usize = phases.iter().map(|p| p.differential_unexplained).sum();

    let rust_peak_rss_mb = phases
        .iter()
        .filter_map(|p| p.rust_rss.peak_mb)
        .reduce(f64::max);
    let mut js_peak_rss_by_release_mb: BTreeMap<String, f64> = BTreeMap::new();
    for p in &phases {
        for (rel, rss) in &p.js_rss {
            if let Some(pk) = rss.peak_mb {
                js_peak_rss_by_release_mb
                    .entry(rel.clone())
                    .and_modify(|cur| *cur = cur.max(pk))
                    .or_insert(pk);
            }
        }
    }
    let js_peak_rss_mb = js_peak_rss_by_release_mb.values().copied().reduce(f64::max);

    let mut failure_reasons = Vec::new();
    if rust_5xx > 0 {
        failure_reasons.push(format!("rust_5xx={rust_5xx}"));
    }
    if rust_transport_errors > 0 {
        failure_reasons.push(format!("rust_transport_errors={rust_transport_errors}"));
    }
    if rust_timeouts > 0 {
        failure_reasons.push(format!("rust_timeouts={rust_timeouts}"));
    }
    if rust_schema_errors > 0 {
        failure_reasons.push(format!("rust_schema_errors={rust_schema_errors}"));
    }
    if determinism_mismatches > 0 {
        failure_reasons.push(format!("determinism_mismatches={determinism_mismatches}"));
    }
    if cache_bleed_errors > 0 {
        failure_reasons.push(format!("cache_bleed_errors={cache_bleed_errors}"));
    }
    if !health_probe_ok {
        failure_reasons.push("post-storm health probe failed".to_string());
    }
    let passed = failure_reasons.is_empty();

    let summary = StressSummary {
        passed,
        config: cfg.clone(),
        total_elapsed_sec: round2(t_total.elapsed().as_secs_f64()),
        rust_requests,
        js_requests,
        rust_5xx,
        js_5xx,
        rust_timeouts,
        js_timeouts,
        rust_transport_errors,
        js_transport_errors,
        rust_schema_errors,
        js_schema_errors,
        determinism_mismatches,
        js_determinism_mismatches,
        cache_bleed_errors,
        js_cache_bleed_errors,
        differential_unexplained,
        rust_latency: compute_latency_stats(&all_rust_latencies),
        js_latency: compute_latency_stats(&all_js_latencies),
        rust_peak_rss_mb,
        js_peak_rss_mb,
        js_peak_rss_by_release_mb,
        health_probe_ok,
        phases,
        failure_reasons,
    };

    write_stress_artifacts(&cfg.out_dir, &summary)?;
    print!("{}", render_stress_markdown(&summary));
    eprintln!(
        "[tx-fuzz stress] Wrote stress-summary.json & stress-report.md to {} ({:.2}s total)",
        cfg.out_dir.display(),
        summary.total_elapsed_sec
    );

    if !summary.passed {
        return Err(format!(
            "stress run failed: {}",
            summary.failure_reasons.join(", ")
        ));
    }
    Ok(summary)
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::EditionSample;

    #[test]
    fn test_parse_proc_status_vm_rss_kb() {
        let sample = "\
Name:\tfhirsmith-next
Umask:\t0022
State:\tS (sleeping)
Tgid:\t12345
VmPeak:\t 1024000 kB
VmSize:\t  987654 kB
VmRSS:\t  262144 kB
RssAnon:\t  200000 kB
Threads:\t16
";
        assert_eq!(parse_proc_status_vm_rss_kb(sample), Some(262_144));

        // Compact spacing without unit suffix
        assert_eq!(parse_proc_status_vm_rss_kb("VmRSS:4096\n"), Some(4096));
        // Missing VmRSS line
        assert_eq!(
            parse_proc_status_vm_rss_kb("Name:\tfoo\nVmSize:\t100 kB\n"),
            None
        );
        // Non-numeric VmRSS value
        assert_eq!(parse_proc_status_vm_rss_kb("VmRSS:\tnotanumber kB\n"), None);

        // Live self-process smoke check on Linux
        let my_pid = std::process::id();
        let my_rss = read_process_rss_mb(my_pid);
        assert!(
            my_rss.is_some_and(|mb| mb > 0.0),
            "expected positive VmRSS for current process"
        );
        assert_eq!(read_process_rss_mb(0), None);
    }

    #[test]
    fn test_compute_percentile_and_latency_stats() {
        assert_eq!(compute_percentile(&[], 50.0), 0.0);
        assert_eq!(compute_percentile(&[42.5], 99.0), 42.5);
        assert_eq!(compute_latency_stats(&[]), LatencyStats::default());

        let sorted = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(compute_percentile(&sorted, 0.0), 1.0);
        assert_eq!(compute_percentile(&sorted, 50.0), 3.0);
        assert_eq!(compute_percentile(&sorted, 100.0), 5.0);

        // 100 samples 1.0..=100.0 in unsorted order
        let mut samples: Vec<f64> = (1..=100).map(|i| i as f64).collect();
        samples.reverse();
        let stats = compute_latency_stats(&samples);
        assert_eq!(stats.count, 100);
        assert_eq!(stats.min_ms, 1.0);
        assert_eq!(stats.max_ms, 100.0);
        assert_eq!(stats.mean_ms, 50.5);
        assert_eq!(stats.p50_ms, 50.5);
        assert_eq!(stats.p95_ms, 95.05);
        assert_eq!(stats.p99_ms, 99.01);
        assert!(stats.min_ms <= stats.p50_ms);
        assert!(stats.p50_ms <= stats.p95_ms);
        assert!(stats.p95_ms <= stats.p99_ms);
        assert!(stats.p99_ms <= stats.max_ms);
    }

    #[test]
    fn test_cache_bleed_checkers() {
        // 1. Clean $expand response for worker 3, round 1
        let clean_expand = HttpResponse {
            status: 200,
            raw_body: json!({
                "resourceType": "ValueSet",
                "expansion": {
                    "contains": [
                        { "system": STRESS_SHARED_CS_URL, "code": "code-w3-r1-a", "display": "Worker 3 Round 1 Alpha" },
                        { "system": STRESS_SHARED_CS_URL, "code": "code-w3-r1-b", "display": "Worker 3 Round 1 Beta" }
                    ]
                }
            })
            .to_string(),
            ..Default::default()
        };
        let v = check_expand_cache_bleed(
            &clean_expand,
            3,
            &[
                ("code-w3-r1-a", "Worker 3 Round 1 Alpha"),
                ("code-w3-r1-b", "Worker 3 Round 1 Beta"),
            ],
        );
        assert!(v.is_empty(), "expected clean expand, got {v:?}");

        // 2. Foreign worker code & display leaked into worker 3's $expand
        let leaked_expand = HttpResponse {
            status: 200,
            raw_body: json!({
                "resourceType": "ValueSet",
                "expansion": {
                    "contains": [
                        { "system": STRESS_SHARED_CS_URL, "code": "code-w7-r1-a", "display": "Worker 7 Round 1 Alpha" }
                    ]
                }
            })
            .to_string(),
            ..Default::default()
        };
        let v = check_expand_cache_bleed(
            &leaked_expand,
            3,
            &[("code-w3-r1-a", "Worker 3 Round 1 Alpha")],
        );
        assert!(v.iter().any(|x| matches!(
            x,
            CacheBleedViolation::ForeignWorkerLeak { own_worker: 3, .. }
        )));
        assert!(
            v.iter()
                .any(|x| matches!(x, CacheBleedViolation::MissingOwnCode { .. }))
        );

        // 3. Positive $validate-code: clean vs wrong display
        let pos_ok = HttpResponse {
            status: 200,
            raw_body: params(vec![
                p_bool("result", true),
                p_str("display", "Worker 2 Round 0 Alpha"),
            ])
            .to_string(),
            ..Default::default()
        };
        assert!(
            check_validate_positive_cache_bleed(&pos_ok, 2, "Worker 2 Round 0 Alpha").is_empty()
        );

        let pos_leaked = HttpResponse {
            status: 200,
            raw_body: params(vec![
                p_bool("result", true),
                p_str("display", "Worker 9 Round 0 Alpha"),
            ])
            .to_string(),
            ..Default::default()
        };
        let v_pos = check_validate_positive_cache_bleed(&pos_leaked, 2, "Worker 2 Round 0 Alpha");
        assert!(v_pos.iter().any(|x| matches!(
            x,
            CacheBleedViolation::ForeignWorkerLeak { own_worker: 2, .. }
        )));
        assert!(
            v_pos
                .iter()
                .any(|x| matches!(x, CacheBleedViolation::WrongDisplay { .. }))
        );

        // 4. Negative $validate-code: echoing probed foreign code in message is allowed when result=false,
        //    but result=true OR leaking another worker's display is caught!
        let neg_ok = HttpResponse {
            status: 200,
            raw_body: params(vec![
                p_bool("result", false),
                p_str(
                    "message",
                    "The code 'code-w4-r0-a' is not valid in the system",
                ),
            ])
            .to_string(),
            ..Default::default()
        };
        assert!(check_validate_negative_cache_bleed(&neg_ok, 3, "code-w4-r0-a").is_empty());

        let neg_bleed = HttpResponse {
            status: 200,
            raw_body: params(vec![
                p_bool("result", true),
                p_str("display", "Worker 4 Round 0 Alpha"),
            ])
            .to_string(),
            ..Default::default()
        };
        let v_neg = check_validate_negative_cache_bleed(&neg_bleed, 3, "code-w4-r0-a");
        assert!(v_neg.iter().any(|x| matches!(
            x,
            CacheBleedViolation::WrongValidationResult {
                expected: false,
                actual: Some(true)
            }
        )));
        assert!(v_neg.iter().any(|x| matches!(
            x,
            CacheBleedViolation::ForeignWorkerLeak { own_worker: 3, .. }
        )));
    }

    #[test]
    fn test_seeded_workload_determinism_and_coverage() {
        let mut corpus = FuzzCorpus::default();
        corpus.by_system.insert(
            SCT.to_string(),
            vec![EditionSample {
                name: "sct-intl-test".to_string(),
                system: SCT.to_string(),
                version: Some(
                    "http://snomed.info/sct/900000000000207008/version/20260701".to_string(),
                ),
                parent_child: vec![
                    ("44054006".to_string(), "73211009".to_string()),
                    ("46635009".to_string(), "73211009".to_string()),
                ],
                ..Default::default()
            }],
        );
        corpus.by_system.insert(
            LOINC.to_string(),
            vec![EditionSample {
                name: "loinc-test".to_string(),
                system: LOINC.to_string(),
                version: Some("2.83".to_string()),
                ..Default::default()
            }],
        );

        let releases = vec!["r4".to_string(), "r5".to_string()];
        let w1 = build_phase2_workload(&corpus, 20261206, &releases);
        let w2 = build_phase2_workload(&corpus, 20261206, &releases);
        let w3 = build_phase2_workload(&corpus, 99999999, &releases);

        // Byte-for-byte deterministic with same seed
        assert_eq!(
            serde_json::to_string(&w1).unwrap(),
            serde_json::to_string(&w2).unwrap()
        );
        // Different seed yields a different order/selection
        assert_ne!(
            w1.iter().map(|c| &c.case_id).collect::<Vec<_>>(),
            w3.iter().map(|c| &c.case_id).collect::<Vec<_>>()
        );

        // Verify all 7 Phase 2 categories are represented
        let subkinds: Vec<&str> = w1.iter().map(|c| c.subkind.as_str()).collect();
        for expected in [
            "ecl/rolegroup-cardinality",
            "ecl/history",
            "scg/lookup",
            "scg/validate-code",
            "scg/subsumes",
            "vcl/expand",
            "loinc/multi-axis-expand",
            "snomed/multilingual-expand",
            "translate/inline-cm",
            "stored-expansion/validate-code-hit",
            "stored-expansion/validate-code-miss",
        ] {
            assert!(
                subkinds.contains(&expected),
                "missing Phase 2 category `{expected}` in {subkinds:?}"
            );
        }

        // Verify Phase 4 pathological workload determinism & coverage
        let p4_a = build_phase4_workload(20261206, &releases);
        let p4_b = build_phase4_workload(20261206, &releases);
        assert_eq!(
            serde_json::to_string(&p4_a).unwrap(),
            serde_json::to_string(&p4_b).unwrap()
        );
        let p4_subkinds: Vec<&str> = p4_a.iter().map(|c| c.subkind.as_str()).collect();
        for expected in [
            "ecl/deep-parens-balanced",
            "ecl/deep-parens-unbalanced",
            "vcl/deep-parens-balanced",
            "vcl/deep-parens-unbalanced",
            "valueset/5-hop-cycle",
            "paging/count-100000-small-cs",
            "paging/count-0-offset-99999999",
            "strings/escaped-control-unicode",
            "strings/huge-code-24kb",
            "regex/regex-unclosed",
            "regex/regex-redos",
        ] {
            assert!(
                p4_subkinds.contains(&expected),
                "missing Phase 4 pathological case `{expected}`"
            );
        }

        // Verify per-worker schedule determinism
        assert_eq!(
            build_worker_schedule(16, 20261206, 3, 2),
            build_worker_schedule(16, 20261206, 3, 2)
        );
        assert_ne!(
            build_worker_schedule(16, 20261206, 3, 2),
            build_worker_schedule(16, 20261206, 4, 2)
        );
    }

    #[test]
    fn test_check_determinism() {
        let base = HttpResponse {
            status: 200,
            raw_body: json!({
                "resourceType": "ValueSet",
                "expansion": {
                    "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
                    "timestamp": "2026-12-06T12:00:00Z",
                    "contains": [{ "code": "male", "display": "Male" }]
                }
            })
            .to_string(),
            ..Default::default()
        };
        // Different UUID & timestamp only -> deterministic match
        let same = HttpResponse {
            status: 200,
            raw_body: json!({
                "resourceType": "ValueSet",
                "expansion": {
                    "identifier": "urn:uuid:aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
                    "timestamp": "2026-12-06T12:00:05Z",
                    "contains": [{ "code": "male", "display": "Male" }]
                }
            })
            .to_string(),
            ..Default::default()
        };
        assert!(check_determinism(&base, &same).is_ok());

        // Semantic divergence -> caught
        let diverged = HttpResponse {
            status: 200,
            raw_body: json!({
                "resourceType": "ValueSet",
                "expansion": {
                    "identifier": "urn:uuid:aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
                    "timestamp": "2026-12-06T12:00:05Z",
                    "contains": [{ "code": "female", "display": "Female" }]
                }
            })
            .to_string(),
            ..Default::default()
        };
        assert!(check_determinism(&base, &diverged).is_err());

        // Status mismatch -> caught
        let status_diff = HttpResponse {
            status: 422,
            raw_body: base.raw_body.clone(),
            ..Default::default()
        };
        assert!(check_determinism(&base, &status_diff).is_err());

        // Duplicate JSON keys -> caught
        let dup_keys = HttpResponse {
            status: 200,
            raw_body: r#"{"resourceType":"Parameters","parameter":[],"parameter":[]}"#.to_string(),
            ..Default::default()
        };
        assert!(check_determinism(&dup_keys, &dup_keys).is_err());

        // XML determinism: changing UUID urn & timestamp -> match; changing code -> caught
        let xml_base = HttpResponse {
            status: 200,
            raw_body: r#"<?xml version="1.0" encoding="UTF-8"?><ValueSet xmlns="http://hl7.org/fhir"><expansion><identifier value="urn:uuid:11111111-2222-4333-8444-555555555555"/><timestamp value="2026-12-06T12:00:00Z"/><contains><code value="male"/></contains></expansion></ValueSet>"#.to_string(),
            ..Default::default()
        };
        let xml_same = HttpResponse {
            status: 200,
            raw_body: r#"<?xml version="1.0" encoding="UTF-8"?><ValueSet xmlns="http://hl7.org/fhir"><expansion><identifier value="urn:uuid:aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"/><timestamp value="2026-12-06T12:00:09Z"/><contains><code value="male"/></contains></expansion></ValueSet>"#.to_string(),
            ..Default::default()
        };
        let xml_diff = HttpResponse {
            status: 200,
            raw_body: r#"<?xml version="1.0" encoding="UTF-8"?><ValueSet xmlns="http://hl7.org/fhir"><expansion><identifier value="urn:uuid:aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"/><timestamp value="2026-12-06T12:00:09Z"/><contains><code value="female"/></contains></expansion></ValueSet>"#.to_string(),
            ..Default::default()
        };
        assert!(check_determinism(&xml_base, &xml_same).is_ok());
        assert!(check_determinism(&xml_base, &xml_diff).is_err());
    }

    #[test]
    fn test_xml_and_stu3_stress_mix_coverage_and_config() {
        let mut cfg = StressConfig::default();
        assert_eq!(cfg.effective_releases(), vec!["r4", "r5"]);
        cfg.include_r3 = true;
        assert_eq!(cfg.effective_releases(), vec!["r4", "r5", "r3"]);

        let corpus = FuzzCorpus::default();
        let releases = cfg.effective_releases();
        let p2 = build_phase2_workload(&corpus, 20261206, &releases);
        let p2_subkinds: Vec<&str> = p2.iter().map(|c| c.subkind.as_str()).collect();
        for expected in [
            "xml/metadata-get",
            "xml/expand-post",
            "xml/validate-code-post",
            "xml/lookup-post",
            "stu3/metadata-get",
            "stu3/metadata-terminology",
            "stu3/expand-inline",
            "stu3/validate-code",
            "stu3/lookup",
            "stu3/translate",
            "stu3/xml-expand-post",
        ] {
            assert!(
                p2_subkinds.contains(&expected),
                "missing Phase 2 XML/STU3 subkind `{expected}`"
            );
        }
        // Verify STU3 cases in Phase 2 have zero valueCanonical
        for c in p2.iter().filter(|c| c.release == "r3") {
            if let Some(ref b) = c.body {
                assert!(
                    !b.to_string().contains("valueCanonical"),
                    "stress Phase 2 R3 case '{}' must not contain valueCanonical",
                    c.case_id
                );
            }
        }

        let p4 = build_phase4_workload(20261206, &releases);
        let p4_subkinds: Vec<&str> = p4.iter().map(|c| c.subkind.as_str()).collect();
        for expected in [
            "xml/malformed-unclosed",
            "xml/deeply-nested-tags",
            "xml/huge-code-24kb",
            "stu3/malformed-xml",
            "stu3/invalid-translate-params",
            "stu3/metadata-xml-watchdog",
        ] {
            assert!(
                p4_subkinds.contains(&expected),
                "missing Phase 4 XML/STU3 subkind `{expected}`"
            );
        }
    }

    #[tokio::test]
    async fn test_active_worker_assignments_prevents_partial_endpoint_barrier_deadlock() {
        let releases = vec!["r4".to_string(), "r5".to_string(), "r3".to_string()];
        let mut endpoints = BTreeMap::new();
        endpoints.insert("r4".to_string(), "http://127.0.0.1:1/r4".to_string());
        // r5 and r3 intentionally absent — previously Barrier::new(6) deadlocked with 2 spawned tasks.
        let assignments = active_worker_assignments(6, &releases, &endpoints);
        assert_eq!(assignments.len(), 2);
        assert_eq!(assignments[0].0, 0);
        assert_eq!(assignments[1].0, 3);

        let barrier = Arc::new(Barrier::new(assignments.len()));
        let mut handles = Vec::with_capacity(assignments.len());
        for (w, _rel, _ep) in assignments {
            let b = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                b.wait().await;
                w
            }));
        }
        let completed = tokio::time::timeout(Duration::from_secs(2), async move {
            let mut out = Vec::new();
            for h in handles {
                out.push(h.await.unwrap());
            }
            out
        })
        .await
        .expect("barrier with filtered active assignments must not deadlock");
        assert_eq!(completed, vec![0, 3]);

        // Disjoint releases/endpoints yields empty assignments rather than a zero-task barrier hang.
        let mut other = BTreeMap::new();
        other.insert("r6".to_string(), "http://127.0.0.1:1/r6".to_string());
        assert!(active_worker_assignments(4, &releases, &other).is_empty());
    }
}
