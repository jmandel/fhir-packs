//! Differential comparison analysis, Anti-Mirage Coverage Sanity engine,
//! feature-matrix telemetry, markdown report rendering, and run-to-run diffing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::types::{CaseRecord, FuzzCase, Tier};

const ERROR_FOCUSED_FAMILIES: &[&str] = &[
    "adversarial_http",
    "mutation_http_deep",
    "adversarial_deep",
    "error_paths_deep",
];

const RESOURCE_TYPES_PATH: &[&str] = &["CodeSystem", "ValueSet", "ConceptMap"];

/// Top-level parity headline statistics (excluding upstream JS bugs & offline oracle noise).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HeadlineReport {
    pub total: usize,
    pub valid_oracle: usize,
    pub upstream_js_bug: usize,
    pub oracle_offline: usize,
    #[serde(default)]
    pub oracle_transport_error: usize,
    pub rust_server_error: usize,
    /// Total count of cases where `rust_status >= 500` (including `BOTH_5XX_EXACT`).
    #[serde(default)]
    pub rust_500: usize,
    /// Counts across all cases, including excluded oracle failures and matched 5xx.
    #[serde(default)]
    pub js_500: usize,
    #[serde(default)]
    pub unhealthy_cases: usize,
    /// Accepted exact 5xx parity where both Rust and JS returned the same 5xx status & canonical JSON body.
    #[serde(default)]
    pub both_5xx_exact: usize,
    pub byte_exact: usize,
    pub canonical_exact: usize,
    pub extra_props_only: usize,
    /// Accepted surgical category for `?fhir_vs=refset` (`SNOMEDCTReferenceSetList`)
    /// where Rust's `contains` is strictly sorted by `code` vs legacy JS `.cache` order.
    #[serde(default)]
    pub refset_list_sorted_vs_legacy_cache: usize,
    /// Accepted narrow non-semantic variations (`NON_SEMANTIC:*`).
    #[serde(default)]
    pub known_non_semantic_variation: usize,
    pub order_only: usize,
    pub semantic_diff: usize,
    pub status_diff: usize,
    /// Count of remaining unexplained diffs/errors (`semantic_diff + status_diff + order_only + rust_server_error + oracle_transport_error`).
    #[serde(default)]
    pub remaining_unexplained: usize,
    /// `(byte_exact + canonical_exact + extra_props_only + refset_list_sorted_vs_legacy_cache + both_5xx_exact + known_non_semantic_variation) / valid_oracle * 100.0`
    pub parity_pct: f64,
    /// `(byte_exact + canonical_exact) / valid_oracle * 100.0`
    pub exact_pct: f64,
}

/// Anti-mirage coverage sanity alert emitted when a family silently fails to exercise real paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageAlert {
    pub family: String,
    pub reason: String,
}

/// Hit counts for one feature key across executed requests.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureHit {
    pub ok_200: usize,
    pub non_200: usize,
}

impl FeatureHit {
    pub fn total(&self) -> usize {
        self.ok_200 + self.non_200
    }
}

/// Feature coverage matrix across all executed requests.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FeatureMatrix {
    pub endpoints: BTreeMap<String, FeatureHit>,
    pub methods: BTreeMap<String, FeatureHit>,
    pub params: BTreeMap<String, FeatureHit>,
    pub filter_ops: BTreeMap<String, FeatureHit>,
    pub headers: BTreeMap<String, FeatureHit>,
    pub systems: BTreeMap<String, FeatureHit>,
}

/// Clustered summary for one distinct diff signature.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClusterSummary {
    pub signature: String,
    pub tier: Tier,
    pub count: usize,
    pub families: Vec<String>,
    pub example_case_id: String,
    pub example_path: String,
}

/// Per-family anti-mirage coverage statistics.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FamilyCoverage {
    pub total: usize,
    pub ok_200: usize,
    pub ok_200_pct: f64,
    pub positive_outcomes: usize,
    pub unique_request_signatures: usize,
    #[serde(default)]
    pub excluded_offline: usize,
    #[serde(default)]
    pub excluded_js_bug: usize,
    pub status_histogram: BTreeMap<String, usize>,
    pub outcome_histogram: BTreeMap<String, usize>,
}

/// Coverage sanity section embedded in `RunSummary`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CoverageSanity {
    pub by_family: BTreeMap<String, FamilyCoverage>,
    pub alerts: Vec<CoverageAlert>,
}

/// Run configuration & execution-integrity metadata persisted in `summary.json` (C7).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RunMetadata {
    pub seed: u64,
    pub scale: usize,
    pub profile: String,
    pub allow_extra_properties: bool,
    pub upstream_order_editions: bool,
    #[serde(default)]
    pub js_sqlite_v2: bool,
    #[serde(default)]
    pub non_english_editions: bool,
    pub strict_coverage: bool,
    pub fail_on_diff: bool,
    #[serde(default)]
    pub fail_on_server_error: bool,
    pub releases: Vec<String>,
    pub failed_tasks: usize,
    pub dropped_tasks: usize,
}

/// Complete run summary serialized to `summary.json` (matching `runner.py` structure).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunSummary {
    pub total: usize,
    pub seed: u64,
    pub scale: usize,
    pub profile: String,
    #[serde(default)]
    pub allow_extra_properties: bool,
    pub upstream_order_editions: bool,
    #[serde(default)]
    pub js_sqlite_v2: bool,
    #[serde(default)]
    pub non_english_editions: bool,
    #[serde(default)]
    pub strict_coverage: bool,
    #[serde(default)]
    pub fail_on_diff: bool,
    #[serde(default)]
    pub fail_on_server_error: bool,
    pub releases: Vec<String>,
    #[serde(default)]
    pub failed_tasks: usize,
    #[serde(default)]
    pub dropped_tasks: usize,
    pub headline: HeadlineReport,
    pub tiers: BTreeMap<String, usize>,
    pub by_family: BTreeMap<String, BTreeMap<String, usize>>,
    pub coverage_sanity: CoverageSanity,
    pub feature_matrix: FeatureMatrix,
    /// Explicitly itemized accepted non-semantic variation clusters (`BOTH_5XX_EXACT`,
    /// `KNOWN_NON_SEMANTIC_VARIATION`, `REFSET_LIST_SORTED_VS_LEGACY_CACHE`, `EXTRA_PROPS_ONLY_DIFF`).
    #[serde(default)]
    pub accepted_variation_clusters: Vec<ClusterSummary>,
    /// Explicitly itemized documented upstream JS bug clusters (`UPSTREAM_JS_BUG:*`).
    #[serde(default)]
    pub upstream_js_bug_clusters: Vec<ClusterSummary>,
    pub oracle_issue_clusters: Vec<ClusterSummary>,
    pub top_clusters: Vec<ClusterSummary>,
}

impl RunSummary {
    /// Convenience accessor for anti-mirage coverage alerts.
    pub fn alerts(&self) -> &[CoverageAlert] {
        &self.coverage_sanity.alerts
    }

    /// Total count of unaccepted diffs, Rust server errors, oracle transport errors,
    /// and failed/dropped runner tasks (used by `--fail-on-diff`).
    pub fn unaccepted_diff_count(&self) -> usize {
        let h = &self.headline;
        h.semantic_diff
            + h.status_diff
            + h.order_only
            + h.rust_server_error
            + h.oracle_transport_error
            + self.failed_tasks
            + self.dropped_tasks
    }

    /// Render a clean human-readable GitHub-flavored Markdown report for `report.md`.
    pub fn render_markdown(&self) -> String {
        let mut md = String::new();
        let h = &self.headline;

        let _ = writeln!(md, "# tx-fuzz Parity Report\n");
        let _ = writeln!(
            md,
            "- **Profile**: `{}` | **Releases**: `{}` | **Scale**: `{}` | **Seed**: `{}` | **Upstream-Order Editions**: `{}`",
            self.profile,
            self.releases.join(","),
            self.scale,
            self.seed,
            self.upstream_order_editions
        );
        let _ = writeln!(
            md,
            "- **Flags**: `allow_extra_properties={}` | `js_sqlite_v2={}` | `non_english_editions={}` | `strict_coverage={}` | `fail_on_diff={}` | **Tasks**: `failed={}` `dropped={}`",
            self.allow_extra_properties,
            self.js_sqlite_v2,
            self.non_english_editions,
            self.strict_coverage,
            self.fail_on_diff,
            self.failed_tasks,
            self.dropped_tasks
        );
        let _ = writeln!(
            md,
            "- **Total Requests**: `{}` | **Valid Oracle**: `{}` (excluded `{}` `UPSTREAM_JS_BUG` + `{}` `ORACLE_OFFLINE`)\n",
            h.total, h.valid_oracle, h.upstream_js_bug, h.oracle_offline
        );

        let _ = writeln!(md, "## Server health\n");
        let _ = writeln!(
            md,
            "{} of {} cases had a 5xx or transport failure on either side. Left 5xx = {}, right 5xx = {}, matched 5xx = {}. `fail_on_server_error={}`\n",
            h.unhealthy_cases,
            h.total,
            h.rust_500,
            h.js_500,
            h.both_5xx_exact,
            self.fail_on_server_error
        );
        let _ = writeln!(md, "## Headline Parity\n");
        let _ = writeln!(md, "| Metric | Count | % of Valid Oracle |");
        let _ = writeln!(md, "|---|---:|---:|");
        let strict_exact = h.byte_exact + h.canonical_exact;
        let accepted_non_semantic = h.both_5xx_exact
            + h.known_non_semantic_variation
            + h.refset_list_sorted_vs_legacy_cache
            + h.extra_props_only;
        let accepted_parity = strict_exact + accepted_non_semantic;
        let remaining = h.valid_oracle.saturating_sub(accepted_parity);
        let pct_of_valid = |n: usize| -> f64 {
            if h.valid_oracle > 0 {
                round2(100.0 * n as f64 / h.valid_oracle as f64)
            } else {
                0.0
            }
        };
        let _ = writeln!(
            md,
            "| Strict Exact (`BYTE_EXACT + CANONICAL_EXACT`) | {} / {} | {:.2}% |",
            strict_exact, h.valid_oracle, h.exact_pct
        );
        let _ = writeln!(
            md,
            "| Accepted Non-Semantic Variations (total) | {} / {} | {:.2}% |",
            accepted_non_semantic,
            h.valid_oracle,
            pct_of_valid(accepted_non_semantic)
        );
        let _ = writeln!(
            md,
            "| ↳ Exact Both-5xx (`BOTH_5XX_EXACT`) | {} / {} | {:.2}% |",
            h.both_5xx_exact,
            h.valid_oracle,
            pct_of_valid(h.both_5xx_exact)
        );
        let _ = writeln!(
            md,
            "| ↳ Known Non-Semantic Variations (`KNOWN_NON_SEMANTIC_VARIATION`) | {} / {} | {:.2}% |",
            h.known_non_semantic_variation,
            h.valid_oracle,
            pct_of_valid(h.known_non_semantic_variation)
        );
        let _ = writeln!(
            md,
            "| ↳ Accepted Refset List Order (`REFSET_LIST_SORTED_VS_LEGACY_CACHE`) | {} / {} | {:.2}% |",
            h.refset_list_sorted_vs_legacy_cache,
            h.valid_oracle,
            pct_of_valid(h.refset_list_sorted_vs_legacy_cache)
        );
        let _ = writeln!(
            md,
            "| ↳ Extra Properties Only (`EXTRA_PROPS_ONLY_DIFF`) | {} / {} | {:.2}% |",
            h.extra_props_only,
            h.valid_oracle,
            pct_of_valid(h.extra_props_only)
        );
        let _ = writeln!(
            md,
            "| Accepted Parity (`Strict Exact + Accepted Non-Semantic Variations`) | {} / {} | {:.2}% |",
            accepted_parity, h.valid_oracle, h.parity_pct
        );
        let _ = writeln!(
            md,
            "| Remaining Unexplained Diffs | {} / {} | {:.2}% |",
            remaining,
            h.valid_oracle,
            pct_of_valid(remaining)
        );
        let _ = writeln!(
            md,
            "| Documented Upstream JS Bugs (`UPSTREAM_JS_BUG`, excluded from Valid Oracle) | {} | — |",
            h.upstream_js_bug
        );
        let _ = writeln!(
            md,
            "| Oracle Offline (`ORACLE_OFFLINE`, excluded from Valid Oracle) | {} | — |",
            h.oracle_offline
        );
        let _ = writeln!(
            md,
            "| Rust Server Errors (`rust_500={}`, `both_5xx_exact={}`) | {} | — |",
            h.rust_500, h.both_5xx_exact, h.rust_server_error
        );
        let _ = writeln!(
            md,
            "| Oracle Transport Errors (`ORACLE_TRANSPORT_ERROR`) | {} | — |\n",
            h.oracle_transport_error
        );

        let _ = writeln!(md, "## Summary by Tier\n");
        let _ = writeln!(md, "| Tier | Count | % of Total |");
        let _ = writeln!(md, "|---|---:|---:|");
        for tier in ALL_TIERS {
            let key = tier.as_str();
            let count = self.tiers.get(key).copied().unwrap_or(0);
            let pct = if self.total > 0 {
                100.0 * count as f64 / self.total as f64
            } else {
                0.0
            };
            let _ = writeln!(md, "| `{key}` | {count} | {pct:.1}% |");
        }
        let _ = writeln!(md);

        let _ = writeln!(md, "## Breakdown by Family\n");
        let _ = writeln!(
            md,
            "| Family | Exact / Valid | Byte | Canon | Both5xx | NonSem | XProp | RefsetSort | Order | Semantic | Status | JSBug | Offline | JsTransErr | RustErr |"
        );
        let _ = writeln!(
            md,
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
        );
        for (fam, counts) in &self.by_family {
            let get = |t: Tier| counts.get(t.as_str()).copied().unwrap_or(0);
            let byte = get(Tier::ByteExact);
            let canon = get(Tier::CanonicalExact);
            let both5xx = get(Tier::Both5xxExact);
            let nonsem = get(Tier::KnownNonSemanticVariation);
            let xprop = get(Tier::ExtraPropsOnlyDiff);
            let refset = get(Tier::RefsetListSortedVsLegacyCache);
            let ord = get(Tier::OrderOnlyDiff);
            let sem = get(Tier::SemanticDiff);
            let stat = get(Tier::StatusDiff);
            let jsb = get(Tier::UpstreamJsBug);
            let off = get(Tier::OracleOffline);
            let jterr = get(Tier::OracleTransportError);
            let rerr = get(Tier::RustServerError);
            let tot: usize = counts.values().sum();
            let valid = tot.saturating_sub(jsb + off);
            let _ = writeln!(
                md,
                "| `{fam}` | {} / {} | {byte} | {canon} | {both5xx} | {nonsem} | {xprop} | {refset} | {ord} | {sem} | {stat} | {jsb} | {off} | {jterr} | {rerr} |",
                byte + canon,
                valid
            );
        }
        let _ = writeln!(md);

        let _ = writeln!(md, "## Coverage Sanity & Feature Matrix\n");
        let fm = &self.feature_matrix;
        let _ = writeln!(
            md,
            "Unique features hit: **endpoints**=`{}`, **methods**=`{}`, **params**=`{}`, **filter_ops**=`{}`, **headers**=`{}`, **systems**=`{}`.\n",
            fm.endpoints.len(),
            fm.methods.len(),
            fm.params.len(),
            fm.filter_ops.len(),
            fm.headers.len(),
            fm.systems.len()
        );

        if self.coverage_sanity.alerts.is_empty() {
            let _ = writeln!(md, "**Coverage Alerts**: None (0 anti-mirage alerts).\n");
        } else {
            let _ = writeln!(
                md,
                "### Coverage Alerts ({})\n",
                self.coverage_sanity.alerts.len()
            );
            for alert in &self.coverage_sanity.alerts {
                let _ = writeln!(md, "- **`{}`**: {}", alert.family, alert.reason);
            }
            let _ = writeln!(md);
        }

        let _ = writeln!(
            md,
            "| Family | 200 OK | Positive | Unique Sigs | Statuses |"
        );
        let _ = writeln!(md, "|---|---:|---:|---:|---|");
        for (fam, cov) in &self.coverage_sanity.by_family {
            let sh = cov
                .status_histogram
                .iter()
                .map(|(k, v)| format!("{k}:{v}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                md,
                "| `{fam}` | {}/{} ({:.1}%) | {} | {}/{} | `{sh}` |",
                cov.ok_200,
                cov.total,
                cov.ok_200_pct,
                cov.positive_outcomes,
                cov.unique_request_signatures,
                cov.total
            );
        }
        let _ = writeln!(md);

        let _ = writeln!(md, "## Remaining Unexplained Diff Clusters\n");
        if self.top_clusters.is_empty() {
            let _ = writeln!(md, "None (0 remaining unexplained diffs).\n");
        } else {
            let _ = writeln!(md, "| Count | Tier | Signature | Families | Example |");
            let _ = writeln!(md, "|---:|---|---|---|---|");
            for cl in self.top_clusters.iter().take(40) {
                let path_short = if cl.example_path.len() > 64 {
                    format!("{}...", &cl.example_path[..64])
                } else {
                    cl.example_path.clone()
                };
                let _ = writeln!(
                    md,
                    "| {} | `{}` | `{}` | `{}` | `{}` `{}` |",
                    cl.count,
                    cl.tier.as_str(),
                    cl.signature.replace('|', "\\|"),
                    cl.families.join(", "),
                    cl.example_case_id,
                    path_short.replace('|', "\\|")
                );
            }
            let _ = writeln!(md);
        }

        if !self.accepted_variation_clusters.is_empty() {
            let _ = writeln!(md, "## Accepted Non-Semantic Variation Clusters\n");
            let _ = writeln!(md, "| Count | Tier | Signature | Families | Example |");
            let _ = writeln!(md, "|---:|---|---|---|---|");
            for cl in &self.accepted_variation_clusters {
                let path_short = if cl.example_path.len() > 64 {
                    format!("{}...", &cl.example_path[..64])
                } else {
                    cl.example_path.clone()
                };
                let _ = writeln!(
                    md,
                    "| {} | `{}` | `{}` | `{}` | `{}` `{}` |",
                    cl.count,
                    cl.tier.as_str(),
                    cl.signature.replace('|', "\\|"),
                    cl.families.join(", "),
                    cl.example_case_id,
                    path_short.replace('|', "\\|")
                );
            }
            let _ = writeln!(md);
        }

        if !self.upstream_js_bug_clusters.is_empty() {
            let _ = writeln!(md, "## Documented Upstream JS Bug Clusters\n");
            let _ = writeln!(md, "| Count | Tier | Signature | Families | Example |");
            let _ = writeln!(md, "|---:|---|---|---|---|");
            for cl in &self.upstream_js_bug_clusters {
                let _ = writeln!(
                    md,
                    "| {} | `{}` | `{}` | `{}` | `{}` |",
                    cl.count,
                    cl.tier.as_str(),
                    cl.signature.replace('|', "\\|"),
                    cl.families.join(", "),
                    cl.example_case_id
                );
            }
            let _ = writeln!(md);
        }

        if !self.oracle_issue_clusters.is_empty() {
            let _ = writeln!(md, "## Oracle Issue Clusters\n");
            let _ = writeln!(md, "| Count | Tier | Signature | Example |");
            let _ = writeln!(md, "|---:|---|---|---|");
            for cl in self.oracle_issue_clusters.iter().take(40) {
                let _ = writeln!(
                    md,
                    "| {} | `{}` | `{}` | `{}` |",
                    cl.count,
                    cl.tier.as_str(),
                    cl.signature.replace('|', "\\|"),
                    cl.example_case_id
                );
            }
            let _ = writeln!(md);
        }

        md
    }
}

const ALL_TIERS: [Tier; 13] = [
    Tier::ByteExact,
    Tier::CanonicalExact,
    Tier::Both5xxExact,
    Tier::KnownNonSemanticVariation,
    Tier::ExtraPropsOnlyDiff,
    Tier::RefsetListSortedVsLegacyCache,
    Tier::UpstreamJsBug,
    Tier::OracleOffline,
    Tier::OracleTransportError,
    Tier::OrderOnlyDiff,
    Tier::StatusDiff,
    Tier::SemanticDiff,
    Tier::RustServerError,
];

/// Classify a response body + HTTP status into a concise static outcome label for
/// Anti-Mirage Coverage Sanity telemetry.
///
/// Handles:
/// - `ValueSet` (empty vs non-empty expansion, or bare resource e.g. from `/VCL`)
/// - `Parameters` (`result=true`/`false`, nested `$batch-validate-code` validation
///   `Parameters`, `$compare` outcomes, `$subsumes` outcomes, `$cache-control`, `$versions`,
///   `$lookup`/general non-empty vs empty `Parameters`)
/// - `OperationOutcome`
/// - `Bundle` (`searchset` empty/non-empty, `batch-response`/`transaction-response` with
///   nested validation outcomes)
/// - `CapabilityStatement`, `TerminologyCapabilities`, `ConceptMap`, `CodeSystem`
/// - Non-200 HTTP statuses and transport errors
pub fn extract_response_outcome(body: Option<&Value>, status: u16) -> &'static str {
    if status == 0 {
        return "transport_error";
    }
    if status == 204 {
        return "http_204";
    }
    if status != 200 {
        return match status {
            400 => "error_400",
            404 => "error_404",
            422 => "error_422",
            401..=499 => "error_4xx",
            500..=599 => "error_5xx",
            300..=399 => "http_3xx",
            _ => "http_other",
        };
    }

    let Some(doc) = body else {
        return "empty_200";
    };
    let Some(obj) = doc.as_object() else {
        return "json:ok";
    };
    let Some(rt) = obj.get("resourceType").and_then(|v| v.as_str()) else {
        return "json:ok";
    };

    match rt {
        "ValueSet" => {
            if let Some(exp) = obj.get("expansion").and_then(|v| v.as_object()) {
                let has_contains = exp
                    .get("contains")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| !arr.is_empty());
                if has_contains {
                    "valueset:nonempty"
                } else {
                    "valueset:empty"
                }
            } else {
                "valueset:resource"
            }
        }
        "Parameters" => classify_parameters(obj),
        "OperationOutcome" => "operation_outcome",
        "Bundle" => classify_bundle(obj),
        "CapabilityStatement" => "capability_statement",
        "TerminologyCapabilities" => "terminology_capabilities",
        "ConceptMap" => {
            let has_groups = obj
                .get("group")
                .and_then(|v| v.as_array())
                .is_some_and(|arr| !arr.is_empty());
            if has_groups {
                "conceptmap:nonempty"
            } else {
                "conceptmap:empty"
            }
        }
        "CodeSystem" => "codesystem:resource",
        _ => "resource:other",
    }
}

fn classify_parameters(obj: &serde_json::Map<String, Value>) -> &'static str {
    let params = match obj.get("parameter").and_then(|v| v.as_array()) {
        Some(arr) if !arr.is_empty() => arr,
        _ => return "params:empty",
    };

    // 1. Check nested `$batch-validate-code` validation Parameters first.
    let mut batch_true = false;
    let mut batch_false = false;
    let mut saw_nested_validation = false;
    for p in params {
        if let Some(res) = p.get("resource").and_then(|v| v.as_object())
            && res.get("resourceType").and_then(|v| v.as_str()) == Some("Parameters")
            && let Some(sub_params) = res.get("parameter").and_then(|v| v.as_array())
        {
            for sp in sub_params {
                if sp.get("name").and_then(|v| v.as_str()) == Some("result")
                    && let Some(b) = sp.get("valueBoolean").and_then(|v| v.as_bool())
                {
                    saw_nested_validation = true;
                    if b {
                        batch_true = true;
                    } else {
                        batch_false = true;
                    }
                    break;
                }
            }
        }
    }
    if saw_nested_validation {
        return match (batch_true, batch_false) {
            (true, true) => "batch_validate:mixed",
            (true, false) => "batch_validate:true",
            (false, true) => "batch_validate:false",
            (false, false) => "params:ok",
        };
    }

    // 2. Check top-level `result` (`$validate-code`, `$translate`, `$compare`) and `outcome` (`$subsumes`).
    for p in params {
        let Some(name) = p.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        if name == "result" {
            if let Some(b) = p.get("valueBoolean").and_then(|v| v.as_bool()) {
                return if b {
                    "params:result_true"
                } else {
                    "params:result_false"
                };
            }
            if let Some(code) = p
                .get("valueCode")
                .or_else(|| p.get("valueString"))
                .and_then(|v| v.as_str())
            {
                return match code {
                    "same" => "compare:same",
                    "subset" => "compare:subset",
                    "superset" => "compare:superset",
                    "overlapping" => "compare:overlapping",
                    "disjoint" => "compare:disjoint",
                    "empty" => "compare:empty",
                    "indeterminate" => "compare:indeterminate",
                    _ => "compare:other",
                };
            }
        }
        if name == "outcome"
            && let Some(code) = p
                .get("valueCode")
                .or_else(|| p.get("valueString"))
                .and_then(|v| v.as_str())
        {
            return match code {
                "equivalent" => "subsumes:equivalent",
                "subsumes" => "subsumes:subsumes",
                "subsumed-by" => "subsumes:subsumed-by",
                "not-subsumed" => "subsumes:not-subsumed",
                _ => "subsumes:other",
            };
        }
    }

    // 3. `$cache-control` / `$versions` / `$lookup` / general non-empty Parameters.
    for p in params {
        if let Some(name) = p.get("name").and_then(|v| v.as_str()) {
            if matches!(name, "cache-id" | "count" | "active" | "sealed") {
                return "cache_control:ok";
            }
            if matches!(name, "version" | "default") {
                return "versions:ok";
            }
        }
    }
    "params:ok"
}

fn classify_bundle(obj: &serde_json::Map<String, Value>) -> &'static str {
    let btype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let entries = obj
        .get("entry")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    match btype {
        "searchset" => {
            if entries.is_empty() {
                "bundle:search_empty"
            } else {
                "bundle:search_nonempty"
            }
        }
        "batch-response" | "transaction-response" => {
            let mut saw_200 = false;
            let mut saw_true = false;
            let mut saw_false = false;
            for e in entries {
                let status_str = e
                    .get("response")
                    .and_then(|r| r.get("status"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                if status_str.starts_with("200") {
                    saw_200 = true;
                    if let Some(res) = e.get("resource").and_then(|r| r.as_object())
                        && res.get("resourceType").and_then(|t| t.as_str()) == Some("Parameters")
                        && let Some(ps) = res.get("parameter").and_then(|v| v.as_array())
                    {
                        for p in ps {
                            if p.get("name").and_then(|n| n.as_str()) == Some("result")
                                && let Some(b) = p.get("valueBoolean").and_then(|v| v.as_bool())
                            {
                                if b {
                                    saw_true = true;
                                } else {
                                    saw_false = true;
                                }
                                break;
                            }
                        }
                    }
                }
            }
            match (saw_true, saw_false, saw_200) {
                (true, true, _) => "bundle:batch_mixed",
                (true, false, _) => "bundle:batch_true",
                (false, true, _) => "bundle:batch_false",
                (false, false, true) => "bundle:batch_200",
                _ => "bundle:batch_other",
            }
        }
        _ => {
            if entries.is_empty() {
                "bundle:empty"
            } else {
                "bundle:nonempty"
            }
        }
    }
}

fn is_outcome_positive(outcome: &str, rec: &CaseRecord, op_kind: Option<&str>) -> bool {
    match outcome {
        "valueset:nonempty"
        | "valueset:resource"
        | "batch_validate:mixed"
        | "batch_validate:true"
        | "params:result_true"
        | "compare:same"
        | "compare:subset"
        | "compare:superset"
        | "compare:overlapping"
        | "compare:disjoint"
        | "compare:empty"
        | "subsumes:equivalent"
        | "subsumes:subsumes"
        | "subsumes:subsumed-by"
        | "subsumes:not-subsumed"
        | "subsumes:other"
        | "cache_control:ok"
        | "versions:ok"
        | "params:ok"
        | "bundle:search_nonempty"
        | "bundle:batch_mixed"
        | "bundle:batch_true"
        | "bundle:batch_200"
        | "bundle:nonempty"
        | "capability_statement"
        | "terminology_capabilities"
        | "conceptmap:nonempty"
        | "codesystem:resource"
        | "resource:other"
        | "json:ok" => true,
        // `$cache-control` returns 200 OK (sometimes with empty Parameters on `mode=end`).
        "params:empty" | "operation_outcome"
            if op_kind == Some("cache-control") && rec.rust_status == 200 =>
        {
            true
        }
        // Reading a stored ConceptMap resource (not `$closure`) is positive even if `group` is empty.
        "conceptmap:empty" if op_kind != Some("closure") && rec.rust_status == 200 => true,
        // HEAD / OPTIONS 200 or 204 are positive HTTP successes.
        "http_204" | "empty_200"
            if matches!(rec.method.to_ascii_uppercase().as_str(), "HEAD" | "OPTIONS") =>
        {
            true
        }
        // Compact exact record where `rust_body` was stripped (e.g. deserialized `results.json`).
        "empty_200"
            if rec.rust_body.is_none()
                && rec.rust_status == 200
                && matches!(rec.tier, Tier::ByteExact | Tier::CanonicalExact) =>
        {
            true
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Request feature extraction & canonical signature
// ---------------------------------------------------------------------------

struct RequestFeatures {
    endpoint: String,
    method: String,
    params: BTreeSet<String>,
    filter_ops: BTreeSet<String>,
    headers: BTreeSet<String>,
    systems: BTreeSet<String>,
    req_sig: String,
}

fn split_path_query(path: &str) -> (&str, &str) {
    match path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path, ""),
    }
}

fn normalize_endpoint(path: &str) -> String {
    let (raw_path, _) = split_path_query(path);
    let mut segs: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return "/".to_string();
    }
    if segs.len() >= 2
        && RESOURCE_TYPES_PATH.contains(&segs[0])
        && !segs[1].starts_with('$')
        && segs[1] != "_search"
    {
        segs[1] = ":id";
    }
    format!("/{}", segs.join("/"))
}

fn norm_system_url(url: &str) -> String {
    let base = url.split('|').next().unwrap_or("").trim();
    if base.starts_with("urn:fuzz:") {
        "urn:fuzz:<synthetic>".to_string()
    } else {
        base.to_string()
    }
}

fn infer_op_kind(method: &str, path: &str) -> Option<&'static str> {
    let (raw_path, _) = split_path_query(path);
    let p = raw_path.to_ascii_lowercase();
    if p.contains("$batch-validate-code") {
        Some("batch-validate-code")
    } else if p.contains("$validate-code") {
        Some("validate-code")
    } else if p.contains("$expand") {
        Some("expand")
    } else if p.contains("$translate") {
        Some("translate")
    } else if p.contains("$compare") {
        Some("compare")
    } else if p.contains("$closure") {
        Some("closure")
    } else if p.contains("$lookup") {
        Some("lookup")
    } else if p.contains("$subsumes") {
        Some("subsumes")
    } else if p.contains("$cache-control") {
        Some("cache-control")
    } else if p.trim_end_matches('/').ends_with("/vcl") {
        Some("vcl")
    } else if p.contains("$versions") {
        Some("versions")
    } else if method.eq_ignore_ascii_case("HEAD") {
        Some("head")
    } else if method.eq_ignore_ascii_case("OPTIONS") {
        Some("options")
    } else {
        None
    }
}

fn collect_resource_features(
    val: &Value,
    filter_ops: &mut BTreeSet<String>,
    systems: &mut BTreeSet<String>,
    params: &mut BTreeSet<String>,
) {
    let Some(obj) = val.as_object() else {
        return;
    };
    let rt = obj
        .get("resourceType")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    match rt {
        "Parameters" => {
            if let Some(arr) = obj.get("parameter").and_then(|v| v.as_array()) {
                for p in arr {
                    let Some(pobj) = p.as_object() else {
                        continue;
                    };
                    if let Some(pname) = pobj.get("name").and_then(|v| v.as_str())
                        && !pname.is_empty()
                    {
                        params.insert(pname.to_string());
                        if pname == "system" {
                            for vk in ["valueUri", "valueCanonical", "valueString", "valueUrl"] {
                                if let Some(s) = pobj.get(vk).and_then(|v| v.as_str())
                                    && !s.is_empty()
                                {
                                    systems.insert(norm_system_url(s));
                                }
                            }
                        }
                    }
                    if let Some(coding) = pobj.get("valueCoding").and_then(|v| v.as_object())
                        && let Some(s) = coding.get("system").and_then(|v| v.as_str())
                        && !s.is_empty()
                    {
                        systems.insert(norm_system_url(s));
                    }
                    if let Some(cc) = pobj.get("valueCodeableConcept").and_then(|v| v.as_object())
                        && let Some(codings) = cc.get("coding").and_then(|v| v.as_array())
                    {
                        for c in codings {
                            if let Some(s) = c.get("system").and_then(|v| v.as_str())
                                && !s.is_empty()
                            {
                                systems.insert(norm_system_url(s));
                            }
                        }
                    }
                    if let Some(res) = pobj.get("resource") {
                        collect_resource_features(res, filter_ops, systems, params);
                    }
                    if let Some(parts) = pobj.get("part").and_then(|v| v.as_array()) {
                        for sub in parts {
                            collect_resource_features(sub, filter_ops, systems, params);
                        }
                    }
                }
            }
        }
        "ValueSet" => {
            if let Some(compose) = obj.get("compose").and_then(|v| v.as_object()) {
                for key in ["include", "exclude"] {
                    if let Some(clauses) = compose.get(key).and_then(|v| v.as_array()) {
                        for clause in clauses {
                            let Some(cobj) = clause.as_object() else {
                                continue;
                            };
                            if let Some(s) = cobj.get("system").and_then(|v| v.as_str())
                                && !s.is_empty()
                            {
                                systems.insert(norm_system_url(s));
                            }
                            if let Some(filters) = cobj.get("filter").and_then(|v| v.as_array()) {
                                for flt in filters {
                                    if let Some(op) = flt.get("op").and_then(|v| v.as_str())
                                        && !op.is_empty()
                                    {
                                        filter_ops.insert(op.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        "CodeSystem" => {
            if let Some(u) = obj.get("url").and_then(|v| v.as_str())
                && !u.is_empty()
            {
                systems.insert(norm_system_url(u));
            }
        }
        "ConceptMap" => {
            if let Some(groups) = obj.get("group").and_then(|v| v.as_array()) {
                for grp in groups {
                    for key in ["source", "target"] {
                        if let Some(u) = grp.get(key).and_then(|v| v.as_str())
                            && !u.is_empty()
                        {
                            systems.insert(norm_system_url(u));
                        }
                    }
                }
            }
        }
        "Bundle" => {
            if let Some(entries) = obj.get("entry").and_then(|v| v.as_array()) {
                for entry in entries {
                    if let Some(res) = entry.get("resource") {
                        collect_resource_features(res, filter_ops, systems, params);
                    }
                }
            }
        }
        _ => {}
    }
}

fn extract_request_features(
    release: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
    raw_body: Option<&str>,
    headers: &BTreeMap<String, String>,
) -> RequestFeatures {
    let (_, query) = split_path_query(path);
    let endpoint = normalize_endpoint(path);
    let mut params = BTreeSet::new();
    let mut filter_ops = BTreeSet::new();
    let mut systems = BTreeSet::new();
    let mut custom_headers = BTreeSet::new();

    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        if !k.is_empty() {
            params.insert(k.to_string());
        }
        if (k == "system" || (k == "url" && endpoint.starts_with("/CodeSystem"))) && !v.is_empty() {
            systems.insert(norm_system_url(&v));
        }
    }

    let mut ct_header = String::new();
    for (k, v) in headers {
        let kl = k.to_ascii_lowercase();
        if kl == "content-type" {
            ct_header = v.to_ascii_lowercase();
        }
        if v == "__OMIT__" {
            custom_headers.insert(format!("{kl}:omitted"));
        } else {
            custom_headers.insert(kl);
        }
    }

    if let Some(val) = body {
        collect_resource_features(val, &mut filter_ops, &mut systems, &mut params);
    } else if let Some(raw) = raw_body
        && ct_header.contains("application/x-www-form-urlencoded")
    {
        for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
            if !k.is_empty() {
                params.insert(k.to_string());
            }
            if k == "system" && !v.is_empty() {
                systems.insert(norm_system_url(&v));
            }
        }
    }

    // Compute short SHA-256 signature of canonical request.
    let mut hasher = Sha256::new();
    hasher.update(release.as_bytes());
    hasher.update(b"|");
    hasher.update(method.to_ascii_uppercase().as_bytes());
    hasher.update(b"|");
    hasher.update(path.as_bytes());
    hasher.update(b"|");
    for (k, v) in headers {
        hasher.update(k.to_ascii_lowercase().as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b";");
    }
    hasher.update(b"|");
    if let Some(raw) = raw_body {
        hasher.update(raw.as_bytes());
    } else if let Some(val) = body
        && let Ok(s) = serde_json::to_string(val)
    {
        hasher.update(s.as_bytes());
    }
    let digest = hasher.finalize();
    let req_sig: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();

    RequestFeatures {
        endpoint,
        method: method.to_ascii_uppercase(),
        params,
        filter_ops,
        headers: custom_headers,
        systems,
        req_sig,
    }
}

fn status_bucket(status: u16) -> String {
    match status {
        0 => "ERR".to_string(),
        200 | 400 | 404 | 422 | 500 => status.to_string(),
        s => format!("{}xx", s / 100),
    }
}

fn bump_feature(map: &mut BTreeMap<String, FeatureHit>, key: &str, is_200: bool) {
    let slot = map.entry(key.to_string()).or_default();
    if is_200 {
        slot.ok_200 += 1;
    } else {
        slot.non_200 += 1;
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ---------------------------------------------------------------------------
// Main analysis entry point
// ---------------------------------------------------------------------------

#[derive(Default)]
struct FamAccum {
    total: usize,
    ok_200: usize,
    ok_204_http: usize,
    positive: usize,
    excluded_offline: usize,
    excluded_js_bug: usize,
    status_hist: BTreeMap<String, usize>,
    outcome_hist: BTreeMap<String, usize>,
    op_counts: BTreeMap<&'static str, usize>,
    req_sigs: BTreeSet<String>,
    saw_validate_true: bool,
    saw_validate_false: bool,
}

#[derive(Default)]
struct SysExclAccum {
    total: usize,
    oracle_offline: usize,
    upstream_js_bug: usize,
}

struct ClusterAccum {
    tier: Tier,
    count: usize,
    families: BTreeSet<String>,
    example_case_id: String,
    example_path: String,
}

/// Analyze executed differential `CaseRecord`s together with the input `FuzzCase`s
/// to produce a complete `RunSummary` (headline parity, tier counts, per-family breakdown,
/// Anti-Mirage Coverage Sanity alerts, feature matrix, and diff clusters).
pub fn analyze_results(
    records: &[CaseRecord],
    cases: &[FuzzCase],
    meta: &RunMetadata,
) -> RunSummary {
    let case_by_id: HashMap<&str, &FuzzCase> =
        cases.iter().map(|c| (c.case_id.as_str(), c)).collect();

    let mut generated_by_family: BTreeMap<String, usize> = BTreeMap::new();
    for c in cases {
        *generated_by_family.entry(c.family.clone()).or_insert(0) += 1;
    }

    let mut tier_counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in ALL_TIERS {
        tier_counts.insert(t.as_str().to_string(), 0);
    }

    let mut by_family: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut fam_cov: BTreeMap<String, FamAccum> = BTreeMap::new();
    let mut sys_excl: BTreeMap<String, SysExclAccum> = BTreeMap::new();
    let mut fm = FeatureMatrix::default();
    let mut clusters: BTreeMap<String, ClusterAccum> = BTreeMap::new();

    for rec in records {
        let tier_key = rec.tier.as_str().to_string();
        *tier_counts.entry(tier_key.clone()).or_insert(0) += 1;
        *by_family
            .entry(rec.family.clone())
            .or_default()
            .entry(tier_key)
            .or_insert(0) += 1;

        if !matches!(rec.tier, Tier::ByteExact | Tier::CanonicalExact) {
            clusters
                .entry(rec.signature.clone())
                .and_modify(|cl| {
                    cl.count += 1;
                    cl.families.insert(rec.family.clone());
                })
                .or_insert_with(|| {
                    let mut families = BTreeSet::new();
                    families.insert(rec.family.clone());
                    ClusterAccum {
                        tier: rec.tier,
                        count: 1,
                        families,
                        example_case_id: rec.case_id.clone(),
                        example_path: rec.path.clone(),
                    }
                });
        }

        let matched_case = case_by_id.get(rec.case_id.as_str()).copied();
        let req_body = matched_case
            .and_then(|c| c.body.as_ref())
            .or(rec.body.as_ref());
        let req_raw = matched_case.and_then(|c| c.raw_body.as_deref());
        let req_headers = matched_case.map(|c| &c.headers).unwrap_or(&rec.headers);

        let feats = extract_request_features(
            &rec.release,
            &rec.method,
            &rec.path,
            req_body,
            req_raw,
            req_headers,
        );
        let op_kind = infer_op_kind(&rec.method, &rec.path);
        let outcome = extract_response_outcome(rec.rust_body.as_ref(), rec.rust_status);
        let is_200 = rec.rust_status == 200;
        let positive = is_outcome_positive(outcome, rec, op_kind);

        let st = fam_cov.entry(rec.family.clone()).or_default();
        st.total += 1;
        if rec.tier == Tier::OracleOffline {
            st.excluded_offline += 1;
        }
        if rec.tier == Tier::UpstreamJsBug {
            st.excluded_js_bug += 1;
        }
        if is_200 {
            st.ok_200 += 1;
        }
        if rec.rust_status == 204
            && matches!(rec.method.to_ascii_uppercase().as_str(), "HEAD" | "OPTIONS")
        {
            st.ok_204_http += 1;
        }
        if positive {
            st.positive += 1;
        }
        *st.status_hist
            .entry(status_bucket(rec.rust_status))
            .or_insert(0) += 1;
        *st.outcome_hist.entry(outcome.to_string()).or_insert(0) += 1;
        if let Some(op) = op_kind {
            *st.op_counts.entry(op).or_insert(0) += 1;
        }
        st.req_sigs.insert(feats.req_sig);

        match outcome {
            "params:result_true" | "batch_validate:true" | "bundle:batch_true" => {
                st.saw_validate_true = true;
            }
            "params:result_false" | "batch_validate:false" | "bundle:batch_false" => {
                st.saw_validate_false = true;
            }
            "batch_validate:mixed" | "bundle:batch_mixed" => {
                st.saw_validate_true = true;
                st.saw_validate_false = true;
            }
            _ => {}
        }

        bump_feature(&mut fm.endpoints, &feats.endpoint, is_200);
        bump_feature(&mut fm.methods, &feats.method, is_200);
        for p in &feats.params {
            bump_feature(&mut fm.params, p, is_200);
        }
        for op in &feats.filter_ops {
            bump_feature(&mut fm.filter_ops, op, is_200);
        }
        for h in &feats.headers {
            bump_feature(&mut fm.headers, h, is_200);
        }
        for s in &feats.systems {
            bump_feature(&mut fm.systems, s, is_200);
            let se = sys_excl.entry(s.clone()).or_default();
            se.total += 1;
            if rec.tier == Tier::OracleOffline {
                se.oracle_offline += 1;
            }
            if rec.tier == Tier::UpstreamJsBug {
                se.upstream_js_bug += 1;
            }
        }
    }

    // Build per-family coverage sanity & anti-mirage alerts.
    let mut coverage_by_family = BTreeMap::new();
    let mut alerts = Vec::new();

    // C7: Surface any failed or dropped runner tasks as a coverage alert.
    if meta.failed_tasks > 0 || meta.dropped_tasks > 0 {
        alerts.push(CoverageAlert {
            family: "_runner".to_string(),
            reason: format!(
                "{} failed task(s) and {} dropped task(s) occurred during execution",
                meta.failed_tasks, meta.dropped_tasks
            ),
        });
    }

    // C4: Surface any generated family that had 0 executed records.
    for (gen_fam, gen_count) in &generated_by_family {
        if *gen_count > 0 && !fam_cov.contains_key(gen_fam) {
            alerts.push(CoverageAlert {
                family: gen_fam.clone(),
                reason: format!(
                    "entire family skipped/dropped (0/{gen_count} generated cases executed)"
                ),
            });
        }
    }

    for (fam, st) in fam_cov {
        let ok_pct = if st.total > 0 {
            round1(100.0 * st.ok_200 as f64 / st.total as f64)
        } else {
            0.0
        };
        let valid_in_fam = st
            .total
            .saturating_sub(st.excluded_offline + st.excluded_js_bug);

        // C4: Explicitly surface excluded families & offline exclusions in Coverage Alerts!
        if st.total > 0 && valid_in_fam == 0 {
            alerts.push(CoverageAlert {
                family: fam.clone(),
                reason: format!(
                    "entire family excluded from valid oracle (0/{} valid; {} ORACLE_OFFLINE, {} UPSTREAM_JS_BUG)",
                    st.total, st.excluded_offline, st.excluded_js_bug
                ),
            });
        } else if st.excluded_offline > 0 {
            alerts.push(CoverageAlert {
                family: fam.clone(),
                reason: format!(
                    "{}/{} cases excluded as ORACLE_OFFLINE (not verified against oracle)",
                    st.excluded_offline, st.total
                ),
            });
        }

        let is_error_focused = ERROR_FOCUSED_FAMILIES.contains(&fam.as_str())
            || fam.starts_with("adversarial_")
            || fam.starts_with("mutation_");

        if !is_error_focused {
            if st.ok_200 == 0 && st.ok_204_http == 0 {
                alerts.push(CoverageAlert {
                    family: fam.clone(),
                    reason: format!(
                        "0 responses returned 200 OK (total={}, statuses={:?})",
                        st.total, st.status_hist
                    ),
                });
            }
            if st.positive == 0 {
                alerts.push(CoverageAlert {
                    family: fam.clone(),
                    reason: format!(
                        "0 positive outcomes (total={}, ok_200={}, outcomes={:?})",
                        st.total, st.ok_200, st.outcome_hist
                    ),
                });
            }

            let half = (st.total / 2).max(2);
            let is_compare_fam = fam.contains("compare")
                || st.op_counts.get("compare").copied().unwrap_or(0) >= half;
            if is_compare_fam {
                let cmp_outcomes: Vec<&String> = st
                    .outcome_hist
                    .keys()
                    .filter(|k| {
                        k.starts_with("compare:")
                            && k.as_str() != "compare:indeterminate"
                            && k.as_str() != "compare:other"
                    })
                    .collect();
                if cmp_outcomes.len() < 2 {
                    alerts.push(CoverageAlert {
                        family: fam.clone(),
                        reason: format!("<2 distinct $compare outcomes (found={cmp_outcomes:?})"),
                    });
                }
            }

            let validate_ops = st.op_counts.get("validate-code").copied().unwrap_or(0)
                + st.op_counts
                    .get("batch-validate-code")
                    .copied()
                    .unwrap_or(0);
            let is_validate_fam = fam.contains("validate") || validate_ops >= half;
            if is_validate_fam && !(st.saw_validate_true && st.saw_validate_false) {
                let mut found = Vec::new();
                if st.saw_validate_true {
                    found.push("validate:true");
                }
                if st.saw_validate_false {
                    found.push("validate:false");
                }
                alerts.push(CoverageAlert {
                    family: fam.clone(),
                    reason: format!("<2 distinct $validate-code outcomes (found={found:?})"),
                });
            }
        }

        coverage_by_family.insert(
            fam,
            FamilyCoverage {
                total: st.total,
                ok_200: st.ok_200,
                ok_200_pct: ok_pct,
                positive_outcomes: st.positive,
                unique_request_signatures: st.req_sigs.len(),
                excluded_offline: st.excluded_offline,
                excluded_js_bug: st.excluded_js_bug,
                status_histogram: st.status_hist,
                outcome_histogram: st.outcome_hist,
            },
        );
    }

    // C4: Also surface any code system (e.g. HGVS http://varnomen.hgvs.org) whose entire
    // case set was excluded from valid oracle!
    for (sys, se) in sys_excl {
        let sys_valid = se
            .total
            .saturating_sub(se.oracle_offline + se.upstream_js_bug);
        if se.total > 0 && sys_valid == 0 {
            alerts.push(CoverageAlert {
                family: format!("system:{sys}"),
                reason: format!(
                    "entire code system excluded from valid oracle (0/{} valid; {} ORACLE_OFFLINE, {} UPSTREAM_JS_BUG)",
                    se.total, se.oracle_offline, se.upstream_js_bug
                ),
            });
        }
    }

    // Headline stats.
    let tc = |t: Tier| tier_counts.get(t.as_str()).copied().unwrap_or(0);
    let total = records.len();
    let byte_exact = tc(Tier::ByteExact);
    let canonical_exact = tc(Tier::CanonicalExact);
    let both_5xx_exact = tc(Tier::Both5xxExact);
    let known_non_semantic_variation = tc(Tier::KnownNonSemanticVariation);
    let extra_props_only = tc(Tier::ExtraPropsOnlyDiff);
    let refset_list_sorted_vs_legacy_cache = tc(Tier::RefsetListSortedVsLegacyCache);
    let order_only = tc(Tier::OrderOnlyDiff);
    let semantic_diff = tc(Tier::SemanticDiff);
    let status_diff = tc(Tier::StatusDiff);
    let upstream_js_bug = tc(Tier::UpstreamJsBug);
    let oracle_offline = tc(Tier::OracleOffline);
    let oracle_transport_error = tc(Tier::OracleTransportError);
    // Count EVERY case where rust_status >= 500 (transparently), while rust_server_error
    // only flags unhandled/mismatched Rust 5xx (excluding canonically identical BOTH_5XX_EXACT).
    let rust_500 = records.iter().filter(|r| r.rust_status >= 500).count();
    let rust_unmatched_500 = records
        .iter()
        .filter(|r| r.rust_status >= 500 && r.tier != Tier::Both5xxExact)
        .count();
    let rust_server_error = tc(Tier::RustServerError).max(rust_unmatched_500);

    // C3: ORACLE_TRANSPORT_ERROR is NOT excluded from valid_oracle!
    let valid_oracle = total.saturating_sub(upstream_js_bug + oracle_offline);
    let strict_exact = byte_exact + canonical_exact;
    let exact_pct = if valid_oracle > 0 {
        round2(100.0 * strict_exact as f64 / valid_oracle as f64)
    } else {
        0.0
    };
    let accepted_parity = strict_exact
        + both_5xx_exact
        + known_non_semantic_variation
        + extra_props_only
        + refset_list_sorted_vs_legacy_cache;
    let parity_pct = if valid_oracle > 0 {
        round2(100.0 * accepted_parity as f64 / valid_oracle as f64)
    } else {
        0.0
    };
    let remaining_unexplained =
        semantic_diff + status_diff + order_only + rust_server_error + oracle_transport_error;

    let headline = HeadlineReport {
        total,
        valid_oracle,
        upstream_js_bug,
        oracle_offline,
        oracle_transport_error,
        rust_server_error,
        rust_500,
        js_500: records.iter().filter(|r| r.js_status >= 500).count(),
        unhealthy_cases: records
            .iter()
            .filter(|r| {
                r.rust_status >= 500
                    || r.js_status >= 500
                    || r.rust_status == 0
                    || r.js_status == 0
                    || matches!(r.tier, Tier::RustServerError | Tier::OracleTransportError)
            })
            .count(),
        both_5xx_exact,
        byte_exact,
        canonical_exact,
        extra_props_only,
        refset_list_sorted_vs_legacy_cache,
        known_non_semantic_variation,
        order_only,
        semantic_diff,
        status_diff,
        remaining_unexplained,
        parity_pct,
        exact_pct,
    };

    // Split clusters into:
    //   1. `accepted_variation_clusters`: BOTH_5XX_EXACT, KNOWN_NON_SEMANTIC_VARIATION,
    //      REFSET_LIST_SORTED_VS_LEGACY_CACHE, EXTRA_PROPS_ONLY_DIFF
    //   2. `upstream_js_bug_clusters`: UPSTREAM_JS_BUG
    //   3. `oracle_issue_clusters`: UPSTREAM_JS_BUG + ORACLE_OFFLINE
    //   4. `top_clusters`: Remaining Unexplained Diffs ONLY (SEMANTIC_DIFF, STATUS_DIFF,
    //      ORDER_ONLY_DIFF, RUST_SERVER_ERROR, ORACLE_TRANSPORT_ERROR)
    let mut accepted_variation_clusters = Vec::new();
    let mut upstream_js_bug_clusters = Vec::new();
    let mut oracle_issue_clusters = Vec::new();
    let mut remaining_clusters = Vec::new();
    for (sig, cl) in clusters {
        let summary = ClusterSummary {
            signature: sig,
            tier: cl.tier,
            count: cl.count,
            families: cl.families.into_iter().collect(),
            example_case_id: cl.example_case_id,
            example_path: cl.example_path,
        };
        if matches!(
            summary.tier,
            Tier::Both5xxExact
                | Tier::KnownNonSemanticVariation
                | Tier::RefsetListSortedVsLegacyCache
                | Tier::ExtraPropsOnlyDiff
        ) {
            accepted_variation_clusters.push(summary);
        } else if summary.tier == Tier::UpstreamJsBug
            || summary.signature.starts_with("UPSTREAM_JS_BUG:")
        {
            upstream_js_bug_clusters.push(summary.clone());
            oracle_issue_clusters.push(summary);
        } else if summary.tier == Tier::OracleOffline
            || summary.signature.starts_with("ORACLE_OFFLINE:")
        {
            oracle_issue_clusters.push(summary);
        } else {
            remaining_clusters.push(summary);
        }
    }
    let sort_clusters = |v: &mut Vec<ClusterSummary>| {
        v.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.signature.cmp(&b.signature))
        });
    };
    sort_clusters(&mut accepted_variation_clusters);
    sort_clusters(&mut upstream_js_bug_clusters);
    sort_clusters(&mut oracle_issue_clusters);
    sort_clusters(&mut remaining_clusters);
    remaining_clusters.truncate(60);

    RunSummary {
        total,
        seed: meta.seed,
        scale: meta.scale,
        profile: meta.profile.clone(),
        allow_extra_properties: meta.allow_extra_properties,
        upstream_order_editions: meta.upstream_order_editions,
        js_sqlite_v2: meta.js_sqlite_v2,
        non_english_editions: meta.non_english_editions,
        strict_coverage: meta.strict_coverage,
        fail_on_diff: meta.fail_on_diff,
        fail_on_server_error: meta.fail_on_server_error,
        releases: meta.releases.clone(),
        failed_tasks: meta.failed_tasks,
        dropped_tasks: meta.dropped_tasks,
        headline,
        tiers: tier_counts,
        by_family,
        coverage_sanity: CoverageSanity {
            by_family: coverage_by_family,
            alerts,
        },
        feature_matrix: fm,
        accepted_variation_clusters,
        upstream_js_bug_clusters,
        oracle_issue_clusters,
        top_clusters: remaining_clusters,
    }
}

/// Produce a human-readable Markdown regression diff comparing two saved `RunSummary` runs.
pub fn compare_summaries(before: &RunSummary, after: &RunSummary) -> String {
    let mut out = String::new();
    let bh = &before.headline;
    let ah = &after.headline;

    let _ = writeln!(out, "# tx-fuzz Run Comparison\n");
    let _ = writeln!(
        out,
        "- **Before**: profile=`{}`, scale=`{}`, seed=`{}`, total=`{}`",
        before.profile, before.scale, before.seed, bh.total
    );
    let _ = writeln!(
        out,
        "- **After**:  profile=`{}`, scale=`{}`, seed=`{}`, total=`{}`\n",
        after.profile, after.scale, after.seed, ah.total
    );

    let _ = writeln!(out, "## Headline Delta\n");
    let _ = writeln!(out, "| Metric | Before | After | Delta |");
    let _ = writeln!(out, "|---|---:|---:|---:|");

    let row_pct = |buf: &mut String, label: &str, b: f64, a: f64| {
        let d = a - b;
        let sign = if d > 0.0 { "+" } else { "" };
        let _ = writeln!(buf, "| {label} | {b:.2}% | {a:.2}% | {sign}{d:.2}% |");
    };
    let row_int = |buf: &mut String, label: &str, b: usize, a: usize| {
        let d = a as isize - b as isize;
        let sign = if d > 0 { "+" } else { "" };
        let _ = writeln!(buf, "| {label} | {b} | {a} | {sign}{d} |");
    };

    row_pct(&mut out, "Strict Exact %", bh.exact_pct, ah.exact_pct);
    row_pct(
        &mut out,
        "Accepted Parity (Exact + Accepted Variations) %",
        bh.parity_pct,
        ah.parity_pct,
    );
    row_int(&mut out, "Total Requests", bh.total, ah.total);
    row_int(
        &mut out,
        "Cases with server or transport failures",
        bh.unhealthy_cases,
        ah.unhealthy_cases,
    );
    row_int(&mut out, "Valid Oracle", bh.valid_oracle, ah.valid_oracle);
    row_int(&mut out, "Byte Exact", bh.byte_exact, ah.byte_exact);
    row_int(
        &mut out,
        "Canonical Exact",
        bh.canonical_exact,
        ah.canonical_exact,
    );
    row_int(
        &mut out,
        "Both 5xx Exact",
        bh.both_5xx_exact,
        ah.both_5xx_exact,
    );
    row_int(
        &mut out,
        "Known Non-Semantic Variation",
        bh.known_non_semantic_variation,
        ah.known_non_semantic_variation,
    );
    row_int(
        &mut out,
        "Extra Props Only",
        bh.extra_props_only,
        ah.extra_props_only,
    );
    row_int(
        &mut out,
        "Refset List Sorted vs Legacy Cache",
        bh.refset_list_sorted_vs_legacy_cache,
        ah.refset_list_sorted_vs_legacy_cache,
    );
    row_int(
        &mut out,
        "Remaining Unexplained Diffs",
        bh.remaining_unexplained,
        ah.remaining_unexplained,
    );
    row_int(&mut out, "Order Only", bh.order_only, ah.order_only);
    row_int(
        &mut out,
        "Semantic Diff",
        bh.semantic_diff,
        ah.semantic_diff,
    );
    row_int(&mut out, "Status Diff", bh.status_diff, ah.status_diff);
    row_int(
        &mut out,
        "Rust Server Error",
        bh.rust_server_error,
        ah.rust_server_error,
    );
    row_int(&mut out, "Rust 500 Errors", bh.rust_500, ah.rust_500);
    row_int(
        &mut out,
        "Oracle Transport Error",
        bh.oracle_transport_error,
        ah.oracle_transport_error,
    );
    row_int(
        &mut out,
        "Upstream JS Bug",
        bh.upstream_js_bug,
        ah.upstream_js_bug,
    );
    row_int(
        &mut out,
        "Oracle Offline",
        bh.oracle_offline,
        ah.oracle_offline,
    );
    let _ = writeln!(out);

    // Cluster deltas
    let before_map: BTreeMap<&str, &ClusterSummary> = before
        .top_clusters
        .iter()
        .map(|c| (c.signature.as_str(), c))
        .collect();
    let after_map: BTreeMap<&str, &ClusterSummary> = after
        .top_clusters
        .iter()
        .map(|c| (c.signature.as_str(), c))
        .collect();

    let mut new_clusters: Vec<&ClusterSummary> = after_map
        .iter()
        .filter(|(k, _)| !before_map.contains_key(*k))
        .map(|(_, v)| *v)
        .collect();
    new_clusters.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.signature.cmp(&b.signature))
    });

    let mut resolved_clusters: Vec<&ClusterSummary> = before_map
        .iter()
        .filter(|(k, _)| !after_map.contains_key(*k))
        .map(|(_, v)| *v)
        .collect();
    resolved_clusters.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.signature.cmp(&b.signature))
    });

    let mut changed_clusters: Vec<(&ClusterSummary, &ClusterSummary, isize)> = after_map
        .iter()
        .filter_map(|(k, av)| {
            before_map.get(k).and_then(|bv| {
                let delta = av.count as isize - bv.count as isize;
                if delta != 0 {
                    Some((*bv, *av, delta))
                } else {
                    None
                }
            })
        })
        .collect();
    changed_clusters.sort_by(|a, b| {
        b.2.abs()
            .cmp(&a.2.abs())
            .then_with(|| a.1.signature.cmp(&b.1.signature))
    });

    if !new_clusters.is_empty() {
        let _ = writeln!(
            out,
            "## New Diff Clusters (Regressions: {})\n",
            new_clusters.len()
        );
        for cl in new_clusters {
            let _ = writeln!(
                out,
                "- **[+{}]** `{}` `{}` (example `{}`)",
                cl.count,
                cl.tier.as_str(),
                cl.signature,
                cl.example_case_id
            );
        }
        let _ = writeln!(out);
    }

    if !resolved_clusters.is_empty() {
        let _ = writeln!(
            out,
            "## Resolved Diff Clusters (Fixes: {})\n",
            resolved_clusters.len()
        );
        for cl in resolved_clusters {
            let _ = writeln!(
                out,
                "- **[-{}]** `{}` `{}` (was `{}`)",
                cl.count,
                cl.tier.as_str(),
                cl.signature,
                cl.example_case_id
            );
        }
        let _ = writeln!(out);
    }

    if !changed_clusters.is_empty() {
        let _ = writeln!(
            out,
            "## Changed Diff Clusters ({})\n",
            changed_clusters.len()
        );
        for (bv, av, delta) in changed_clusters {
            let sign = if delta > 0 { "+" } else { "" };
            let _ = writeln!(
                out,
                "- **[{sign}{delta}]** ({} -> {}) `{}` `{}`",
                bv.count,
                av.count,
                av.tier.as_str(),
                av.signature
            );
        }
        let _ = writeln!(out);
    }

    // Coverage alert delta
    let before_alerts: BTreeSet<(&str, &str)> = before
        .coverage_sanity
        .alerts
        .iter()
        .map(|a| (a.family.as_str(), a.reason.as_str()))
        .collect();
    let after_alerts: BTreeSet<(&str, &str)> = after
        .coverage_sanity
        .alerts
        .iter()
        .map(|a| (a.family.as_str(), a.reason.as_str()))
        .collect();
    let new_alerts: Vec<_> = after_alerts.difference(&before_alerts).collect();
    let fixed_alerts: Vec<_> = before_alerts.difference(&after_alerts).collect();
    if !new_alerts.is_empty() || !fixed_alerts.is_empty() {
        let _ = writeln!(out, "## Coverage Alert Changes\n");
        for (fam, reason) in new_alerts {
            let _ = writeln!(out, "- **NEW** `{fam}`: {reason}");
        }
        for (fam, reason) in fixed_alerts {
            let _ = writeln!(out, "- **RESOLVED** `{fam}`: {reason}");
        }
        let _ = writeln!(out);
    }

    // Feature matrix counts delta
    let bfm = &before.feature_matrix;
    let afm = &after.feature_matrix;
    let _ = writeln!(out, "## Feature Matrix Delta\n");
    let _ = writeln!(out, "| Dimension | Before | After | Delta |");
    let _ = writeln!(out, "|---|---:|---:|---:|");
    row_int(
        &mut out,
        "Endpoints",
        bfm.endpoints.len(),
        afm.endpoints.len(),
    );
    row_int(&mut out, "Methods", bfm.methods.len(), afm.methods.len());
    row_int(&mut out, "Parameters", bfm.params.len(), afm.params.len());
    row_int(
        &mut out,
        "Filter Ops",
        bfm.filter_ops.len(),
        afm.filter_ops.len(),
    );
    row_int(&mut out, "Headers", bfm.headers.len(), afm.headers.len());
    row_int(&mut out, "Systems", bfm.systems.len(), afm.systems.len());

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_record(
        id: &str,
        family: &str,
        path: &str,
        tier: Tier,
        rust_status: u16,
        js_status: u16,
        rust_body: Option<Value>,
    ) -> CaseRecord {
        CaseRecord {
            capture: None,
            replay_file: None,
            case_id: id.to_string(),
            family: family.to_string(),
            subkind: "sub".to_string(),
            release: "r4".to_string(),
            method: "GET".to_string(),
            path: path.to_string(),
            tier,
            signature: tier.as_str().to_string(),
            rust_status,
            js_status,
            key_order_exact: tier == Tier::ByteExact,
            content_type_exact: true,
            rust_ms: 1.0,
            js_ms: 1.0,
            oracle_issue: matches!(tier, Tier::UpstreamJsBug | Tier::OracleOffline)
                .then(|| format!("{}:test", tier.as_str())),
            diffs: Vec::new(),
            body: None,
            headers: BTreeMap::new(),
            rust_body,
            js_body: None,
        }
    }

    fn default_meta() -> RunMetadata {
        RunMetadata {
            seed: 42,
            scale: 2,
            profile: "full".to_string(),
            allow_extra_properties: false,
            upstream_order_editions: true,
            js_sqlite_v2: false,
            non_english_editions: false,
            strict_coverage: true,
            fail_on_diff: true,
            fail_on_server_error: false,
            releases: vec!["r4".to_string(), "r5".to_string()],
            failed_tasks: 0,
            dropped_tasks: 0,
        }
    }

    #[test]
    fn test_c4_excluded_offline_family_and_hgvs_never_report_none_alerts() {
        let mut records = Vec::new();
        let mut cases = Vec::new();
        for i in 0..36 {
            let id = format!("hgvs-{i}");
            let path = "/CodeSystem/$validate-code?url=http://varnomen.hgvs.org&code=NM_004006.2:c.4375C>T";
            cases.push(FuzzCase::get(&id, "hgvs", "hgvs-vc", "r4", path));
            records.push(make_record(
                &id,
                "hgvs",
                path,
                Tier::OracleOffline,
                200,
                500,
                Some(json!({"resourceType": "Parameters", "parameter": [{"name": "result", "valueBoolean": true}]})),
            ));
        }
        let summary = analyze_results(&records, &cases, &default_meta());
        assert!(
            !summary.alerts().is_empty(),
            "Expected coverage alert when 36 HGVS cases were excluded offline"
        );
        assert!(
            summary
                .alerts()
                .iter()
                .any(|a| a.family == "hgvs" && a.reason.contains("entire family excluded"))
        );
        let md = summary.render_markdown();
        assert!(!md.contains("**Coverage Alerts**: None"));
        assert!(md.contains("Coverage Alerts"));
    }

    #[test]
    fn test_c3_c5_c6_c7_and_refset_always_printed_in_summary_and_markdown() {
        let records = vec![
            make_record(
                "c1",
                "expand_snomed_ecl",
                "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=isa/1",
                Tier::ByteExact,
                200,
                200,
                Some(
                    json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "1"}]}}),
                ),
            ),
            make_record(
                "c2",
                "expand_snomed_ecl",
                "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=isa/2",
                Tier::OracleTransportError,
                200,
                0,
                Some(
                    json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "2"}]}}),
                ),
            ),
            make_record(
                "c3",
                "expand_snomed_ecl",
                "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=isa/3",
                Tier::RustServerError,
                500,
                500,
                Some(
                    json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception"}]}),
                ),
            ),
        ];
        let mut meta = default_meta();
        meta.allow_extra_properties = true;
        meta.failed_tasks = 1;
        meta.dropped_tasks = 1;
        let summary = analyze_results(&records, &[], &meta);

        // C3: ORACLE_TRANSPORT_ERROR stays in valid_oracle denominator & top_clusters
        assert_eq!(summary.headline.total, 3);
        assert_eq!(summary.headline.valid_oracle, 3);
        assert_eq!(summary.headline.oracle_transport_error, 1);
        assert!(
            summary
                .top_clusters
                .iter()
                .any(|c| c.tier == Tier::OracleTransportError)
        );

        // C5: Both-500 counted in rust_500 and rust_server_error
        assert_eq!(summary.headline.rust_500, 1);
        assert_eq!(summary.headline.rust_server_error, 1);

        // C6: unaccepted_diff_count includes oracle_transport_error, rust_server_error, failed/dropped tasks
        assert_eq!(summary.unaccepted_diff_count(), 4);

        // C7 + Item 8: summary.json always serializes all flags + REFSET_LIST_SORTED_VS_LEGACY_CACHE even when 0
        let json_val = serde_json::to_value(&summary).unwrap();
        assert_eq!(json_val["allow_extra_properties"], true);
        assert_eq!(json_val["upstream_order_editions"], true);
        assert_eq!(json_val["strict_coverage"], true);
        assert_eq!(json_val["fail_on_diff"], true);
        assert_eq!(json_val["seed"], 42);
        assert_eq!(json_val["scale"], 2);
        assert_eq!(json_val["releases"], json!(["r4", "r5"]));
        assert_eq!(json_val["failed_tasks"], 1);
        assert_eq!(json_val["dropped_tasks"], 1);
        assert_eq!(
            json_val["headline"]["refset_list_sorted_vs_legacy_cache"],
            0
        );
        assert_eq!(json_val["tiers"]["REFSET_LIST_SORTED_VS_LEGACY_CACHE"], 0);

        let md = summary.render_markdown();
        assert!(md.contains("REFSET_LIST_SORTED_VS_LEGACY_CACHE"));
        assert!(md.contains("rust_500=1"));
        assert!(md.contains("ORACLE_TRANSPORT_ERROR"));
    }

    #[test]
    fn test_refset_accepted_does_not_fail_on_diff() {
        let records = vec![make_record(
            "rs1",
            "editions_v2_deep",
            "/ValueSet/$expand?url=http://snomed.info/sct?fhir_vs=refset",
            Tier::RefsetListSortedVsLegacyCache,
            200,
            200,
            Some(
                json!({"resourceType": "ValueSet", "name": "SNOMEDCTReferenceSetList", "expansion": {"contains": [{"code": "1"}]}}),
            ),
        )];
        let summary = analyze_results(&records, &[], &default_meta());
        assert_eq!(summary.headline.refset_list_sorted_vs_legacy_cache, 1);
        assert_eq!(summary.headline.exact_pct, 0.0);
        assert_eq!(summary.headline.parity_pct, 100.0);
        assert_eq!(summary.unaccepted_diff_count(), 0);
        assert_eq!(summary.accepted_variation_clusters.len(), 1);
        assert!(summary.top_clusters.is_empty());
    }

    #[test]
    fn test_all_tiers_serde_matches_as_str() {
        for tier in ALL_TIERS {
            let serialized = serde_json::to_string(&tier).unwrap();
            assert_eq!(serialized, format!("\"{}\"", tier.as_str()));
            let roundtrip: Tier = serde_json::from_str(&serialized).unwrap();
            assert_eq!(roundtrip, tier);
        }
    }

    #[test]
    fn test_report_separates_strict_exact_accepted_variations_upstream_bugs_and_remaining() {
        let mut r_both500 = make_record(
            "b500",
            "editions",
            "/ValueSet/$expand",
            Tier::Both5xxExact,
            500,
            500,
            Some(
                json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception"}]}),
            ),
        );
        r_both500.signature = "BOTH_5XX_EXACT:500".to_string();

        let mut r_ecl = make_record(
            "ecl1",
            "expand_snomed_ecl",
            "/ValueSet/$expand",
            Tier::KnownNonSemanticVariation,
            400,
            400,
            Some(
                json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "invalid"}]}),
            ),
        );
        r_ecl.signature = "NON_SEMANTIC:ecl_parser_wording".to_string();

        let mut r_jsbug = make_record(
            "jsb1",
            "v3_vcl",
            "/ValueSet/$expand",
            Tier::UpstreamJsBug,
            200,
            200,
            Some(json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "dog"}]}})),
        );
        r_jsbug.signature = "UPSTREAM_JS_BUG:045_vcl_and_code_filter_union".to_string();
        r_jsbug.oracle_issue = Some(r_jsbug.signature.clone());

        let mut r_status = make_record(
            "st1",
            "adversarial_http",
            "/ValueSet/$expand",
            Tier::StatusDiff,
            400,
            422,
            Some(
                json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "invalid"}]}),
            ),
        );
        r_status.signature = "POST /ValueSet/$expand | STATUS:400_vs_422".to_string();

        let records = vec![
            make_record(
                "ex1",
                "editions",
                "/ValueSet/$expand",
                Tier::ByteExact,
                200,
                200,
                Some(
                    json!({"resourceType": "ValueSet", "expansion": {"contains": [{"code": "1"}]}}),
                ),
            ),
            r_both500,
            r_ecl,
            r_jsbug,
            r_status,
        ];

        let summary = analyze_results(&records, &[], &default_meta());
        let h = &summary.headline;

        // 5 total, 1 UPSTREAM_JS_BUG excluded -> 4 valid_oracle
        assert_eq!(h.total, 5);
        assert_eq!(h.valid_oracle, 4);
        assert_eq!(h.byte_exact, 1);
        assert_eq!(h.both_5xx_exact, 1);
        assert_eq!(h.known_non_semantic_variation, 1);
        assert_eq!(h.upstream_js_bug, 1);
        assert_eq!(h.status_diff, 1);
        // BOTH_5XX_EXACT is counted in raw rust_500 transparently, NOT in unhandled rust_server_error!
        assert_eq!(h.rust_500, 1);
        assert_eq!(h.rust_server_error, 0);
        // Strict exact = 1/4 = 25%, Accepted parity = 3/4 = 75%, Remaining unexplained = 1 (400 vs 422)
        assert_eq!(h.exact_pct, 25.0);
        assert_eq!(h.parity_pct, 75.0);
        assert_eq!(h.remaining_unexplained, 1);
        assert_eq!(summary.unaccepted_diff_count(), 1);

        // Clusters cleanly partitioned into their dedicated itemized lists
        assert_eq!(summary.accepted_variation_clusters.len(), 2);
        assert!(
            summary
                .accepted_variation_clusters
                .iter()
                .any(|c| c.signature == "BOTH_5XX_EXACT:500" && c.count == 1)
        );
        assert!(
            summary
                .accepted_variation_clusters
                .iter()
                .any(|c| c.signature == "NON_SEMANTIC:ecl_parser_wording" && c.count == 1)
        );
        assert_eq!(summary.upstream_js_bug_clusters.len(), 1);
        assert_eq!(
            summary.upstream_js_bug_clusters[0].signature,
            "UPSTREAM_JS_BUG:045_vcl_and_code_filter_union"
        );
        assert_eq!(summary.top_clusters.len(), 1);
        assert_eq!(
            summary.top_clusters[0].signature,
            "POST /ValueSet/$expand | STATUS:400_vs_422"
        );

        let md = summary.render_markdown();
        assert!(md.contains("Strict Exact (`BYTE_EXACT + CANONICAL_EXACT`)"));
        assert!(md.contains("Accepted Non-Semantic Variation Clusters"));
        assert!(md.contains("Documented Upstream JS Bug Clusters"));
        assert!(md.contains("Remaining Unexplained Diff Clusters"));
        assert!(md.contains("BOTH_5XX_EXACT:500"));
        assert!(md.contains("NON_SEMANTIC:ecl_parser_wording"));
        assert!(md.contains("UPSTREAM_JS_BUG:045_vcl_and_code_filter_union"));
        assert!(md.contains("STATUS:400_vs_422"));
    }
}
