//! Sync planning, TerminologyCapabilities filtering, and conversion receipt management.

use super::atom::{FeedEntry, is_newer_timestamp, parse_package_id_version_from_entry};
use super::library::{FhirsmithEndpoint, LibraryConfig, LibrarySourceKind};
use super::{BinaryKind, Result, validate_safe_segment};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

pub const RECEIPT_FORMAT: &str = "tx-import-sync-receipt/1";

/// A binary terminology asset (SNOMED cache, LOINC/RxNorm/NDC/UNII/OMOP/ICD-11/CPT SQLite DB).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryAsset {
    pub kind: BinaryKind,
    pub filename: String,
    pub fallback_filename: Option<String>,
    pub url: Option<String>,
    pub fallback_url: Option<String>,
    pub expected_sha256: Option<String>,
    pub expected_length: Option<u64>,
    pub is_default: bool,
    #[serde(default)]
    pub named_only: bool,
    pub identifier: Option<String>,
    pub version: Option<String>,
    pub local_path: Option<PathBuf>,
    pub sha256: Option<String>,
}

/// A FHIR npm package asset (`.tgz` tarball or unpacked package folder).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageAsset {
    pub id: String,
    pub version: Option<String>,
    pub url: Option<String>,
    pub expected_sha256: Option<String>,
    pub expected_length: Option<u64>,
    pub space: Option<String>,
    pub fhir_version: Option<String>,
    pub cs_only: bool,
    pub local_dir: Option<PathBuf>,
    pub local_tgz: Option<PathBuf>,
}

/// An individual FHIR terminology resource file or folder (`file:`, `folder:`, or syndicated resource).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceAsset {
    pub title: String,
    pub filename: String,
    pub url: Option<String>,
    pub expected_sha256: Option<String>,
    pub expected_length: Option<u64>,
    pub space: Option<String>,
    pub fhir_version: Option<String>,
    pub local_path: Option<PathBuf>,
}

/// An edition SQLite `.db` produced by a binary converter callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertedEdition {
    pub path: PathBuf,
    pub sha256: String,
    pub system: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup_name: Option<String>,
}

/// Conversion receipt persisted at `<out_dir>/editions/<stem>.receipt.json` for idempotent syncs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionReceipt {
    pub format: String,
    pub source_filename: String,
    pub source_sha256: String,
    pub kind: BinaryKind,
    pub upstream_order: bool,
    pub editions: Vec<ConvertedEdition>,
}

/// Resolved sync plan detailing all assets discovered from the configured source.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncPlan {
    pub binaries: Vec<BinaryAsset>,
    pub packages: Vec<PackageAsset>,
    pub resources: Vec<ResourceAsset>,
    pub ignored: Vec<String>,
    pub ucum_essence: Option<PathBuf>,
    pub language_registry: Option<PathBuf>,
    pub media_type_registry: Option<PathBuf>,
    pub resolved_cache_dir: Option<PathBuf>,
    pub closure_enabled: Option<bool>,
    pub errors_for_invalid_codes: Option<bool>,
}

/// Active CodeSystem versions and default versions parsed from a server's
/// `metadata?mode=terminology` (`TerminologyCapabilities`) response.
#[derive(Debug, Clone, Default)]
pub struct TerminologyCapabilitiesSummary {
    pub active_versions: HashMap<String, HashSet<String>>,
    pub default_versions: HashMap<String, String>,
}

pub(super) fn parse_system_filter(
    only_systems: &Option<Vec<String>>,
) -> Result<Option<HashSet<BinaryKind>>> {
    let Some(list) = only_systems else {
        return Ok(None);
    };
    if list.is_empty() {
        return Ok(None);
    }
    let mut set = HashSet::new();
    for raw in list {
        for part in raw.split(',') {
            let token = part.trim();
            if token.is_empty() {
                continue;
            }
            let kind = BinaryKind::from_source_type(token)
                .ok_or_else(|| format!("Unknown system filter '{token}'"))?;
            set.insert(kind);
        }
    }
    Ok(if set.is_empty() { None } else { Some(set) })
}

fn default_space_for_package(pkg_id: &str) -> Option<&'static str> {
    match pkg_id {
        "hl7.terminology" | "hl7.terminology.r4" | "hl7.terminology.r5" => Some("tho"),
        "fhir.tx.support" => Some("tx"),
        "ihe.formatcode.fhir" => Some("ihe"),
        "fhir.dicom" => Some("dicom"),
        "hl7.fhir.us.core" => Some("us"),
        "us.cdc.phinvads" => Some("cdc"),
        "hl7.fhir.uv.sdc" => Some("sdc"),
        "hl7.fhir.uv.ips" => Some("ips"),
        _ => None,
    }
}

pub(super) fn is_core_package_id(pkg_id: &str) -> bool {
    pkg_id
        .strip_prefix("hl7.fhir.r")
        .and_then(|rest| rest.strip_suffix(".core"))
        .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric()))
}

fn infer_fhir_version_from_package_id(pkg_id: &str) -> Option<&'static str> {
    if pkg_id == "hl7.fhir.r4.core" || pkg_id == "hl7.terminology.r4" {
        Some("4.0")
    } else if pkg_id == "hl7.fhir.r4b.core" {
        Some("4.3")
    } else if pkg_id == "hl7.fhir.r5.core" || pkg_id == "hl7.terminology.r5" {
        Some("5.0")
    } else if pkg_id == "hl7.fhir.r3.core" {
        Some("3.0")
    } else {
        None
    }
}

/// Derives the sibling `{base}/metadata?mode=terminology` URL from a syndication feed URL
/// or FHIR endpoint base URL.
pub fn terminology_capabilities_url(endpoint: &str) -> Result<Url> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Err("Terminology capabilities endpoint URL must not be empty".to_string());
    }
    let mut url = Url::parse(trimmed)
        .map_err(|e| format!("Invalid terminology capabilities URL for '{endpoint}': {e}"))?;
    let trimmed_path = url.path().trim_end_matches('/');
    let base_path = trimmed_path
        .strip_suffix("/syndication")
        .unwrap_or(trimmed_path)
        .trim_end_matches('/');
    let new_path = if base_path.is_empty() {
        "/metadata".to_string()
    } else {
        format!("{base_path}/metadata")
    };
    url.set_path(&new_path);
    url.set_query(Some("mode=terminology"));
    url.set_fragment(None);
    Ok(url)
}

/// Parses a FHIR `TerminologyCapabilities` JSON document into active and default versions.
pub fn parse_terminology_capabilities(val: &Value) -> TerminologyCapabilitiesSummary {
    let mut summary = TerminologyCapabilitiesSummary::default();
    if val.get("resourceType").and_then(Value::as_str) != Some("TerminologyCapabilities") {
        return summary;
    }
    let Some(code_systems) = val.get("codeSystem").and_then(Value::as_array) else {
        return summary;
    };
    for cs in code_systems {
        let Some(uri) = cs.get("uri").and_then(Value::as_str) else {
            continue;
        };
        let Some(versions) = cs.get("version").and_then(Value::as_array) else {
            continue;
        };
        let entry = summary.active_versions.entry(uri.to_string()).or_default();
        for v in versions {
            let Some(code) = v.get("code").and_then(Value::as_str) else {
                continue;
            };
            entry.insert(code.to_string());
            if v.get("isDefault").and_then(Value::as_bool) == Some(true) {
                summary
                    .default_versions
                    .insert(uri.to_string(), code.to_string());
            }
        }
    }
    summary
}

fn binary_tc_system_version(asset: &BinaryAsset) -> Option<(String, String)> {
    let raw_ver = asset.version.as_deref()?.trim();
    if raw_ver.is_empty() {
        return None;
    }
    let is_snomed = asset.kind == BinaryKind::Snomed
        || raw_ver.starts_with("http://snomed.info/sct/")
        || raw_ver.starts_with("http://snomed.info/xsct/");
    if is_snomed {
        return Some(("http://snomed.info/sct".to_string(), raw_ver.to_string()));
    }
    if let Some((sys, ver)) = raw_ver.split_once('|') {
        let sys = sys.trim();
        let ver = ver.trim();
        if !sys.is_empty() && !ver.is_empty() {
            return Some((sys.to_string(), ver.to_string()));
        }
    }
    let sys = asset
        .identifier
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| asset.kind.default_system_uri());
    if sys.is_empty() {
        None
    } else {
        Some((sys.to_string(), raw_ver.to_string()))
    }
}

/// Filters `plan.binaries` to versions currently active in `tc` and marks `is_default`.
pub fn apply_terminology_capabilities(plan: &mut SyncPlan, tc: &TerminologyCapabilitiesSummary) {
    plan.binaries.retain_mut(|asset| {
        let Some((sys, ver)) = binary_tc_system_version(asset) else {
            return true;
        };
        let Some(active) = tc.active_versions.get(&sys) else {
            return true;
        };
        if !active.contains(&ver) {
            return false;
        }
        if tc.default_versions.get(&sys).is_some_and(|d| d == &ver) {
            asset.is_default = true;
        }
        true
    });
}

pub(super) fn add_feed_entries_to_plan(
    entries: Vec<FeedEntry>,
    plan: &mut SyncPlan,
    system_filter: &Option<HashSet<BinaryKind>>,
    skip_packages: bool,
    r5_only: bool,
    all_archived: bool,
) -> Result<()> {
    let mut seen_binaries: HashSet<String> = plan
        .binaries
        .iter()
        .map(|b| format!("{}:{}", b.kind.as_str(), b.filename))
        .collect();
    let mut seen_packages: HashSet<String> = plan
        .packages
        .iter()
        .map(|p| {
            if all_archived {
                format!(
                    "{}#{}@{}",
                    p.id,
                    p.version.as_deref().unwrap_or(""),
                    p.fhir_version.as_deref().unwrap_or("")
                )
            } else {
                format!("{}@{}", p.id, p.fhir_version.as_deref().unwrap_or(""))
            }
        })
        .collect();
    let mut seen_resources: HashSet<String> = plan
        .resources
        .iter()
        .map(|r| r.url.clone().unwrap_or_else(|| r.filename.clone()))
        .collect();

    // When mirroring only active packages (default), keep the newest `updated` version per
    // `(pkg_id, fhir_version)` because FHIRsmith's Atom syndication feed is append-only.
    let mut active_pkg_winner: HashMap<String, (String, String)> = HashMap::new();
    if !all_archived && !skip_packages {
        for entry in &entries {
            if !entry.is_package() {
                continue;
            }
            let Some((pkg_id, pkg_ver)) = parse_package_id_version_from_entry(entry) else {
                continue;
            };
            let fhir_version = entry
                .fhir_version
                .clone()
                .or_else(|| infer_fhir_version_from_package_id(&pkg_id).map(str::to_string));
            if r5_only && !fhir_version.as_deref().is_some_and(|v| v.starts_with("5.")) {
                continue;
            }
            let slot = format!("{}@{}", pkg_id, fhir_version.as_deref().unwrap_or(""));
            let ver_str = pkg_ver.unwrap_or_default();
            match active_pkg_winner.get(&slot) {
                None => {
                    active_pkg_winner.insert(slot, (entry.updated.clone(), ver_str));
                }
                Some((existing_upd, _)) if is_newer_timestamp(&entry.updated, existing_upd) => {
                    active_pkg_winner.insert(slot, (entry.updated.clone(), ver_str));
                }
                _ => {}
            }
        }
    }

    for entry in entries {
        if let Some(kind) = entry.binary_kind() {
            if r5_only {
                continue;
            }
            if let Some(filter) = system_filter
                && !filter.contains(&kind)
            {
                continue;
            }
            let Some(filename) = entry.filename().map(str::to_string) else {
                continue;
            };
            let key = format!("{}:{}", kind.as_str(), filename);
            if !seen_binaries.insert(key) {
                continue;
            }
            plan.binaries.push(BinaryAsset {
                kind,
                filename,
                fallback_filename: None,
                url: Some(entry.href),
                fallback_url: None,
                expected_sha256: entry.sha256,
                expected_length: entry.length,
                is_default: false,
                named_only: false,
                identifier: entry.identifier,
                version: entry.version,
                local_path: None,
                sha256: None,
            });
        } else if entry.is_package() {
            if skip_packages {
                continue;
            }
            let Some((pkg_id, pkg_ver)) = parse_package_id_version_from_entry(&entry) else {
                continue;
            };
            validate_safe_segment("package id", &pkg_id)?;
            if let Some(ref v) = pkg_ver {
                validate_safe_segment("package version", v)?;
            }
            let fhir_version = entry
                .fhir_version
                .clone()
                .or_else(|| infer_fhir_version_from_package_id(&pkg_id).map(str::to_string));
            if r5_only {
                let is_r5 = fhir_version.as_deref().is_some_and(|v| v.starts_with("5."));
                if !is_r5 {
                    continue;
                }
            }
            if !all_archived {
                let slot = format!("{}@{}", pkg_id, fhir_version.as_deref().unwrap_or(""));
                let ver_str = pkg_ver.as_deref().unwrap_or("");
                if active_pkg_winner
                    .get(&slot)
                    .is_some_and(|(_, win_ver)| win_ver != ver_str)
                {
                    continue;
                }
            }
            let key = if all_archived {
                format!(
                    "{}#{}@{}",
                    pkg_id,
                    pkg_ver.as_deref().unwrap_or(""),
                    fhir_version.as_deref().unwrap_or("")
                )
            } else {
                format!("{}@{}", pkg_id, fhir_version.as_deref().unwrap_or(""))
            };
            if !seen_packages.insert(key) {
                continue;
            }
            let space = if is_core_package_id(&pkg_id) {
                None
            } else {
                default_space_for_package(&pkg_id).map(str::to_string)
            };
            plan.packages.push(PackageAsset {
                id: pkg_id,
                version: pkg_ver,
                url: Some(entry.href),
                expected_sha256: entry.sha256,
                expected_length: entry.length,
                space,
                fhir_version,
                cs_only: false,
                local_dir: None,
                local_tgz: None,
            });
        } else if entry.is_fhir_resource() {
            if r5_only {
                continue;
            }
            let filename = entry
                .filename()
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}.json", sanitize_stem(&entry.id)));
            if !seen_resources.insert(entry.href.clone()) {
                continue;
            }
            plan.resources.push(ResourceAsset {
                title: entry.title,
                filename,
                url: Some(entry.href),
                expected_sha256: entry.sha256,
                expected_length: entry.length,
                space: None,
                fhir_version: entry.fhir_version,
                local_path: None,
            });
        }
    }
    Ok(())
}

fn join_base_url(base_url: Option<&str>, filename: &str) -> Option<String> {
    let base = base_url?.trim();
    if base.is_empty() {
        return None;
    }
    if filename.starts_with("http://") || filename.starts_with("https://") {
        return Some(filename.to_string());
    }
    Some(format!(
        "{}/{}",
        base.trim_end_matches('/'),
        filename.trim_start_matches('/')
    ))
}

fn find_local_support_file(relative: &str, search_roots: &[PathBuf]) -> Option<PathBuf> {
    let p = Path::new(relative);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    for root in search_roots {
        let candidate = root.join(p);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn add_library_to_plan(
    lib: &LibraryConfig,
    lib_path: &Path,
    plan: &mut SyncPlan,
    system_filter: &Option<HashSet<BinaryKind>>,
    skip_packages: bool,
    extra_roots: &[PathBuf],
) {
    let mut search_roots = Vec::new();
    if let Some(parent) = lib_path.parent() {
        search_roots.push(parent.to_path_buf());
        if let Some(grandparent) = parent.parent() {
            search_roots.push(grandparent.to_path_buf());
        }
    }
    search_roots.extend(extra_roots.iter().cloned());
    if let Some(ref cache) = plan.resolved_cache_dir {
        search_roots.push(cache.clone());
    }

    plan.ignored.extend(lib.ignored.iter().cloned());

    for src in &lib.sources {
        match &src.kind {
            LibrarySourceKind::Binary { kind, candidates } => {
                if let Some(filter) = system_filter
                    && !filter.contains(kind)
                {
                    continue;
                }
                let primary = candidates[0].clone();
                let fallback = candidates.get(1).cloned();
                let url = join_base_url(lib.base_url.as_deref(), &primary);
                let fallback_url = fallback
                    .as_deref()
                    .and_then(|fb| join_base_url(lib.base_url.as_deref(), fb));
                plan.binaries.push(BinaryAsset {
                    kind: *kind,
                    filename: primary,
                    fallback_filename: fallback,
                    url,
                    fallback_url,
                    expected_sha256: None,
                    expected_length: None,
                    is_default: src.is_default,
                    named_only: src.named_only,
                    identifier: Some(kind.default_system_uri().to_string()),
                    version: None,
                    local_path: None,
                    sha256: None,
                });
            }
            LibrarySourceKind::Npm {
                package_id,
                version,
                cs_only,
            } => {
                if skip_packages {
                    continue;
                }
                let fhir_version =
                    infer_fhir_version_from_package_id(package_id).map(str::to_string);
                plan.packages.push(PackageAsset {
                    id: package_id.clone(),
                    version: version.clone(),
                    url: None,
                    expected_sha256: None,
                    expected_length: None,
                    space: src.prefix.clone(),
                    fhir_version,
                    cs_only: *cs_only,
                    local_dir: None,
                    local_tgz: None,
                });
            }
            LibrarySourceKind::UrlPackage { url, cs_only } => {
                if skip_packages {
                    continue;
                }
                let stripped = url
                    .split('#')
                    .next()
                    .unwrap_or(url)
                    .split('?')
                    .next()
                    .unwrap_or(url);
                let fname = stripped
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("package.tgz");
                let stem = fname
                    .strip_suffix(".tgz")
                    .or_else(|| fname.strip_suffix(".tar.gz"))
                    .filter(|s| !s.is_empty())
                    .unwrap_or("package");
                plan.packages.push(PackageAsset {
                    id: stem.to_string(),
                    version: None,
                    url: Some(url.clone()),
                    expected_sha256: None,
                    expected_length: None,
                    space: src.prefix.clone(),
                    fhir_version: None,
                    cs_only: *cs_only,
                    local_dir: None,
                    local_tgz: None,
                });
            }
            LibrarySourceKind::Ucum { path } => {
                if plan.ucum_essence.is_none() {
                    plan.ucum_essence = find_local_support_file(path, &search_roots);
                }
            }
            LibrarySourceKind::Internal { name } => {
                if name == "lang" && plan.language_registry.is_none() {
                    plan.language_registry =
                        find_local_support_file("tx/data/lang.dat", &search_roots)
                            .or_else(|| find_local_support_file("lang.dat", &search_roots));
                } else if name == "mimetypes" && plan.media_type_registry.is_none() {
                    plan.media_type_registry =
                        find_local_support_file("media-types.xml", &search_roots);
                }
            }
            LibrarySourceKind::File { path } | LibrarySourceKind::Folder { path } => {
                let resolved = find_local_support_file(path, &search_roots).or_else(|| {
                    let p = Path::new(path);
                    if p.is_absolute() && p.exists() {
                        Some(p.to_path_buf())
                    } else {
                        search_roots
                            .iter()
                            .map(|r| r.join(p))
                            .find(|candidate| candidate.exists())
                    }
                });
                let filename = Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("resource.json")
                    .to_string();
                plan.resources.push(ResourceAsset {
                    title: path.clone(),
                    filename,
                    url: None,
                    expected_sha256: None,
                    expected_length: None,
                    space: src.prefix.clone(),
                    fhir_version: None,
                    local_path: resolved,
                });
            }
            LibrarySourceKind::Ocl { .. } | LibrarySourceKind::Other { .. } => {}
        }
    }
}

/// Ensures endpoint core packages (`hl7.fhir.r4.core`, `hl7.fhir.r5.core`) are planned when
/// required by configured endpoints and not already listed.
pub(super) fn ensure_endpoint_core_packages(plan: &mut SyncPlan, endpoints: &[FhirsmithEndpoint]) {
    let mut need_r4 = false;
    let mut need_r5 = false;
    for ep in endpoints {
        if ep.fhir_version.starts_with("4.") {
            need_r4 = true;
        } else if ep.fhir_version.starts_with("5.") {
            need_r5 = true;
        }
    }
    if need_r4 && !plan.packages.iter().any(|p| p.id == "hl7.fhir.r4.core") {
        plan.packages.insert(
            0,
            PackageAsset {
                id: "hl7.fhir.r4.core".to_string(),
                version: Some("4.0.1".to_string()),
                url: None,
                expected_sha256: None,
                expected_length: None,
                space: None,
                fhir_version: Some("4.0".to_string()),
                cs_only: false,
                local_dir: None,
                local_tgz: None,
            },
        );
    }
    if need_r5 && !plan.packages.iter().any(|p| p.id == "hl7.fhir.r5.core") {
        plan.packages.push(PackageAsset {
            id: "hl7.fhir.r5.core".to_string(),
            version: Some("5.0.0".to_string()),
            url: None,
            expected_sha256: None,
            expected_length: None,
            space: None,
            fhir_version: Some("5.0".to_string()),
            cs_only: false,
            local_dir: None,
            local_tgz: None,
        });
    }
}

pub(super) fn sanitize_stem(name: &str) -> String {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let mut sanitized: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while sanitized.contains("..") {
        sanitized = sanitized.replace("..", "_");
    }
    let trimmed = sanitized.trim_start_matches('.');
    if trimmed.is_empty() {
        "artifact".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(super) fn compare_version_strings(a: &str, b: &str) -> std::cmp::Ordering {
    let parse_parts = |s: &str| -> Vec<Result<u64>> {
        s.split(['.', '-', '_'])
            .map(|p| p.parse::<u64>().map_err(|_| p.to_string()))
            .collect()
    };
    let pa = parse_parts(a);
    let pb = parse_parts(b);
    for (xa, xb) in pa.iter().zip(pb.iter()) {
        let ord = match (xa, xb) {
            (Ok(na), Ok(nb)) => na.cmp(nb),
            (Err(sa), Err(sb)) => sa.cmp(sb),
            (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
            (Err(_), Ok(_)) => std::cmp::Ordering::Less,
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    pa.len().cmp(&pb.len()).then_with(|| a.cmp(b))
}

pub(super) fn relative_to_or_full(path: &Path, base: &Path) -> PathBuf {
    path.strip_prefix(base)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}

pub(super) fn resolve_under(path: &Path, base: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

pub(super) fn try_load_valid_receipt(
    receipt_path: &Path,
    expected_kind: BinaryKind,
    source_sha256: &str,
    upstream_order: bool,
    out_dir: &Path,
) -> Option<Vec<ConvertedEdition>> {
    let raw = fs::read_to_string(receipt_path).ok()?;
    let receipt: ConversionReceipt = serde_json::from_str(&raw).ok()?;
    if receipt.format != RECEIPT_FORMAT || receipt.kind != expected_kind {
        return None;
    }
    if !receipt.source_sha256.eq_ignore_ascii_case(source_sha256)
        || receipt.upstream_order != upstream_order
        || receipt.editions.is_empty()
    {
        return None;
    }

    let canon_out = fs::canonicalize(out_dir).ok()?;
    let mut resolved_editions = Vec::with_capacity(receipt.editions.len());
    for mut ed in receipt.editions {
        if ed
            .path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return None;
        }
        let full = resolve_under(&ed.path, out_dir);
        if !full.is_file() {
            return None;
        }
        let canon_full = fs::canonicalize(&full).ok()?;
        if !canon_full.starts_with(&canon_out) {
            return None;
        }
        ed.path = full;
        resolved_editions.push(ed);
    }
    Some(resolved_editions)
}

pub(super) fn write_receipt_atomic(receipt_path: &Path, receipt: &ConversionReceipt) -> Result<()> {
    if let Some(parent) = receipt_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", receipt_path.display()));
    let body = serde_json::to_string_pretty(receipt)
        .map_err(|e| format!("Failed to serialize receipt: {e}"))?;
    fs::write(&tmp, format!("{body}\n"))
        .map_err(|e| format!("Failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, receipt_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!(
            "Failed to rename {} to {}: {e}",
            tmp.display(),
            receipt_path.display()
        )
    })
}
