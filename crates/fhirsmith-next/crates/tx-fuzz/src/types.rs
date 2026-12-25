//! Shared data structures and deterministic PRNG for `tx-fuzz`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Deterministic SplitMix64 PRNG (zero platform drift, reproducible across runs).
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn seed(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9e37_79b9_7f4a_7c15),
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn gen_range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }

    pub fn gen_bool(&mut self, numerator: u64, denominator: u64) -> bool {
        (self.next_u64() % denominator) < numerator
    }

    pub fn choose<'a, T>(&mut self, slice: &'a [T]) -> Option<&'a T> {
        if slice.is_empty() {
            None
        } else {
            Some(&slice[self.gen_range(slice.len())])
        }
    }

    pub fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = self.gen_range(i + 1);
            slice.swap(i, j);
        }
    }

    pub fn sample<'a, T>(&mut self, slice: &'a [T], k: usize) -> Vec<&'a T> {
        let mut idxs: Vec<usize> = (0..slice.len()).collect();
        self.shuffle(&mut idxs);
        idxs.into_iter().take(k).map(|i| &slice[i]).collect()
    }
}

/// Supported FHIR releases targeted by `tx-fuzz`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FhirVersion {
    R3,
    R4,
    R5,
}

impl FhirVersion {
    /// Short lowercase release slug (`"r3"`, `"r4"`, `"r5"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::R3 => "r3",
            Self::R4 => "r4",
            Self::R5 => "r5",
        }
    }

    /// Canonical HTTP path prefix (`"/r3"`, `"/r4"`, `"/r5"`).
    pub fn as_prefix(&self) -> &'static str {
        match self {
            Self::R3 => "/r3",
            Self::R4 => "/r4",
            Self::R5 => "/r5",
        }
    }

    /// Parse a release slug, prefix, or FHIR version string into a [`FhirVersion`].
    pub fn from_release_str(s: &str) -> Option<Self> {
        match s
            .trim()
            .trim_start_matches('/')
            .to_ascii_lowercase()
            .as_str()
        {
            "r3" | "3.0" | "3.0.2" | "stu3" => Some(Self::R3),
            "r4" | "4.0" | "4.0.1" => Some(Self::R4),
            "r5" | "5.0" | "5.0.0" => Some(Self::R5),
            _ => None,
        }
    }
}

impl std::fmt::Display for FhirVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One differential test case sent to both Rust (`fhirsmith-next`) and JS (`FHIRsmith`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FuzzCase {
    pub case_id: String,
    pub family: String,
    pub subkind: String,
    /// `"r3"`, `"r4"`, or `"r5"`
    pub release: String,
    pub method: String,
    /// Relative to `/r3`, `/r4`, or `/r5` (e.g. `"/ValueSet/$expand"`), or root-relative when `root_relative == true` (e.g. `"/VCL?vcl=..."`).
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    /// Raw string body (for mutation/malformed JSON/form-urlencoded tests).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_body: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// When true, send to server root (not prefixed with `/r4` or `/r5`).
    #[serde(default)]
    pub root_relative: bool,
}

impl FuzzCase {
    pub fn get(
        case_id: impl Into<String>,
        family: impl Into<String>,
        subkind: impl Into<String>,
        release: impl Into<String>,
        path: impl Into<String>,
    ) -> Self {
        Self {
            case_id: case_id.into(),
            family: family.into(),
            subkind: subkind.into(),
            release: release.into(),
            method: "GET".into(),
            path: path.into(),
            body: None,
            raw_body: None,
            headers: BTreeMap::new(),
            root_relative: false,
        }
    }

    pub fn post(
        case_id: impl Into<String>,
        family: impl Into<String>,
        subkind: impl Into<String>,
        release: impl Into<String>,
        path: impl Into<String>,
        body: Value,
    ) -> Self {
        Self {
            case_id: case_id.into(),
            family: family.into(),
            subkind: subkind.into(),
            release: release.into(),
            method: "POST".into(),
            path: path.into(),
            body: Some(body),
            raw_body: None,
            headers: BTreeMap::new(),
            root_relative: false,
        }
    }

    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.headers.insert(k.into(), v.into());
        self
    }

    pub fn with_root_relative(mut self) -> Self {
        self.root_relative = true;
        self
    }

    /// Parsed [`FhirVersion`] for `self.release`, if recognized.
    pub fn fhir_version(&self) -> Option<FhirVersion> {
        FhirVersion::from_release_str(&self.release)
    }

    /// Canonical path prefix for `self.release` (`"/r3"`, `"/r4"`, `"/r5"`, or `"/<release>"`).
    pub fn release_prefix(&self) -> String {
        if let Some(v) = self.fhir_version() {
            v.as_prefix().to_string()
        } else {
            format!("/{}", self.release.trim_start_matches('/'))
        }
    }
}

/// Raw HTTP response captured from one server.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub raw_body: String,
    /// Original bytes only when the text view required lossy decoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_utf8: Option<Vec<u8>>,
    pub elapsed_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport_error: Option<String>,
}

/// Comparison verdict tiers matching `tools/upstream_fuzz/comparator.py`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Tier {
    ByteExact,
    CanonicalExact,
    ExtraPropsOnlyDiff,
    RefsetListSortedVsLegacyCache,
    #[serde(rename = "BOTH_5XX_EXACT")]
    Both5xxExact,
    KnownNonSemanticVariation,
    OrderOnlyDiff,
    SemanticDiff,
    StatusDiff,
    UpstreamJsBug,
    OracleOffline,
    OracleTransportError,
    RustServerError,
}

impl Tier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Tier::ByteExact => "BYTE_EXACT",
            Tier::CanonicalExact => "CANONICAL_EXACT",
            Tier::ExtraPropsOnlyDiff => "EXTRA_PROPS_ONLY_DIFF",
            Tier::RefsetListSortedVsLegacyCache => "REFSET_LIST_SORTED_VS_LEGACY_CACHE",
            Tier::Both5xxExact => "BOTH_5XX_EXACT",
            Tier::KnownNonSemanticVariation => "KNOWN_NON_SEMANTIC_VARIATION",
            Tier::OrderOnlyDiff => "ORDER_ONLY_DIFF",
            Tier::SemanticDiff => "SEMANTIC_DIFF",
            Tier::StatusDiff => "STATUS_DIFF",
            Tier::UpstreamJsBug => "UPSTREAM_JS_BUG",
            Tier::OracleOffline => "ORACLE_OFFLINE",
            Tier::OracleTransportError => "ORACLE_TRANSPORT_ERROR",
            Tier::RustServerError => "RUST_SERVER_ERROR",
        }
    }
}

/// Single structural diff record emitted by the comparator.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiffItem {
    pub path: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub js: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Complete comparison outcome for one case.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComparisonResult {
    pub tier: Tier,
    pub signature: String,
    pub key_order_exact: bool,
    pub content_type_exact: bool,
    pub diffs: Vec<DiffItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_issue: Option<String>,
}

/// Stored case execution record written to `results.json` / `diffs.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaseRecord {
    #[serde(skip)]
    pub capture: Option<std::sync::Arc<crate::replay::Capture>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_file: Option<String>,
    pub case_id: String,
    pub family: String,
    pub subkind: String,
    pub release: String,
    pub method: String,
    pub path: String,
    pub tier: Tier,
    pub signature: String,
    pub rust_status: u16,
    pub js_status: u16,
    pub key_order_exact: bool,
    pub content_type_exact: bool,
    pub rust_ms: f64,
    pub js_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_issue: Option<String>,
    pub diffs: Vec<DiffItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust_body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub js_body: Option<Value>,
}

/// Matched edition pair (Rust tx-terminology/1 DB vs upstream JS source file).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MatchedEdition {
    pub name: String,
    pub system: String,
    pub version: Option<String>,
    pub rust_path: std::path::PathBuf,
    pub js_kind: String,
    pub js_path: std::path::PathBuf,
    pub is_default: bool,
    pub id_override: Option<String>,
    pub name_override: Option<String>,
    pub lookup_name_override: Option<String>,
}

/// Stratified sample extracted from one edition SQLite DB.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EditionSample {
    pub name: String,
    pub system: String,
    pub version: Option<String>,
    pub active_codes: Vec<(String, String)>,
    pub inactive_codes: Vec<(String, String)>,
    pub parent_child: Vec<(String, String)>,
    pub properties: Vec<String>,
    pub literal_values: BTreeMap<String, Vec<String>>,
    pub refsets: Vec<String>,
    pub attributes: Vec<(String, String)>,
    pub answer_lists: Vec<String>,
    pub languages: Vec<String>,
    pub words: Vec<String>,
    pub inactive_statuses: BTreeMap<String, String>,
    pub multi_hop_pairs: Vec<(String, String)>,
    pub multi_parent_codes: Vec<String>,
    pub null_display_codes: Vec<String>,
    pub special_char_codes: Vec<String>,
    pub not_selectable_codes: Vec<String>,
    pub concrete_props: Vec<String>,
    pub large_refsets: Vec<String>,
    pub record_refsets: Vec<(String, Vec<String>)>,
    pub inactive_with_hist: Vec<String>,
    pub loinc_parts: Vec<String>,
    pub loinc_answers: Vec<String>,
    pub loinc_refsets: Vec<String>,
    pub rxnorm_auis: Vec<(String, String)>,
    pub omop_mapped: BTreeMap<String, Vec<(String, String)>>,
    pub cpt_modifiers: Vec<String>,
    pub cpt_inactive: Vec<String>,
    /// SNOMED primitive active concepts that have at least one defining non-IS-A attribute.
    #[serde(default)]
    pub primitive_with_defining_attrs: Vec<String>,
    /// SNOMED sufficiently-defined active concepts.
    #[serde(default)]
    pub sufficiently_defined_codes: Vec<String>,
    /// SNOMED active concepts carrying concrete literal attributes (`(code, attr_code, fhir_type, value)`).
    #[serde(default)]
    pub concrete_domain_codes: Vec<(String, String, String, String)>,
    /// SNOMED language refset SCTIDs (`property.role = 'language'`).
    #[serde(default)]
    pub language_refsets: Vec<String>,
    /// SNOMED distinct `moduleId` concept codes present in the edition.
    #[serde(default)]
    pub modules: Vec<String>,
    /// SNOMED distinct `effectiveTime` values present in the edition.
    #[serde(default)]
    pub effective_times: Vec<String>,
    /// SNOMED concepts with non-English designations (`(code, language, text)`).
    #[serde(default)]
    pub non_english_concepts: Vec<(String, String, String)>,
}

/// Sampled FHIR package resources for one FHIR release (`r3`, `r4`, or `r5`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackageSample {
    pub release: String,
    pub code_systems: Vec<Value>,
    pub value_sets: Vec<Value>,
    pub concept_maps: Vec<Value>,
    pub package_supplements: Vec<Value>,
    pub package_examples: Vec<Value>,
    pub package_not_present: Vec<Value>,
}

/// Complete sampled corpus across all matched editions and FHIR packages.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FuzzCorpus {
    pub editions: BTreeMap<String, EditionSample>,
    pub by_system: BTreeMap<String, Vec<EditionSample>>,
    pub packages: BTreeMap<String, PackageSample>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fhir_version_r3_r4_r5() {
        assert_eq!(FhirVersion::R3.as_str(), "r3");
        assert_eq!(FhirVersion::R3.as_prefix(), "/r3");
        assert_eq!(FhirVersion::R4.as_str(), "r4");
        assert_eq!(FhirVersion::R4.as_prefix(), "/r4");
        assert_eq!(FhirVersion::R5.as_str(), "r5");
        assert_eq!(FhirVersion::R5.as_prefix(), "/r5");

        assert_eq!(FhirVersion::from_release_str("r3"), Some(FhirVersion::R3));
        assert_eq!(FhirVersion::from_release_str("/r3"), Some(FhirVersion::R3));
        assert_eq!(
            FhirVersion::from_release_str("3.0.2"),
            Some(FhirVersion::R3)
        );
        assert_eq!(FhirVersion::from_release_str("STU3"), Some(FhirVersion::R3));
        assert_eq!(FhirVersion::from_release_str("r4"), Some(FhirVersion::R4));
        assert_eq!(FhirVersion::from_release_str("r5"), Some(FhirVersion::R5));
        assert_eq!(FhirVersion::from_release_str("r6"), None);

        let c = FuzzCase::get("c1", "stu3_r3_deep", "meta", "r3", "/metadata");
        assert_eq!(c.fhir_version(), Some(FhirVersion::R3));
        assert_eq!(c.release_prefix(), "/r3");
    }
}
