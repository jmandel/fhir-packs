//! Oracle-free metamorphic and algebraic property fuzzer (`tx-fuzz metamorphic`)
//! for `fhirsmith-next` (with optional `--js-url` cross-checking to classify
//! discovered violations as Rust-only vs shared Rust+JS).
//!
//! Tests 9 oracle-free algebraic & semantic invariants against live servers:
//! 1. **Paging Stitch Invariant** (`paging`):
//!    Concatenating paged `$expand` windows `[0..k) + [k..2k) + ...` across diverse
//!    ValueSets, editions, filters, and page sizes `k ∈ {1, 2, 3, 5, 7, 13}` yields
//!    consistent `total`, zero duplicates, zero skips, and the exact same sequence
//!    as the unpaged/windowed baseline, plus boundary checks (`count=0`, `offset=total`,
//!    `offset=total+5`).
//! 2. **`$expand` ↔ `$validate-code` Round-Trip Consistency** (`roundtrip`):
//!    Every non-abstract code returned by `$expand` (including nested children) MUST
//!    validate `result=true` against the same ValueSet (and with its returned `display`),
//!    while excluded codes (`compose.exclude`) and inactive codes under `activeOnly=true`
//!    MUST validate `result=false`.
//! 3. **`$subsumes` Algebraic Laws + `is-a` Expansion Agreement** (`subsumes`):
//!    Reflexivity, antisymmetry/duality, transitivity, `codeA/codeB` vs `codingA/codingB`
//!    agreement, and exact agreement with `concept is-a` `$expand` across inline trees,
//!    multi-parent DAGs, THO hierarchies, SNOMED CT, LOINC, ICD-11, and UCUM.
//! 4. **JSON ↔ XML Semantic Equivalence** (`xml`):
//!    Across `/r3`, `/r4`, `/r5`, and `/r6`, equivalent JSON and FHIR XML requests across
//!    `$expand`, `$validate-code`, `$lookup`, `$translate`, `$subsumes`, `$compare`,
//!    `$batch-validate-code`, `$closure`, and `GET /CodeSystem`/`/ValueSet` searches
//!    MUST produce identical status codes, valid XSD-ordered FHIR XML, and semantically
//!    equivalent canonicalized responses.
//! 5. **Cold-vs-Warm Determinism & Cross-Release / Session Isolation** (`determinism`):
//!    Repeated sequential & concurrent calls produce identical canonical responses,
//!    with zero cache/state leakage across `/r3`/`/r4`/`/r5`/`/r6`, `X-Cache-Id` sessions,
//!    or concurrent/interleaved `$closure` tables.
//! 6. **Batch vs Single Equivalence** (`batch`):
//!    `$batch-validate-code` entry `i` MUST equal standalone `$validate-code` for the same
//!    input across `CodeSystem` and `ValueSet` endpoints and R3/R4/R5/R6.
//! 7. **Encoding Equivalence** (`encoding`):
//!    `GET` == `POST` JSON (`application/fhir+json`) == `POST` `application/x-www-form-urlencoded`
//!    == `POST` XML (`application/fhir+xml`) for the same operation across R3/R4/R5/R6.
//! 8. **ValueSet Compose Set Algebra** (`algebra`):
//!    `expand(A ∪ B) == expand(A) ∪ expand(B)`, `expand(A \ B) == expand(A) \ expand(B)`,
//!    and `validate(A ∩ B, x) == validate(A, x) ∧ validate(B, x)` across explicit includes,
//!    excludes, property/hierarchy filters, VCL, and SNOMED ECL.
//! 9. **`$closure` Batching-Order Invariance** (`closure_order`):
//!    Sending concepts one-by-one vs in single/shuffled/reverse batches yields the exact same
//!    final closure graph (normalized concept pairs) and incremental delta union across releases.

mod client;
mod fixtures;
mod laws;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::comparator::truncate_chars;
use crate::sampler::sample_corpus;
use crate::server_pair::matched_editions;
use crate::types::FuzzCorpus;

use client::MetaClient;

pub use client::{ExpandedConcept, flatten_contains};
pub use laws::pure::{
    ClosureEdge, EncParam, EncParamKind, check_set_difference_law,
    check_set_intersection_expand_law, check_set_intersection_validate_law, check_set_union_law,
    check_subsumes_transitivity, compare_batch_entry_to_single, compare_four_encodings,
    concept_code_set, enc_params_to_fhir_parameters, encode_form_query,
    extract_batch_validation_entries, extract_closure_edges, make_shuffled_batches,
    merge_batch_entry_params, normalize_for_xml_json_cmp, subsumes_dual,
    validate_and_convert_fhir_xml, verify_closure_order_invariance, verify_paging_stitch,
};

// ---------------------------------------------------------------------------
// Public configuration, invariant enums & summary types
// ---------------------------------------------------------------------------

/// The 9 oracle-free metamorphic invariants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvariantKind {
    PagingStitch,
    ExpandValidateRoundTrip,
    SubsumesLaws,
    JsonXmlEquivalence,
    DeterminismIsolation,
    BatchSingleEquivalence,
    EncodingEquivalence,
    ComposeSetAlgebra,
    ClosureOrderInvariance,
}

impl InvariantKind {
    pub const ALL: [Self; 9] = [
        Self::PagingStitch,
        Self::ExpandValidateRoundTrip,
        Self::SubsumesLaws,
        Self::JsonXmlEquivalence,
        Self::DeterminismIsolation,
        Self::BatchSingleEquivalence,
        Self::EncodingEquivalence,
        Self::ComposeSetAlgebra,
        Self::ClosureOrderInvariance,
    ];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::PagingStitch => "paging",
            Self::ExpandValidateRoundTrip => "roundtrip",
            Self::SubsumesLaws => "subsumes",
            Self::JsonXmlEquivalence => "xml",
            Self::DeterminismIsolation => "determinism",
            Self::BatchSingleEquivalence => "batch",
            Self::EncodingEquivalence => "encoding",
            Self::ComposeSetAlgebra => "algebra",
            Self::ClosureOrderInvariance => "closure_order",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::PagingStitch => "1. Paging Stitch Invariant",
            Self::ExpandValidateRoundTrip => "2. $expand <-> $validate-code Round-Trip",
            Self::SubsumesLaws => "3. $subsumes Algebraic Laws + is-a Agreement",
            Self::JsonXmlEquivalence => "4. JSON <-> XML Semantic Equivalence",
            Self::DeterminismIsolation => "5. Determinism & Cross-Release/Session Isolation",
            Self::BatchSingleEquivalence => {
                "6. $batch-validate-code <-> $validate-code Equivalence"
            }
            Self::EncodingEquivalence => "7. GET/JSON/Form/XML Encoding Equivalence",
            Self::ComposeSetAlgebra => "8. ValueSet Compose Set Algebra (Union/Diff/Intersect)",
            Self::ClosureOrderInvariance => "9. $closure Batching-Order Invariance",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "1" | "paging" | "paging_stitch" | "paging-stitch" => Some(Self::PagingStitch),
            "2" | "roundtrip" | "round-trip" | "expand_validate" | "expand-validate" => {
                Some(Self::ExpandValidateRoundTrip)
            }
            "3" | "subsumes" | "subsumes_laws" | "subsumes-laws" => Some(Self::SubsumesLaws),
            "4" | "xml" | "json_xml" | "json-xml" | "json_xml_equiv" => {
                Some(Self::JsonXmlEquivalence)
            }
            "5" | "determinism" | "isolation" | "determinism_isolation" => {
                Some(Self::DeterminismIsolation)
            }
            "6" | "batch" | "batch_single" | "batch-single" | "batch_validate"
            | "batch-validate" => Some(Self::BatchSingleEquivalence),
            "7" | "encoding" | "encodings" | "encoding_equiv" | "encoding-equiv" | "form" => {
                Some(Self::EncodingEquivalence)
            }
            "8" | "algebra" | "set_algebra" | "set-algebra" | "compose_algebra"
            | "compose-algebra" => Some(Self::ComposeSetAlgebra),
            "9" | "closure_order" | "closure-order" | "closure_invariance"
            | "closure-invariance" | "closure" => Some(Self::ClosureOrderInvariance),
            _ => None,
        }
    }
}

/// Optional JS cross-check classification for a Rust invariant violation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum JsCrossCheck {
    /// Rust violated the invariant, while JS passed the exact same check.
    RustOnly,
    /// BOTH Rust and JS violated the invariant with the same violation category.
    SharedRustAndJs(String),
    /// Both failed, with different failure details.
    JsFailedDifferently(String),
    /// JS server was not configured or did not serve this release.
    NotChecked,
}

/// Result of one oracle-free metamorphic check.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetaCheckResult {
    pub check_id: String,
    pub invariant: InvariantKind,
    pub subkind: String,
    pub release: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub violation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    pub js_cross_check: JsCrossCheck,
}

impl MetaCheckResult {
    fn pass(
        check_id: impl Into<String>,
        invariant: InvariantKind,
        subkind: impl Into<String>,
        release: impl Into<String>,
    ) -> Self {
        Self {
            check_id: check_id.into(),
            invariant,
            subkind: subkind.into(),
            release: release.into(),
            passed: true,
            violation: None,
            details: None,
            js_cross_check: JsCrossCheck::NotChecked,
        }
    }

    fn fail(
        check_id: impl Into<String>,
        invariant: InvariantKind,
        subkind: impl Into<String>,
        release: impl Into<String>,
        violation: impl Into<String>,
        details: Value,
    ) -> Self {
        Self {
            check_id: check_id.into(),
            invariant,
            subkind: subkind.into(),
            release: release.into(),
            passed: false,
            violation: Some(violation.into()),
            details: Some(details),
            js_cross_check: JsCrossCheck::NotChecked,
        }
    }
}

/// Per-invariant rollup statistics.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InvariantStats {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub rust_only: usize,
    pub shared_rust_and_js: usize,
    pub js_failed_differently: usize,
    pub not_checked_on_js: usize,
}

/// Full summary of a `tx-fuzz metamorphic` run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetamorphicSummary {
    pub rust_url: String,
    pub js_urls: BTreeMap<String, String>,
    pub releases: Vec<String>,
    pub seed: u64,
    pub scale: usize,
    pub elapsed_ms: f64,
    pub total_checks: usize,
    pub total_passed: usize,
    pub total_failed: usize,
    pub by_invariant: BTreeMap<String, InvariantStats>,
    pub failures: Vec<MetaCheckResult>,
}

impl MetamorphicSummary {
    pub fn from_results(
        cfg: &MetamorphicConfig,
        active_releases: &[String],
        results: Vec<MetaCheckResult>,
        elapsed_ms: f64,
    ) -> Self {
        let mut by_invariant: BTreeMap<String, InvariantStats> = BTreeMap::new();
        for inv in InvariantKind::ALL {
            by_invariant.insert(inv.slug().to_string(), InvariantStats::default());
        }
        let mut total_passed = 0usize;
        let mut total_failed = 0usize;
        let mut failures = Vec::new();
        for r in results {
            let st = by_invariant
                .entry(r.invariant.slug().to_string())
                .or_default();
            st.total += 1;
            if r.passed {
                st.passed += 1;
                total_passed += 1;
            } else {
                st.failed += 1;
                total_failed += 1;
                match &r.js_cross_check {
                    JsCrossCheck::RustOnly => st.rust_only += 1,
                    JsCrossCheck::SharedRustAndJs(_) => st.shared_rust_and_js += 1,
                    JsCrossCheck::JsFailedDifferently(_) => st.js_failed_differently += 1,
                    JsCrossCheck::NotChecked => st.not_checked_on_js += 1,
                }
                failures.push(r);
            }
        }
        let total_checks = total_passed + total_failed;
        Self {
            rust_url: cfg.rust_url.clone(),
            js_urls: cfg.js_urls.clone(),
            releases: active_releases.to_vec(),
            seed: cfg.seed,
            scale: cfg.scale,
            elapsed_ms: (elapsed_ms * 10.0).round() / 10.0,
            total_checks,
            total_passed,
            total_failed,
            by_invariant,
            failures,
        }
    }

    pub fn render_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# tx-fuzz Metamorphic Property Report\n");
        let _ = writeln!(out, "- Rust URL: `{}`", self.rust_url);
        if !self.js_urls.is_empty() {
            let js_list: Vec<String> = self
                .js_urls
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            let _ = writeln!(out, "- JS URLs: `{}`", js_list.join(", "));
        }
        let _ = writeln!(
            out,
            "- Releases: `{}` | Seed: `{}` | Scale: `{}` | Elapsed: `{:.1}s`",
            self.releases.join(","),
            self.seed,
            self.scale,
            self.elapsed_ms / 1000.0
        );
        let pct = if self.total_checks == 0 {
            100.0
        } else {
            (self.total_passed as f64) * 100.0 / (self.total_checks as f64)
        };
        let _ = writeln!(
            out,
            "- Overall: **{}/{} passed ({:.2}%)**, **{} failed**\n",
            self.total_passed, self.total_checks, pct, self.total_failed
        );
        let _ = writeln!(
            out,
            "| Invariant | Total | Passed | Failed | Rust-Only | Shared Rust+JS | JS Diff |"
        );
        let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|");
        for inv in InvariantKind::ALL {
            let st = self
                .by_invariant
                .get(inv.slug())
                .cloned()
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} |",
                inv.title(),
                st.total,
                st.passed,
                st.failed,
                st.rust_only,
                st.shared_rust_and_js,
                st.js_failed_differently
            );
        }

        if !self.failures.is_empty() {
            let _ = writeln!(out, "\n## Failures ({})\n", self.failures.len());
            for (idx, f) in self.failures.iter().take(120).enumerate() {
                let js_tag = match &f.js_cross_check {
                    JsCrossCheck::RustOnly => "RUST-ONLY",
                    JsCrossCheck::SharedRustAndJs(_) => "SHARED-RUST+JS",
                    JsCrossCheck::JsFailedDifferently(_) => "JS-DIFF-FAIL",
                    JsCrossCheck::NotChecked => "UNCHECKED-JS",
                };
                let _ = writeln!(
                    out,
                    "{}. `[{}]` `{}` ({} / {} / {}): {}",
                    idx + 1,
                    js_tag,
                    f.check_id,
                    f.invariant.slug(),
                    f.release,
                    f.subkind,
                    f.violation.as_deref().unwrap_or("unknown failure")
                );
                if let JsCrossCheck::SharedRustAndJs(d) | JsCrossCheck::JsFailedDifferently(d) =
                    &f.js_cross_check
                {
                    let _ = writeln!(out, "   - JS detail: {}", truncate_chars(d, 240));
                }
            }
            if self.failures.len() > 120 {
                let _ = writeln!(
                    out,
                    "\n... and {} more failure(s) (see `metamorphic-failures.json`).",
                    self.failures.len() - 120
                );
            }
        }
        out
    }
}

/// CLI / programmatic configuration for `tx-fuzz metamorphic`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetamorphicConfig {
    /// Required Rust server base URL (e.g. `http://127.0.0.1:18511`).
    pub rust_url: String,
    /// Optional JS server URLs keyed by release (`"r3"`, `"r4"`, `"r5"`) or `"*"` base URL.
    pub js_urls: BTreeMap<String, String>,
    /// FHIR releases to test (default `["r3", "r4", "r5"]`).
    pub releases: Vec<String>,
    /// Which invariants to run (default all 5).
    pub invariants: Vec<InvariantKind>,
    /// PRNG seed for corpus sampling and pair selection.
    pub seed: u64,
    /// Scale factor controlling check volume (default 2 -> ~800-1500 checks).
    pub scale: usize,
    /// Max concurrent check tasks (default 8).
    pub concurrency: usize,
    /// Edition profile used by `sampler::sample_corpus` (`"full"`, `"core"`, `"minimal"`).
    pub profile: String,
    /// Skip on-disk edition sampling (only use built-in & inline fixtures).
    pub no_editions: bool,
    /// Optional directory to persist `metamorphic-summary.json`, `metamorphic-failures.json`,
    /// and `metamorphic-report.md`.
    pub out_dir: Option<PathBuf>,
    /// Exit non-zero if any violation occurs.
    pub fail_on_violation: bool,
    /// Per-request HTTP timeout in milliseconds.
    pub timeout_ms: u64,
}

impl Default for MetamorphicConfig {
    fn default() -> Self {
        Self {
            rust_url: String::new(),
            js_urls: BTreeMap::new(),
            releases: vec![
                "r3".to_string(),
                "r4".to_string(),
                "r5".to_string(),
                "r6".to_string(),
            ],
            invariants: InvariantKind::ALL.to_vec(),
            seed: 20261207,
            scale: 2,
            concurrency: 8,
            profile: "full".to_string(),
            no_editions: false,
            out_dir: None,
            fail_on_violation: false,
            timeout_ms: 45_000,
        }
    }
}

impl MetamorphicConfig {
    /// Resolve the release-prefixed base URL for Rust (e.g. `http://127.0.0.1:18511/r4`).
    pub fn rust_release_url(&self, release: &str) -> String {
        release_url(&self.rust_url, release)
    }

    /// Resolve the release-prefixed base URL for JS, if configured.
    pub fn js_release_url(&self, release: &str) -> Option<String> {
        if let Some(u) = self.js_urls.get(release) {
            return Some(release_url(u, release));
        }
        self.js_urls.get("*").map(|u| release_url(u, release))
    }
}

/// Normalize a server URL to include `/{release}` without double-suffixing.
pub fn release_url(base: &str, release: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    let rel = release.trim().trim_start_matches('/').to_ascii_lowercase();
    let suffix = format!("/{rel}");
    if trimmed.to_ascii_lowercase().ends_with(&suffix) {
        trimmed.to_string()
    } else {
        format!("{trimmed}/{rel}")
    }
}

// ---------------------------------------------------------------------------
// JS cross-check classifier & top-level runner
// ---------------------------------------------------------------------------

fn classify_js_cross_check(
    js_configured: bool,
    js_outcome: Option<&Result<(), (String, Value)>>,
    rust_msg: &str,
) -> JsCrossCheck {
    if !js_configured {
        return JsCrossCheck::NotChecked;
    }
    match js_outcome {
        Some(Ok(())) => JsCrossCheck::RustOnly,
        Some(Err((js_msg, _))) => {
            // Heuristic similarity: share key prefix/wording -> SharedRustAndJs
            let r_key = rust_msg.split(':').next().unwrap_or(rust_msg).trim();
            let j_key = js_msg.split(':').next().unwrap_or(js_msg).trim();
            if r_key == j_key
                || (rust_msg.contains("total mismatch") && js_msg.contains("total mismatch"))
                || (rust_msg.contains("round-trip failed") && js_msg.contains("round-trip failed"))
                || (rust_msg.contains("duality violated") && js_msg.contains("duality violated"))
                || (rust_msg.contains("order diverges") && js_msg.contains("order diverges"))
                || (rust_msg.contains("JSON vs XML semantic diff")
                    && js_msg.contains("JSON vs XML semantic diff"))
                || (rust_msg.contains("batch vs single") && js_msg.contains("batch vs single"))
                || (rust_msg.contains("encoding semantic diff")
                    && js_msg.contains("encoding semantic diff"))
                || (rust_msg.contains("set union law") && js_msg.contains("set union law"))
                || (rust_msg.contains("set difference law")
                    && js_msg.contains("set difference law"))
                || (rust_msg.contains("set intersection") && js_msg.contains("set intersection"))
                || (rust_msg.contains("closure graph differs")
                    && js_msg.contains("closure graph differs"))
            {
                JsCrossCheck::SharedRustAndJs(js_msg.clone())
            } else {
                JsCrossCheck::JsFailedDifferently(js_msg.clone())
            }
        }
        None => JsCrossCheck::NotChecked,
    }
}

/// Run the full metamorphic property suite according to `cfg`.
pub async fn run_metamorphic(cfg: &MetamorphicConfig) -> Result<MetamorphicSummary, String> {
    if cfg.rust_url.trim().is_empty() {
        return Err("--rust-url is required for `tx-fuzz metamorphic`".to_string());
    }
    let t0 = Instant::now();
    let cfg_arc = Arc::new(cfg.clone());
    let client = MetaClient::new(cfg_arc)?;

    // Probe which requested releases are live on Rust
    let mut active_releases = Vec::new();
    for rel in &cfg.releases {
        let u = cfg.rust_release_url(rel);
        if client.probe_release(&u, rel).await {
            active_releases.push(rel.clone());
        } else {
            eprintln!("[tx-fuzz metamorphic] Skipping unavailable release `{rel}` at {u}");
        }
    }
    if active_releases.is_empty() {
        return Err(format!(
            "No FHIR releases ({}) responded HTTP 200 on /metadata at {}",
            cfg.releases.join(","),
            cfg.rust_url
        ));
    }

    // Sample edition corpus if available on disk
    let corpus = if cfg.no_editions {
        FuzzCorpus::default()
    } else {
        let eds = matched_editions(&cfg.profile, false, false, false);
        let available: Vec<_> = eds.into_iter().filter(|e| e.rust_path.is_file()).collect();
        if available.is_empty() {
            FuzzCorpus::default()
        } else {
            sample_corpus(&available, cfg.seed, &active_releases)
        }
    };

    eprintln!(
        "[tx-fuzz metamorphic] Running invariants [{}] across releases [{}] (seed={}, scale={}, editions_sampled={})...",
        cfg.invariants
            .iter()
            .map(|i| i.slug())
            .collect::<Vec<_>>()
            .join(","),
        active_releases.join(","),
        cfg.seed,
        cfg.scale,
        corpus.editions.len()
    );

    let mut all_results = Vec::new();

    if cfg.invariants.contains(&InvariantKind::PagingStitch) {
        let t = Instant::now();
        let r = laws::paging::run_paging_stitch(
            &client,
            &active_releases,
            &corpus,
            cfg.scale,
            cfg.seed,
        )
        .await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [1/9 paging] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg
        .invariants
        .contains(&InvariantKind::ExpandValidateRoundTrip)
    {
        let t = Instant::now();
        let r = laws::roundtrip::run_expand_validate_roundtrip(
            &client,
            &active_releases,
            &corpus,
            cfg.scale,
            cfg.seed,
        )
        .await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [2/9 roundtrip] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg.invariants.contains(&InvariantKind::SubsumesLaws) {
        let t = Instant::now();
        let r = laws::subsumes::run_subsumes_laws(
            &client,
            &active_releases,
            &corpus,
            cfg.scale,
            cfg.seed,
        )
        .await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [3/9 subsumes] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg.invariants.contains(&InvariantKind::JsonXmlEquivalence) {
        let t = Instant::now();
        let r = laws::xml::run_json_xml_equivalence(&client, &active_releases, cfg.seed).await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [4/9 xml] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg
        .invariants
        .contains(&InvariantKind::DeterminismIsolation)
    {
        let t = Instant::now();
        let r = laws::determinism::run_determinism_and_isolation(
            &client,
            &active_releases,
            cfg.scale,
            cfg.seed,
        )
        .await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [5/9 determinism] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg
        .invariants
        .contains(&InvariantKind::BatchSingleEquivalence)
    {
        let t = Instant::now();
        let r = laws::batch::run_batch_single_equivalence(
            &client,
            &active_releases,
            &corpus,
            cfg.scale,
            cfg.seed,
        )
        .await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [6/9 batch] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg.invariants.contains(&InvariantKind::EncodingEquivalence) {
        let t = Instant::now();
        let r = laws::encoding::run_encoding_equivalence(&client, &active_releases, &corpus).await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [7/9 encoding] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg.invariants.contains(&InvariantKind::ComposeSetAlgebra) {
        let t = Instant::now();
        let r = laws::algebra::run_compose_set_algebra(&client, &active_releases, &corpus).await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [8/9 algebra] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    if cfg
        .invariants
        .contains(&InvariantKind::ClosureOrderInvariance)
    {
        let t = Instant::now();
        let r = laws::closure::run_closure_order_invariance(
            &client,
            &active_releases,
            &corpus,
            cfg.seed,
        )
        .await;
        let fail = r.iter().filter(|x| !x.passed).count();
        eprintln!(
            "[tx-fuzz metamorphic] [9/9 closure_order] {} checks ({} passed, {} failed) in {:.1}s",
            r.len(),
            r.len() - fail,
            fail,
            t.elapsed().as_secs_f64()
        );
        all_results.extend(r);
    }

    let summary = MetamorphicSummary::from_results(
        cfg,
        &active_releases,
        all_results,
        t0.elapsed().as_secs_f64() * 1000.0,
    );

    if let Some(ref out_dir) = cfg.out_dir {
        write_metamorphic_artifacts(out_dir, &summary)?;
    }

    print!("{}", summary.render_markdown());

    if cfg.fail_on_violation && summary.total_failed > 0 {
        return Err(format!(
            "metamorphic suite failed with {} violation(s) out of {} checks",
            summary.total_failed, summary.total_checks
        ));
    }
    Ok(summary)
}

fn write_metamorphic_artifacts(out_dir: &Path, summary: &MetamorphicSummary) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;
    let summary_json =
        serde_json::to_string_pretty(summary).map_err(|e| format!("serialize summary: {e}"))?;
    fs::write(out_dir.join("metamorphic-summary.json"), summary_json)
        .map_err(|e| format!("write summary: {e}"))?;
    let failures_json = serde_json::to_string_pretty(&summary.failures)
        .map_err(|e| format!("serialize failures: {e}"))?;
    fs::write(out_dir.join("metamorphic-failures.json"), failures_json)
        .map_err(|e| format!("write failures: {e}"))?;
    fs::write(
        out_dir.join("metamorphic-report.md"),
        summary.render_markdown(),
    )
    .map_err(|e| format!("write report: {e}"))?;
    Ok(())
}
