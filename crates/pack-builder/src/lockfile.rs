//! Deterministic `pack.lock` JSON writer for immutable read-only SQLite IG packs.

use crate::hull::ExternalSystemSummary;
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackLock {
    pub schema: String,
    pub pack_format: String,
    pub ig: IgInfo,
    pub strip_narrative: bool,
    pub sqlite_pack: SqlitePackInfo,
    pub packages: Vec<LockedPackage>,
    pub terminology_summary: TerminologySummary,
    pub grammar_systems: Vec<String>,
    pub external_terminology_ledger: Vec<ExternalSystemSummary>,
    pub unresolved_value_sets: Vec<String>,
    pub unresolved_structure_definitions: Vec<String>,
    pub missing_package_dependencies: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IgInfo {
    pub id: String,
    pub version: String,
    pub fhir_version: String,
    pub canonical: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlitePackInfo {
    pub filename: String,
    pub sha256: String,
    pub bytes: u64,
    pub page_size: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockedPackage {
    pub load_order: usize,
    pub id: String,
    pub version: String,
    pub vid: String,
    pub requested: String,
    pub fhir_version: String,
    pub is_core: bool,
    pub is_root: bool,
    pub content_sha256: String,
    pub counts: PackageResourceCounts,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageResourceCounts {
    pub sd: usize,
    pub vs: usize,
    pub cs: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminologySummary {
    pub code_systems: usize,
    pub code_system_concepts: usize,
    pub value_sets: usize,
    pub value_set_members: usize,
    pub value_set_excludes: usize,
    pub stubbed_large_resources: usize,
}
