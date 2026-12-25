//! Pure-Rust FHIRsmith syndication feed crawler, `library.yml` / `config.json` parser,
//! and terminology download/sync/manifest orchestrator.
//!
//! Supports bootstrapping a ready-to-run `fhirsmith-next` directory from:
//! - A FHIRsmith Atom syndication endpoint (e.g. `https://tx.fhir.org/r4/syndication`),
//!   walking RFC 5005 `prev-archive` links backwards through all archive pages.
//! - A FHIRsmith `library.yml` file (e.g. `tx.fhir.org.yml`).
//! - A FHIRsmith `config.json` file (discovering `librarySource`, `terminologyCache`, and endpoints).

mod atom;
mod io;
mod library;
mod manifest;
mod plan;
#[cfg(test)]
mod tests;

pub use crate::writer::sha256_file;
pub use atom::{
    ATOM_NS, FH_NS, FHIRSMITH_SCHEME, FeedEntry, FeedPage, NCTS_NS, NCTS_SCHEME,
    deduplicate_entries, normalize_feed_url, parse_atom_page,
};
pub use io::{
    DEFAULT_PACKAGE_REGISTRY, DEFAULT_PACKAGE_WEB_BASE, fetch_feed, fetch_feed_with_client,
    validate_remote_url,
};
pub use library::{
    FhirsmithConfig, FhirsmithEndpoint, LibraryConfig, LibrarySource, LibrarySourceKind,
    is_valid_id_space, parse_fhirsmith_config, parse_fhirsmith_config_str, parse_library_source,
    parse_library_yml, parse_library_yml_str,
};
pub use manifest::build_manifest_json;
pub use plan::{
    BinaryAsset, ConversionReceipt, ConvertedEdition, PackageAsset, RECEIPT_FORMAT, ResourceAsset,
    SyncPlan, TerminologyCapabilitiesSummary, apply_terminology_capabilities,
    parse_terminology_capabilities, terminology_capabilities_url,
};

use io::{
    build_http_client, fetch_feed_with_options, fetch_terminology_capabilities,
    resolve_or_download_binary, resolve_or_download_package, resolve_or_download_resource,
};
use plan::{
    add_feed_entries_to_plan, add_library_to_plan, ensure_endpoint_core_packages,
    parse_system_filter, relative_to_or_full, resolve_under, sanitize_stem, try_load_valid_receipt,
    write_receipt_atomic,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, String>;

pub const DEFAULT_LISTEN: &str = "127.0.0.1:19730";

/// Binary terminology source types supported by FHIRsmith and `tx-import`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BinaryKind {
    Snomed,
    Loinc,
    RxNorm,
    Ndc,
    Unii,
    Omop,
    Icd11,
    Cpt,
    /// Pre-converted `tx-terminology/1` SQLite database (`TX_TERMINOLOGY_DB` / `*-v2`).
    TxTerminology,
}

impl BinaryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Snomed => "snomed",
            Self::Loinc => "loinc",
            Self::RxNorm => "rxnorm",
            Self::Ndc => "ndc",
            Self::Unii => "unii",
            Self::Omop => "omop",
            Self::Icd11 => "icd11",
            Self::Cpt => "cpt",
            Self::TxTerminology => "tx-terminology",
        }
    }

    pub fn category_term(self) -> &'static str {
        match self {
            Self::Snomed => "SNOMED_CACHE",
            Self::Loinc => "LOINC_DB",
            Self::RxNorm => "RXNORM_DB",
            Self::Ndc => "NDC_DB",
            Self::Unii => "UNII_DB",
            Self::Omop => "OMOP_DB",
            Self::Icd11 => "ICD11_DB",
            Self::Cpt => "CPT_DB",
            Self::TxTerminology => "TX_TERMINOLOGY_DB",
        }
    }

    pub fn from_source_type(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "snomed" | "sct" | "snomed_cache" => Some(Self::Snomed),
            "loinc" | "loinc_db" => Some(Self::Loinc),
            "rxnorm" | "rx" | "rxnorm_db" => Some(Self::RxNorm),
            "ndc" | "ndc_db" => Some(Self::Ndc),
            "unii" | "unii_db" => Some(Self::Unii),
            "omop" | "omop_db" => Some(Self::Omop),
            "icd11" | "icd-11" | "icd11_db" => Some(Self::Icd11),
            "cpt" | "cpt_db" => Some(Self::Cpt),
            "tx-terminology" | "tx_terminology_db" | "sqlite-v2" | "snomed-v2" | "loinc-v2"
            | "rxnorm-v2" | "ndc-v2" | "icd11-v2" | "omop-v2" | "unii-v2" | "cpt-v2" => {
                Some(Self::TxTerminology)
            }
            _ => None,
        }
    }

    pub fn from_category_term(term: &str) -> Option<Self> {
        match term.trim() {
            "SNOMED_CACHE" => Some(Self::Snomed),
            "LOINC_DB" => Some(Self::Loinc),
            "RXNORM_DB" => Some(Self::RxNorm),
            "NDC_DB" => Some(Self::Ndc),
            "UNII_DB" => Some(Self::Unii),
            "OMOP_DB" => Some(Self::Omop),
            "ICD11_DB" => Some(Self::Icd11),
            "CPT_DB" => Some(Self::Cpt),
            "TX_TERMINOLOGY_DB" => Some(Self::TxTerminology),
            _ => None,
        }
    }

    pub fn default_system_uri(self) -> &'static str {
        match self {
            Self::Snomed => "http://snomed.info/sct",
            Self::Loinc => "http://loinc.org",
            Self::RxNorm => "http://www.nlm.nih.gov/research/umls/rxnorm",
            Self::Ndc => "http://hl7.org/fhir/sid/ndc",
            Self::Unii => "http://fdasis.nlm.nih.gov",
            Self::Omop => "https://fhir-terminology.ohdsi.org",
            Self::Icd11 => "http://id.who.int/icd/release/11/mms",
            Self::Cpt => "http://www.ama-assn.org/go/cpt",
            Self::TxTerminology => "",
        }
    }
}

/// Validates a package `id` or `version` against strict `[A-Za-z0-9._-]+`, rejecting empty strings,
/// leading `.`, `..`, `/`, and `\`.
pub fn validate_safe_segment(label: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.starts_with('.')
        || value.contains("..")
        || value.contains('/')
        || value.contains('\\')
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "Invalid {label} '{value}': must match [A-Za-z0-9._-]+ without leading '.', '..', '/', or '\\'"
        ));
    }
    Ok(())
}

/// Where `tx-import sync` discovers terminology artifacts to sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncSource {
    Feed(String),
    LibraryYml(PathBuf),
    FhirsmithConfig(PathBuf),
}

/// Configuration for [`run_sync`].
#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub source: SyncSource,
    pub out_dir: PathBuf,
    pub cache_dir: Option<PathBuf>,
    pub upstream_order: bool,
    pub dry_run: bool,
    pub skip_packages: bool,
    pub all_archived: bool,
    pub delete_sources: bool,
    pub allow_http: bool,
    pub only_systems: Option<Vec<String>>,
    pub listen: String,
    pub public_base_url: Option<String>,
    pub r5_feed: Option<String>,
}

impl SyncConfig {
    pub fn new(source: SyncSource, out_dir: PathBuf) -> Self {
        Self {
            source,
            out_dir,
            cache_dir: None,
            upstream_order: false,
            dry_run: false,
            skip_packages: false,
            all_archived: false,
            delete_sources: false,
            allow_http: false,
            only_systems: None,
            listen: DEFAULT_LISTEN.to_string(),
            public_base_url: None,
            r5_feed: None,
        }
    }
}

/// Outcome returned by [`run_sync`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncReport {
    pub plan: SyncPlan,
    pub downloaded_files: Vec<PathBuf>,
    pub reused_files: Vec<PathBuf>,
    pub converted_binaries: Vec<String>,
    pub cached_conversions: Vec<String>,
    pub unpacked_packages: Vec<PathBuf>,
    pub editions: Vec<ConvertedEdition>,
    pub manifest_path: Option<PathBuf>,
    pub dry_run: bool,
}

/// Builds a [`SyncPlan`] from the configured [`SyncSource`] (plus optional `r5_feed`).
pub async fn build_sync_plan(config: &SyncConfig) -> Result<SyncPlan> {
    let client = build_http_client()?;
    build_sync_plan_with_client(&client, config).await
}

async fn build_sync_plan_with_client(
    client: &reqwest::Client,
    config: &SyncConfig,
) -> Result<SyncPlan> {
    let system_filter = parse_system_filter(&config.only_systems)?;
    let mut plan = SyncPlan {
        resolved_cache_dir: config.cache_dir.clone(),
        ..SyncPlan::default()
    };

    match &config.source {
        SyncSource::Feed(endpoint) => {
            let entries = fetch_feed_with_options(client, endpoint, config.allow_http).await?;
            add_feed_entries_to_plan(
                entries,
                &mut plan,
                &system_filter,
                config.skip_packages,
                false,
                config.all_archived,
            )?;
            if !config.all_archived {
                let tc = fetch_terminology_capabilities(client, endpoint, config.allow_http)
                    .await
                    .map_err(|e| {
                        format!(
                            "{e}; pass --all-archived if the upstream server does not expose metadata?mode=terminology"
                        )
                    })?;
                apply_terminology_capabilities(&mut plan, &tc);
            }
        }
        SyncSource::LibraryYml(yml_path) => {
            let lib = parse_library_yml(yml_path)?;
            add_library_to_plan(
                &lib,
                yml_path,
                &mut plan,
                &system_filter,
                config.skip_packages,
                &[],
            );
        }
        SyncSource::FhirsmithConfig(cfg_path) => {
            let fcfg = parse_fhirsmith_config(cfg_path)?;
            if plan.resolved_cache_dir.is_none() {
                plan.resolved_cache_dir = fcfg.terminology_cache.clone();
            }
            plan.closure_enabled = fcfg.closure_enabled;
            plan.errors_for_invalid_codes = fcfg.errors_for_invalid_codes;

            let lib = parse_library_yml(&fcfg.library_source)?;
            let mut extra_roots = Vec::new();
            if let Some(parent) = cfg_path.parent() {
                extra_roots.push(parent.to_path_buf());
            }
            add_library_to_plan(
                &lib,
                &fcfg.library_source,
                &mut plan,
                &system_filter,
                config.skip_packages,
                &extra_roots,
            );

            if !config.skip_packages {
                ensure_endpoint_core_packages(&mut plan, &fcfg.endpoints);
            }
        }
    }

    if let Some(ref r5_endpoint) = config.r5_feed
        && !config.skip_packages
    {
        let r5_entries = fetch_feed_with_options(client, r5_endpoint, config.allow_http).await?;
        add_feed_entries_to_plan(
            r5_entries,
            &mut plan,
            &system_filter,
            false,
            true,
            config.all_archived,
        )?;
    }

    Ok(plan)
}

/// Runs the full download, conversion, package unpacking, and manifest generation workflow.
///
/// The `convert` callback receives `(&BinaryAsset, &Path /* editions_dir */, bool /* upstream_order */)`
/// and returns all produced `tx-terminology/1` [`ConvertedEdition`] files for that binary.
pub async fn run_sync<F>(config: &SyncConfig, convert: F) -> Result<SyncReport>
where
    F: Fn(&BinaryAsset, &Path, bool) -> Result<Vec<ConvertedEdition>>,
{
    let client = build_http_client()?;
    let mut plan = build_sync_plan_with_client(&client, config).await?;

    if config.dry_run {
        return Ok(SyncReport {
            plan,
            downloaded_files: Vec::new(),
            reused_files: Vec::new(),
            converted_binaries: Vec::new(),
            cached_conversions: Vec::new(),
            unpacked_packages: Vec::new(),
            editions: Vec::new(),
            manifest_path: None,
            dry_run: true,
        });
    }

    let sources_dir = config.out_dir.join("sources");
    let editions_dir = config.out_dir.join("editions");
    let packages_dir = config.out_dir.join("packages");
    let resources_dir = config.out_dir.join("resources");
    for dir in [&config.out_dir, &sources_dir, &editions_dir, &packages_dir] {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))?;
    }

    let mut downloaded_files = Vec::new();
    let mut newly_downloaded: HashSet<PathBuf> = HashSet::new();
    let mut reused_files = Vec::new();
    let mut converted_binaries = Vec::new();
    let mut cached_conversions = Vec::new();
    let mut unpacked_packages = Vec::new();
    let mut editions_with_flags: Vec<(ConvertedEdition, bool, bool)> = Vec::new();

    let cache_dir = plan.resolved_cache_dir.clone();

    // 1. Download/reuse binaries and run idempotent conversions via receipts
    let total_bins = plan.binaries.len();
    for (idx, asset) in plan.binaries.iter_mut().enumerate() {
        let stem = sanitize_stem(&asset.filename);
        let receipt_path = editions_dir.join(format!("{stem}.receipt.json"));

        // When the feed already gave us expected_sha256 and a matching receipt + output editions
        // exist on disk, skip downloading the raw source file completely.
        if let Some(expected_sha) = asset.expected_sha256.as_deref()
            && let Some(cached_editions) = try_load_valid_receipt(
                &receipt_path,
                asset.kind,
                expected_sha,
                config.upstream_order,
                &config.out_dir,
            )
        {
            eprintln!(
                "[tx-import sync] [{}/{}] cached (receipt matches feed SHA-256): {}",
                idx + 1,
                total_bins,
                asset.filename
            );
            asset.sha256 = Some(expected_sha.to_string());
            cached_conversions.push(asset.filename.clone());
            for ed in cached_editions {
                editions_with_flags.push((ed, asset.is_default, asset.named_only));
            }
            continue;
        }

        eprintln!(
            "[tx-import sync] [{}/{}] fetching {} ({})...",
            idx + 1,
            total_bins,
            asset.filename,
            asset.kind.as_str()
        );
        let dl_before = downloaded_files.len();
        resolve_or_download_binary(
            &client,
            asset,
            &sources_dir,
            cache_dir.as_deref(),
            config.allow_http,
            &mut downloaded_files,
            &mut reused_files,
        )
        .await?;
        for p in &downloaded_files[dl_before..] {
            newly_downloaded.insert(p.clone());
        }

        let source_sha = asset
            .sha256
            .clone()
            .ok_or_else(|| format!("Missing SHA-256 for binary {}", asset.filename))?;

        if let Some(cached_editions) = try_load_valid_receipt(
            &receipt_path,
            asset.kind,
            &source_sha,
            config.upstream_order,
            &config.out_dir,
        ) {
            eprintln!(
                "[tx-import sync] [{}/{}] cached conversion: {}",
                idx + 1,
                total_bins,
                asset.filename
            );
            cached_conversions.push(asset.filename.clone());
            for ed in cached_editions {
                editions_with_flags.push((ed, asset.is_default, asset.named_only));
            }
            if config.delete_sources
                && let Some(ref lp) = asset.local_path
                && newly_downloaded.contains(lp)
            {
                let _ = fs::remove_file(lp);
            }
            continue;
        }

        eprintln!(
            "[tx-import sync] [{}/{}] converting {}...",
            idx + 1,
            total_bins,
            asset.filename
        );
        let mut produced = convert(asset, &editions_dir, config.upstream_order)?;
        let mut receipt_editions = Vec::with_capacity(produced.len());
        for ed in &mut produced {
            let full = resolve_under(&ed.path, &config.out_dir);
            if !full.is_file() {
                return Err(format!(
                    "Converter for {} returned missing edition file {}",
                    asset.filename,
                    full.display()
                ));
            }
            if ed.sha256.is_empty() {
                ed.sha256 = sha256_file(&full)?;
            }
            ed.path = full.clone();
            let mut stored = ed.clone();
            stored.path = relative_to_or_full(&full, &config.out_dir);
            receipt_editions.push(stored);
        }

        let receipt = ConversionReceipt {
            format: RECEIPT_FORMAT.to_string(),
            source_filename: asset.filename.clone(),
            source_sha256: source_sha,
            kind: asset.kind,
            upstream_order: config.upstream_order,
            editions: receipt_editions,
        };
        write_receipt_atomic(&receipt_path, &receipt)?;
        converted_binaries.push(asset.filename.clone());
        eprintln!(
            "[tx-import sync] [{}/{}] converted {} -> {} edition(s)",
            idx + 1,
            total_bins,
            asset.filename,
            produced.len()
        );
        if config.delete_sources
            && let Some(ref lp) = asset.local_path
            && newly_downloaded.contains(lp)
        {
            let _ = fs::remove_file(lp);
        }
        for ed in produced {
            editions_with_flags.push((ed, asset.is_default, asset.named_only));
        }
    }

    // 2. Download & unpack FHIR packages
    if !config.skip_packages {
        for pkg in &mut plan.packages {
            let dl_before = downloaded_files.len();
            resolve_or_download_package(
                &client,
                pkg,
                &packages_dir,
                cache_dir.as_deref(),
                config.allow_http,
                &mut downloaded_files,
                &mut reused_files,
                &mut unpacked_packages,
            )
            .await?;
            for p in &downloaded_files[dl_before..] {
                newly_downloaded.insert(p.clone());
            }
            if config.delete_sources
                && let Some(ref tgz) = pkg.local_tgz
                && newly_downloaded.contains(tgz)
            {
                let _ = fs::remove_file(tgz);
            }
        }
    }

    // 3. Download/resolve individual FHIR resources
    if !plan.resources.is_empty() {
        fs::create_dir_all(&resources_dir)
            .map_err(|e| format!("Failed to create {}: {e}", resources_dir.display()))?;
        for res in &mut plan.resources {
            resolve_or_download_resource(
                &client,
                res,
                &resources_dir,
                cache_dir.as_deref(),
                config.allow_http,
                &mut downloaded_files,
                &mut reused_files,
            )
            .await?;
        }
    }

    // 4. Emit <out_dir>/manifest.json atomically
    let manifest_val = build_manifest_json(config, &plan, &editions_with_flags)?;
    let manifest_path = config.out_dir.join("manifest.json");
    let manifest_tmp = config.out_dir.join("manifest.json.tmp");
    let manifest_body = serde_json::to_string_pretty(&manifest_val)
        .map_err(|e| format!("Failed to serialize manifest.json: {e}"))?;
    fs::write(&manifest_tmp, format!("{manifest_body}\n"))
        .map_err(|e| format!("Failed to write {}: {e}", manifest_tmp.display()))?;
    fs::rename(&manifest_tmp, &manifest_path).map_err(|e| {
        let _ = fs::remove_file(&manifest_tmp);
        format!(
            "Failed to rename {} to {}: {e}",
            manifest_tmp.display(),
            manifest_path.display()
        )
    })?;

    let editions = editions_with_flags
        .into_iter()
        .map(|(e, _, _)| e)
        .collect();

    Ok(SyncReport {
        plan,
        downloaded_files,
        reused_files,
        converted_binaries,
        cached_conversions,
        unpacked_packages,
        editions,
        manifest_path: Some(manifest_path),
        dry_run: false,
    })
}
