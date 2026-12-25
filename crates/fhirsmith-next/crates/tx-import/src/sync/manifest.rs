//! `manifest.json` generation for `fhirsmith-next`.

use super::library::is_valid_id_space;
use super::plan::{
    ConvertedEdition, SyncPlan, compare_version_strings, is_core_package_id, relative_to_or_full,
};
use super::{Result, SyncConfig, sha256_file};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

fn pick_default_code_system_versions(
    editions_with_flags: &[(ConvertedEdition, bool, bool)],
) -> BTreeMap<String, String> {
    let mut defaults: BTreeMap<String, String> = BTreeMap::new();
    let mut by_system: BTreeMap<String, Vec<&ConvertedEdition>> = BTreeMap::new();

    for (ed, is_default, named_only) in editions_with_flags {
        if *named_only || ed.system.is_empty() || ed.version.is_empty() {
            continue;
        }
        by_system.entry(ed.system.clone()).or_default().push(ed);
        if *is_default {
            defaults.insert(ed.system.clone(), ed.version.clone());
        }
    }

    // For systems with multiple loaded versions where none had an explicit `!` marker,
    // pick a deterministic newest default (preferring SNOMED CT Intl module 900000000000207008).
    for (system, eds) in by_system {
        if defaults.contains_key(&system) || eds.len() <= 1 {
            continue;
        }
        let chosen = if system == "http://snomed.info/sct" {
            let intl: Vec<&ConvertedEdition> = eds
                .iter()
                .copied()
                .filter(|e| e.version.contains("/900000000000207008/"))
                .collect();
            let pool = if intl.is_empty() { &eds } else { &intl };
            pool.iter()
                .copied()
                .max_by(|a, b| compare_version_strings(&a.version, &b.version))
        } else {
            eds.iter()
                .copied()
                .max_by(|a, b| compare_version_strings(&a.version, &b.version))
        };
        if let Some(best) = chosen {
            defaults.insert(system, best.version.clone());
        }
    }

    defaults
}

fn manifest_resource_entry(
    path: &Path,
    out_dir: &Path,
    space: Option<&str>,
    used_spaces: &mut HashSet<String>,
) -> Value {
    let rel = relative_to_or_full(path, out_dir)
        .to_string_lossy()
        .into_owned();
    let assigned_space = space
        .filter(|s| is_valid_id_space(s))
        .filter(|s| used_spaces.insert((*s).to_string()));
    match assigned_space {
        Some(sp) => json!({
            "source": rel,
            "space": sp,
        }),
        None => Value::String(rel),
    }
}

/// Builds a `manifest.json` [`Value`] conforming to `fhirsmith-next`'s `Manifest` schema.
pub fn build_manifest_json(
    config: &SyncConfig,
    plan: &SyncPlan,
    editions_with_flags: &[(ConvertedEdition, bool, bool)],
) -> Result<Value> {
    let mut root = Map::new();
    root.insert("listen".to_string(), json!(config.listen));
    if let Some(ref base) = config.public_base_url {
        root.insert("public_base_url".to_string(), json!(base));
    }
    root.insert("session_db".to_string(), json!("sessions.sqlite"));
    root.insert("supplement_index_dir".to_string(), json!("supplements"));
    root.insert("package_store_dir".to_string(), json!("package-store"));
    root.insert(
        "fhirsmith_expansion_order".to_string(),
        json!(config.upstream_order),
    );
    if let Some(err_invalid) = plan.errors_for_invalid_codes {
        root.insert("errors_for_invalid_codes".to_string(), json!(err_invalid));
    }

    let defaults = pick_default_code_system_versions(editions_with_flags);
    if !defaults.is_empty() {
        root.insert(
            "default_code_system_versions".to_string(),
            serde_json::to_value(&defaults)
                .map_err(|e| format!("Failed serializing default_code_system_versions: {e}"))?,
        );
    }

    let mut ed_entries = Vec::with_capacity(editions_with_flags.len());
    for (ed, _, named_only) in editions_with_flags {
        let mut obj = Map::new();
        let rel = relative_to_or_full(&ed.path, &config.out_dir);
        obj.insert("path".to_string(), json!(rel.to_string_lossy()));
        obj.insert("sha256".to_string(), json!(ed.sha256));
        if let Some(ref id) = ed.id {
            obj.insert("id".to_string(), json!(id));
        }
        if let Some(ref name) = ed.name {
            obj.insert("name".to_string(), json!(name));
        }
        if *named_only {
            obj.insert("named_only".to_string(), json!(true));
        }
        if let Some(ref lookup_name) = ed.lookup_name {
            obj.insert("lookup_name".to_string(), json!(lookup_name));
        }
        ed_entries.push(Value::Object(obj));
    }
    root.insert("editions".to_string(), Value::Array(ed_entries));

    let has_r5 = plan.packages.iter().any(|p| {
        p.local_dir.is_some()
            && p.fhir_version
                .as_deref()
                .is_some_and(|v| v.starts_with("5."))
    });
    let has_r5_tho = plan
        .packages
        .iter()
        .any(|p| p.local_dir.is_some() && p.id == "hl7.terminology.r5");

    let mut r4_resources = Vec::new();
    let mut r5_resources = Vec::new();
    let mut r4_spaces = HashSet::new();
    let mut r5_spaces = HashSet::new();

    for pkg in &plan.packages {
        let Some(ref dir) = pkg.local_dir else {
            continue;
        };
        let space = if is_core_package_id(&pkg.id) {
            None
        } else {
            pkg.space.as_deref()
        };
        match pkg.fhir_version.as_deref() {
            Some(v) if v.starts_with("5.") => {
                r5_resources.push(manifest_resource_entry(
                    dir,
                    &config.out_dir,
                    space,
                    &mut r5_spaces,
                ));
            }
            Some(v) if v.starts_with("4.") || v.starts_with("3.") => {
                r4_resources.push(manifest_resource_entry(
                    dir,
                    &config.out_dir,
                    space,
                    &mut r4_spaces,
                ));
            }
            _ => {
                r4_resources.push(manifest_resource_entry(
                    dir,
                    &config.out_dir,
                    space,
                    &mut r4_spaces,
                ));
                if has_r5 && !(has_r5_tho && pkg.id == "hl7.terminology") {
                    r5_resources.push(manifest_resource_entry(
                        dir,
                        &config.out_dir,
                        space,
                        &mut r5_spaces,
                    ));
                }
            }
        }
    }

    for res in &plan.resources {
        let Some(ref path) = res.local_path else {
            continue;
        };
        let space = res.space.as_deref();
        match res.fhir_version.as_deref() {
            Some(v) if v.starts_with("5.") => {
                r5_resources.push(manifest_resource_entry(
                    path,
                    &config.out_dir,
                    space,
                    &mut r5_spaces,
                ));
            }
            Some(v) if v.starts_with("4.") || v.starts_with("3.") => {
                r4_resources.push(manifest_resource_entry(
                    path,
                    &config.out_dir,
                    space,
                    &mut r4_spaces,
                ));
            }
            _ => {
                r4_resources.push(manifest_resource_entry(
                    path,
                    &config.out_dir,
                    space,
                    &mut r4_spaces,
                ));
                if has_r5 {
                    r5_resources.push(manifest_resource_entry(
                        path,
                        &config.out_dir,
                        space,
                        &mut r5_spaces,
                    ));
                }
            }
        }
    }

    root.insert("resources".to_string(), Value::Array(r4_resources));
    if !r5_resources.is_empty() {
        root.insert("r5_resources".to_string(), Value::Array(r5_resources));
    }

    for (key, maybe_path) in [
        ("language_registry", &plan.language_registry),
        ("media_type_registry", &plan.media_type_registry),
        ("ucum_essence", &plan.ucum_essence),
    ] {
        if let Some(path) = maybe_path
            && path.is_file()
        {
            let sha = sha256_file(path)?;
            let rel = relative_to_or_full(path, &config.out_dir);
            root.insert(
                key.to_string(),
                json!({
                    "path": rel.to_string_lossy(),
                    "sha256": sha,
                }),
            );
        }
    }

    root.insert(
        "closure".to_string(),
        json!({ "enabled": plan.closure_enabled.unwrap_or(true) }),
    );
    Ok(Value::Object(root))
}
