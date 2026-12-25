//! `pack-builder registry`: build & sign `fhir-registry/2` snapshots (`registry/{snapshotSha}.json{,.sig}`)
//! and self-contained signed head envelopes (`releases/v1/registry.json`), plus the M1 equivalence gate!

use crate::compose::{load_leaf_graph_from_sqlite, read_leaf_manifest_deps};

use crate::metrics;
use pack_compose::{
    parse_semver_triple, ClockPolicy, ComposeRequest, ComposeStep, ComposerSession,
    EditionSelection, COMPOSER_REVISION,
};
use pack_trust::{
    is_lowercase_hex, sha256_hex, sign_registry_head_envelope_hybrid,
    HybridSigningKey, RegistryEditionRow, RegistryHeadPayload,
    RegistryPackageRow, RegistryPreset, RegistrySnapshot,
    RegistryVersionRow, FORMAT_PKG_LEAF,
    FORMAT_TX_EDITION, ROLE_REGISTRY_SNAPSHOT, SCHEMA_REGISTRY_HEAD,
    SCHEMA_REGISTRY_SNAPSHOT,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct RegistryBuildConfig {
    pub tx_manifest: Option<PathBuf>,
    pub catalog_root: PathBuf,
    pub base_snapshot: Option<PathBuf>,
    pub base_canonicals: Option<PathBuf>,
    pub presets_file: Option<PathBuf>,
    pub signing_key: HybridSigningKey,
    pub engine_sha: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub trust_epoch: String,
    pub minimum_host_revision: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryBuildReport {
    pub catalog_root: String,
    pub snapshot_sha: String,
    pub snapshot_path: String,
    pub snapshot_bytes: usize,
    pub head_path: String,
    pub head_bytes: usize,
    pub signer_key_id: String,
    pub engine_sha: String,
    pub channel: String,
    pub sequence: u64,
    pub packages_count: usize,
    pub versions_count: usize,
    pub ready_versions: usize,
    pub unresolvable_versions: usize,
    pub editions_count: usize,
    pub presets_count: usize,
    pub resources: metrics::ResourceUsage,
}

pub(crate) fn classify_edition_meta(system: &str, version: &str) -> (String, String, Option<u32>, Vec<String>) {
    let ver_tail = version.rsplit('/').next().unwrap_or(version);
    if system == "http://snomed.info/sct" {
        if version.contains("/xsct/") || (version.contains("900000000000207008") && version.contains("20250909")) {
            return (
                "sct-test".into(),
                format!("test-{ver_tail}"),
                None,
                vec!["snomed-test".into()],
            );
        }
        if version.contains("731000124108") {
            if ver_tail == "20250901" {
                return (
                    "sct-us".into(),
                    "731000124108".into(),
                    Some(2),
                    vec!["sct".into(), "snomed-us".into(), "sct-us-20250901".into()],
                );
            }
            let rank = if ver_tail >= "20260901" { Some(1) } else { Some(4) };
            return (
                format!("sct-us-{ver_tail}"),
                format!("731000124108-{ver_tail}"),
                rank,
                vec![format!("snomed-us-{ver_tail}")],
            );
        }
        if version.contains("900000000000207008") {
            let rank = if ver_tail >= "20260701" { Some(3) } else { Some(5) };
            let aliases = if ver_tail >= "20260701" {
                vec!["sct-intl".into(), "snomed-intl".into()]
            } else {
                vec![]
            };
            return (
                format!("sct-intl-{ver_tail}"),
                format!("900000000000207008-{ver_tail}"),
                rank,
                aliases,
            );
        }
        if version.contains("999000041000000102") || version.contains("83821000000107") {
            return (
                format!("sct-uk-{ver_tail}"),
                format!("uk-{ver_tail}"),
                Some(6),
                vec!["sct-uk".into()],
            );
        }
        if version.contains("11000146104") {
            return (
                format!("sct-nl-{ver_tail}"),
                format!("nl-{ver_tail}"),
                Some(7),
                vec!["sct-nl".into()],
            );
        }
        let ed_id = version
            .split("/sct/")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap_or("sct")
            .to_string();
        return (
            format!("sct-{ed_id}-{ver_tail}"),
            format!("{ed_id}-{ver_tail}"),
            Some(8),
            vec![],
        );
    }
    if system == "http://loinc.org" {
        if version == "2.83" {
            return (
                "loinc".into(),
                format!("loinc-{version}"),
                Some(1),
                vec!["loinc-2.83".into()],
            );
        }
        return (
            format!("loinc-{version}"),
            format!("loinc-{version}"),
            Some(2),
            vec![],
        );
    }
    if system == "http://www.nlm.nih.gov/research/umls/rxnorm" {
        return (
            "rxnorm".into(),
            format!("rxnorm-{version}"),
            Some(1),
            vec!["rxnorm-us".into()],
        );
    }
    if system == "http://hl7.org/fhir/sid/ndc" {
        return ("ndc".into(), format!("ndc-{version}"), Some(1), vec!["ndc-us".into()]);
    }
    if system == "http://id.who.int/icd/release/11/mms" {
        return ("icd11-mms".into(), format!("icd11-mms-{version}"), Some(1), vec![]);
    }
    if system == "http://id.who.int/icd/release/11/icf" {
        return ("icd11-icf".into(), format!("icd11-icf-{version}"), Some(1), vec![]);
    }
    if system == "http://id.who.int/icd/entity" {
        return ("icd11-foundation".into(), format!("icd11-foundation-{version}"), Some(1), vec![]);
    }
    if system == "http://fdasis.nlm.nih.gov" {
        return ("unii".into(), format!("unii-{version}"), Some(1), vec![]);
    }
    if system == "https://fhir-terminology.ohdsi.org" {
        return ("omop".into(), format!("omop-{version}"), Some(1), vec![]);
    }
    if system == "http://www.ama-assn.org/go/cpt" {
        return ("cpt".into(), format!("cpt-{version}"), Some(1), vec![]);
    }
    let slug = system
        .rsplit('/')
        .next()
        .unwrap_or("edition")
        .to_lowercase();
    (format!("{slug}-{ver_tail}"), format!("{slug}-{version}"), None, vec![])
}

fn default_curated_presets(available_pkg_ids: &BTreeSet<String>) -> Vec<RegistryPreset> {
    let candidates: Vec<(&str, &str, Vec<&str>, Vec<&str>, &str)> = vec![
        (
            "us-core",
            "US Core 8.0.1",
            vec!["hl7.fhir.us.core#8.0.1"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 US Core R4 Implementation Guide",
        ),
        (
            "au-core",
            "AU Core 2.0.0",
            vec!["hl7.fhir.au.core#2.0.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 Australia AU Core R4 Implementation Guide",
        ),
        (
            "ch-core",
            "CH Core 6.0.0",
            vec!["ch.fhir.ig.ch-core#6.0.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 Switzerland CH Core R4 Implementation Guide",
        ),
        (
            "de-basisprofil",
            "DE Basisprofil R4 1.5.4",
            vec!["de.basisprofil.r4#1.5.4"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 Germany Basisprofil R4",
        ),
        (
            "ips",
            "IPS 2.0.0",
            vec!["hl7.fhir.uv.ips#2.0.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 International Patient Summary (IPS)",
        ),
        (
            "sdc",
            "SDC 3.0.0",
            vec!["hl7.fhir.uv.sdc#3.0.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 Structured Data Capture (SDC)",
        ),
        (
            "mcode",
            "mCODE 4.0.0",
            vec!["hl7.fhir.us.mcode#4.0.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "Minimal Common Oncology Data Elements (mCODE)",
        ),
        (
            "us-core-mcode",
            "US Core 8.0.1 + mCODE 4.0.0",
            vec!["hl7.fhir.us.core#8.0.1", "hl7.fhir.us.mcode#4.0.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "Multi-IG scoped composition: US Core 8.0.1 + mCODE 4.0.0 (coexisting US Core 6.1.0)",
        ),
        (
            "mcode-us-core",
            "mCODE 4.0.0 + US Core 8.0.1",
            vec!["hl7.fhir.us.mcode#4.0.0", "hl7.fhir.us.core#8.0.1"],
            vec!["sct-us", "loinc", "rxnorm"],
            "Reversed root precedence multi-IG composition",
        ),
        (
            "uk-core",
            "UK Core",
            vec!["fhir.r4.ukcore.stu3.currentbuild#latest"],
            vec!["sct-us", "loinc"],
            "HL7 UK Core R4",
        ),
        (
            "davinci-pdex",
            "Da Vinci PDex 2.2.0",
            vec!["hl7.fhir.us.davinci-pdex#2.2.0"],
            vec!["sct-us", "loinc", "rxnorm"],
            "HL7 Da Vinci Payer Data Exchange (PDex)",
        ),
    ];

    let mut out = Vec::new();
    for (id, label, roots, eds, desc) in candidates {
        let all_present = roots.iter().all(|r| {
            let pkg = r.split('#').next().unwrap_or(r);
            available_pkg_ids.contains(pkg)
        });
        if all_present {
            out.push(RegistryPreset {
                id: id.into(),
                label: label.into(),
                roots: roots.into_iter().map(str::to_owned).collect(),
                release: "R4".into(),
                default_editions: eds.into_iter().map(str::to_owned).collect(),
                description: desc.into(),
            });
        }
    }
    out
}

pub fn build_signed_registry(cfg: &RegistryBuildConfig) -> Result<RegistryBuildReport, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();

    if cfg.trust_epoch != "sqz-2" {
        return Err("ABI 3 requires trust epoch sqz-2".into());
    }
    if !is_lowercase_hex(&cfg.engine_sha, 32) {
        return Err(format!("Invalid 64-hex engineSha: '{}'", cfg.engine_sha));
    }

    let mut artifacts = BTreeMap::new();
    let built = cfg
        .tx_manifest
        .as_ref()
        .map(|path| build_ambient(cfg, path))
        .transpose()
        .map_err(|e| e.to_string())?;
    let mut by_sha = std::collections::HashMap::new();
    if cfg.catalog_root.join(".build/inventory.sqlite").exists() {
        let db = crate::leaf::inventory(&cfg.catalog_root).map_err(|e| e.to_string())?;
        let mut query = db
            .prepare("SELECT metadata FROM artifact")
            .map_err(|e| e.to_string())?;
        for row in query
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
        {
            let json = row.map_err(|e| e.to_string())?;
            let desc =
                pack_trust::parse_strict_descriptor(json.as_bytes()).map_err(|e| e.to_string())?;
            let id = sha256_hex(&serde_json::to_vec(&desc).map_err(|e| e.to_string())?);
            let cas_path = cfg.catalog_root.join(".build").join(&desc.file_sha);
            artifacts.insert(id.clone(), desc.clone());
            by_sha.insert(
                id.clone(),
                crate::compose::LoadedDescriptor {
                    descriptor_sha: id,
                    desc,
                    cas_path,
                },
            );
        }
    }

    // Optional base snapshot to preserve prior/quarantined versions AND existing editions!
    let mut ambient_tx = None;
    let mut base_versions: Vec<(String, RegistryVersionRow)> = Vec::new();
    let mut base_pkg_meta: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut base_editions: Vec<RegistryEditionRow> = Vec::new();
    let mut providers = Providers::new();
    if let Some(ref base_path) = cfg.base_snapshot {
        let raw = fs::read(base_path)
            .map_err(|e| format!("read base snapshot {}: {e}", base_path.display()))?;
        let mut base: RegistrySnapshot = serde_json::from_slice(&raw)
            .map_err(|e| format!("parse base snapshot {}: {e}", base_path.display()))?;
        if base.schema != SCHEMA_REGISTRY_SNAPSHOT {
            return Err("expected fhir-registry/2 baseline".into());
        }
        let mut ui_path = base_path.with_extension("ui.json");
        if !ui_path.exists() {
            ui_path = base_path
                .parent()
                .unwrap()
                .join("../ui")
                .join(format!("{}.json", sha256_hex(&raw)));
        }
        let ui = if ui_path.exists() {
            Some(
                serde_json::from_slice(&fs::read(ui_path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        crate::ui::Ui::restore(&mut base, ui)?;
        ambient_tx = base.ambient_tx.clone();
        artifacts.extend(base.artifacts.clone());
        if let Some(path) = &cfg.base_canonicals {
            let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            let index: Canonicals = serde_json::from_slice(&bytes)
                .map_err(|e| format!("parse {}: {e}", path.display()))?;
            index.merge(&sha256_hex(&raw), &base.pkg_ids, &mut providers)?;
        }
        for p in &base.packages {
            if let Some(pid) = base.pkg_ids.get(p.id_idx as usize) {
                base_pkg_meta.insert(pid.clone(), (p.title.clone(), p.canonical.clone()));
            }
        }
        for v in base.versions {
            if let Some(pid) = base.pkg_ids.get(v.id_idx as usize) {
                base_versions.push((pid.clone(), v));
            }
        }
        base_editions = base.editions;
    }

    // Keep ambient terminology out of the selectable guide index
    let mut pkg_meta: BTreeMap<String, (String, String, BTreeSet<String>)> = BTreeMap::new();
    let mut version_map: BTreeMap<(String, String, String), RegistryVersionRow> = BTreeMap::new();
    let mut editions_map: BTreeMap<String, RegistryEditionRow> = BTreeMap::new();

    // Seed from base snapshot first (both package versions and terminology editions!)
    for ed in base_editions {
        editions_map.insert(ed.key.clone(), ed);
    }
    for (pid, v) in base_versions {
        let key = (pid.clone(), v.version.clone(), v.release.clone());
        let (title, canonical) = base_pkg_meta
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| (pid.clone(), String::new()));
        let entry = pkg_meta
            .entry(pid)
            .or_insert_with(|| (title, canonical, BTreeSet::new()));
        entry.2.insert(v.release.clone());
        version_map.insert(key, v);
    }

    // Sort descriptors deterministically by descriptor_sha
    let mut descs: Vec<_> = by_sha.values().collect();
    descs.sort_by(|a, b| a.descriptor_sha.cmp(&b.descriptor_sha));

    for loaded in descs {
        let d = &loaded.desc;
        if d.format == FORMAT_PKG_LEAF {
            if matches!(d.source_kind.as_str(), "merged-control-v1" | "ambient-tree-v1") {
                continue;
            }
            let pkg_id = d.identity[0].clone();
            collect_urls(&loaded.cas_path, &pkg_id, &mut providers)
                .map_err(|e| format!("index canonicals for {pkg_id}: {e}"))?;
            let pkg_ver = d.identity[1].clone();


            let (pkg_json_str, raw_deps, _is_examples, source_prefix) = read_leaf_manifest_deps(&loaded.cas_path)?;
            let manifest_val: Value = serde_json::from_str(&pkg_json_str)
                .map_err(|e| format!("parse manifest.package_json: {e}"))?;
            let title = manifest_val
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&pkg_id)
                .to_string();
            let canonical = manifest_val
                .get("canonical")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let spans=vec![];
            let deps: Vec<[String; 2]> = raw_deps.into_iter().map(|(k, v)| [k, v]).collect();

            let is_ci = pkg_ver == "current" || pkg_ver.contains("cibuild");
            let channel = if is_ci { "ci" } else { "stable" }.to_string();
            let build_id = if is_ci {
                Some(source_prefix)
            } else {
                None
            };

            let meta_entry = pkg_meta
                .entry(pkg_id.clone())
                .or_insert_with(|| (title.clone(), canonical.clone(), BTreeSet::new()));
            if meta_entry.0 == pkg_id && title != pkg_id {
                meta_entry.0 = title;
            }
            if meta_entry.1.is_empty() && !canonical.is_empty() {
                meta_entry.1 = canonical;
            }
            meta_entry.2.insert(d.release.clone());

            let vrow = RegistryVersionRow {
                id_idx: 0, // filled once pkg_ids dictionary is finalized
                version: pkg_ver.clone(),
                channel,
                build_id,
                release: d.release.clone(),
                status: "ok".into(),
                desc_sha: Some(loaded.descriptor_sha.clone()),
                file_sha: Some(d.file_sha.clone()),
                file_size: Some(d.bytes),
                compose_graph_spans: spans,
                deps,
                external_systems: Vec::new(),
                edition_families_mask: 0,
                published_at: Some(cfg.issued_at),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            };
            version_map.insert((pkg_id, pkg_ver, d.release.clone()), vrow);
        } else if d.format == FORMAT_TX_EDITION {
            let system = d.identity[0].clone();
            let version = d.identity[1].clone();
            let (key, edition_id, default_rank, aliases) = classify_edition_meta(&system, &version);
            let chunk_bytes=d.sqz.as_ref().ok_or("Missing SQZ")?.frame_bytes;
            editions_map.retain(|_, existing| existing.file_sha != d.file_sha);
            editions_map.insert(
                key.clone(),
                RegistryEditionRow {
                    key,
                    system,
                    version,
                    edition_id,
                    release: d.release.clone(),
                    desc_sha: loaded.descriptor_sha.clone(),
                    file_sha: d.file_sha.clone(),
                    file_size: d.bytes,
                    chunk_bytes,
                    availability: "available".into(),
                    default_rank,
                    aliases,
                },
            );
        }
    }

    // Build sorted deduplicated pkg_ids string dictionary
    let pkg_ids: Vec<String> = pkg_meta.keys().cloned().collect();
    let pkg_id_to_idx: BTreeMap<String, u32> = pkg_ids
        .iter()
        .enumerate()
        .map(|(i, s)| (s.clone(), i as u32))
        .collect();

    // Assemble sorted versions array and compute latestIdx / currentIdx per package
    let mut versions: Vec<RegistryVersionRow> = Vec::with_capacity(version_map.len());
    let mut latest_by_pkg: BTreeMap<u32, ((u64, u64, u64), u32)> = BTreeMap::new();
    let mut latest_fallback_by_pkg: BTreeMap<u32, (String, u32)> = BTreeMap::new();
    let mut current_by_pkg: BTreeMap<u32, u32> = BTreeMap::new();

    for ((pid, _ver, _rel), mut vrow) in version_map {
        let id_idx = pkg_id_to_idx[&pid];
        vrow.id_idx = id_idx;
        let v_idx = versions.len() as u32;
        if vrow.status == "ok" {
            if vrow.channel == "ci" {
                current_by_pkg.insert(id_idx, v_idx);
            } else if let Some(triple) = parse_semver_triple(&vrow.version) {
                match latest_by_pkg.get(&id_idx) {
                    Some(&(best_t, _)) if triple <= best_t => {}
                    _ => {
                        latest_by_pkg.insert(id_idx, (triple, v_idx));
                    }
                }
            } else {
                latest_fallback_by_pkg
                    .entry(id_idx)
                    .and_modify(|e| {
                        if vrow.version > e.0 {
                            *e = (vrow.version.clone(), v_idx);
                        }
                    })
                    .or_insert_with(|| (vrow.version.clone(), v_idx));
            }
        }
        versions.push(vrow);
    }

    let mut packages: Vec<RegistryPackageRow> = Vec::with_capacity(pkg_ids.len());
    for (idx, pid) in pkg_ids.iter().enumerate() {
        let id_idx = idx as u32;
        let (title, canonical, rels) = &pkg_meta[pid];
        let latest_idx = latest_by_pkg
            .get(&id_idx)
            .map(|&(_, vi)| vi)
            .or_else(|| latest_fallback_by_pkg.get(&id_idx).map(|&(_, vi)| vi));
        let current_idx = current_by_pkg.get(&id_idx).copied();
        packages.push(RegistryPackageRow {
            id_idx,
            title: title.clone(),
            canonical: canonical.clone(),
            releases: rels.iter().cloned().collect(),
            latest_idx,
            current_idx,
        });
    }

    let mut editions: Vec<RegistryEditionRow> = editions_map.into_values().collect();
    editions.sort_by(|a, b| {
        a.system
            .cmp(&b.system)
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| a.file_sha.cmp(&b.file_sha))
    });

    let available_pkg_ids: BTreeSet<String> = pkg_ids.iter().cloned().collect();
    let presets: Vec<RegistryPreset> = if let Some(ref ppath) = cfg.presets_file {
        let raw = fs::read(ppath).map_err(|e| format!("read presets {}: {e}", ppath.display()))?;
        serde_json::from_slice(&raw)
            .map_err(|e| format!("parse presets {}: {e}", ppath.display()))?
    } else {
        default_curated_presets(&available_pkg_ids)
    };

    let mut snapshot = RegistrySnapshot {
        artifacts,
        ambient_tx: None,
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 2,
        generated_at: cfg.issued_at,
        composer_revision: COMPOSER_REVISION,
        pkg_ids,
        packages,
        versions,
        editions,
        presets,
    };

    populate_version_external_systems(&mut snapshot, &by_sha, &cfg.engine_sha);

    snapshot.ambient_tx = built.or(ambient_tx);
    if let Some(tx) = &snapshot.ambient_tx {
        for leaf in &tx.leaves {
            if !snapshot
                .artifacts
                .get(&leaf.desc_sha)
                .is_some_and(|d| d.identity == leaf.identity)
            {
                return Err("ambient descriptor missing or inconsistent".into());
            }
        }
    }
    let (ready_versions, unresolvable_versions) = preflight(&mut snapshot, &cfg.engine_sha);
    let ui = crate::ui::Ui::split(&mut snapshot)?;
    let snap_bytes =
        serde_json::to_vec(&snapshot).map_err(|e| format!("serialize RegistrySnapshot: {e}"))?;
    let snapshot_sha = sha256_hex(&snap_bytes);
    let ui_dir = cfg.catalog_root.join("ui");
    fs::create_dir_all(&ui_dir).map_err(|e| e.to_string())?;
    fs::write(
        ui_dir.join(format!("{snapshot_sha}.json")),
        serde_json::to_vec(&ui).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let index = Canonicals::build(snapshot_sha.clone(), providers, &pkg_id_to_idx)?;
    let dir = cfg.catalog_root.join("canonicals");
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    fs::write(dir.join(format!("{snapshot_sha}.json")), serde_json::to_vec(&index)
        .map_err(|e| format!("serialize canonicals: {e}"))?)
        .map_err(|e| format!("write canonicals: {e}"))?;
    let snap_sig = cfg
        .signing_key
        .sign_detached(ROLE_REGISTRY_SNAPSHOT, &snap_bytes)
        .map_err(|e| format!("sign RegistrySnapshot: {e}"))?;

    let reg_dir = cfg.catalog_root.join("registry");
    let rel_dir = cfg.catalog_root.join("releases").join("v1");
    fs::create_dir_all(&reg_dir).map_err(|e| format!("mkdir {}: {e}", reg_dir.display()))?;
    fs::create_dir_all(&rel_dir).map_err(|e| format!("mkdir {}: {e}", rel_dir.display()))?;

    let snap_path = reg_dir.join(format!("{snapshot_sha}.json"));
    let snap_sig_path = reg_dir.join(format!("{snapshot_sha}.json.sig"));
    fs::write(&snap_path, &snap_bytes)
        .map_err(|e| format!("write {}: {e}", snap_path.display()))?;
    fs::write(&snap_sig_path, snap_sig)
        .map_err(|e| format!("write {}: {e}", snap_sig_path.display()))?;

    let head_payload = RegistryHeadPayload {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        channel: cfg.channel.clone(),
        sequence: cfg.sequence,
        issued_at: cfg.issued_at,
        expires_at: cfg.expires_at,
        snapshot_sha: snapshot_sha.clone(),
        engine_sha: cfg.engine_sha.clone(),
        abi: 3,
        composer_revision: COMPOSER_REVISION,
        trust_epoch: cfg.trust_epoch.clone(),
        minimum_host_revision: cfg.minimum_host_revision,
    };
    let head_bytes = sign_registry_head_envelope_hybrid(&head_payload, &cfg.signing_key)
        .map_err(|e| format!("sign RegistryHeadEnvelope: {e}"))?;
    let head_path = rel_dir.join("registry.json");
    let head_tmp = rel_dir.join(".registry.json.tmp");
    fs::write(&head_tmp, &head_bytes)
        .map_err(|e| format!("write {}: {e}", head_tmp.display()))?;
    fs::rename(&head_tmp, &head_path)
        .map_err(|e| format!("rename {}: {e}", head_path.display()))?;

    let signer_key_id = cfg.signing_key.key_id_hex();
    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

    Ok(RegistryBuildReport {
        catalog_root: cfg.catalog_root.display().to_string(),
        snapshot_sha,
        snapshot_path: snap_path.display().to_string(),
        snapshot_bytes: snap_bytes.len(),
        head_path: head_path.display().to_string(),
        head_bytes: head_bytes.len(),
        signer_key_id,
        engine_sha: cfg.engine_sha.clone(),
        channel: cfg.channel.clone(),
        sequence: cfg.sequence,
        packages_count: snapshot.packages.len(),
        versions_count: snapshot.versions.len(),
        ready_versions,
        unresolvable_versions,
        editions_count: snapshot.editions.len(),
        presets_count: snapshot.presets.len(),
        resources: usage,
    })
}

/// Precompute each package version's reachable external terminology system URIs
/// using the exact deterministic `ComposerSession` (with `editions = none`), so
/// clients know "Used by this guide" vocabularies synchronously in < 1 ms from
/// `registry.json` without composing over the network.
fn populate_version_external_systems(
    snapshot: &mut RegistrySnapshot,
    by_sha: &std::collections::HashMap<String, crate::compose::LoadedDescriptor>,
    engine_sha: &str,
) {
    let mut graph_cache: BTreeMap<String, pack_compose::LeafGraphInput> = BTreeMap::new();
    let mut cas_by_file_sha: BTreeMap<String, PathBuf> = BTreeMap::new();
    for loaded in by_sha.values() {
        if loaded.desc.format == FORMAT_PKG_LEAF {
            cas_by_file_sha
                .entry(loaded.desc.file_sha.clone())
                .or_insert_with(|| loaded.cas_path.clone());
        }
    }

    let snap_ro = snapshot.clone();
    let zero_sha = "0".repeat(64);

    for v_idx in 0..snapshot.versions.len() {
        let v = &snapshot.versions[v_idx];
        if v.status != "ok" || !v.external_systems.is_empty() {
            continue;
        }
        let Some(ref dsha) = v.desc_sha else {
            continue;
        };
        let Some(root_loaded) = by_sha.get(dsha) else {
            continue;
        };
        let Some(pid) = snapshot.pkg_ids.get(v.id_idx as usize) else {
            continue;
        };
        let req = ComposeRequest {
            roots: vec![format!("{pid}#{}", v.version)],
            release: v.release.clone(),
            editions: EditionSelection {
                mode: "none".into(),
                r#use: vec![],
            },
            language: "en".into(),
            clock: ClockPolicy::Fixed {
                epoch: 1_750_000_000,
            },
            allow_ci: v.channel == "ci",
        };
        let mut composed_out = None;
        if let Ok((mut sess, mut step)) =
            ComposerSession::begin(snap_ro.clone(), zero_sha.clone(), engine_sha.to_string(), req)
        {
            let mut ok = true;
            while step != ComposeStep::Ready {
                match step.clone() {
                    ComposeStep::NeedDescriptors(shas) => {
                        for sha in shas {
                            let Some(loaded) = by_sha.get(&sha) else {
                                ok = false;
                                break;
                            };
                            match sess.provide_descriptor(&sha, loaded.desc.clone(), String::new()) {
                                Ok(next) => step = next,
                                Err(_) => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if !ok {
                            break;
                        }
                    }
                    ComposeStep::NeedGraphs(needs) => {
                        for n in needs {
                            if !graph_cache.contains_key(&n.file_sha) {
                                let Some(cas_path) = cas_by_file_sha.get(&n.file_sha) else {
                                    ok = false;
                                    break;
                                };
                                match load_leaf_graph_from_sqlite(cas_path, false) {
                                    Ok(g) => {
                                        graph_cache.insert(n.file_sha.clone(), g);
                                    }
                                    Err(_) => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            let g = graph_cache[&n.file_sha].clone();
                            match sess.provide_graph(&n.file_sha, g) {
                                Ok(next) => step = next,
                                Err(_) => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if !ok {
                            break;
                        }
                    }
                    ComposeStep::Ready => break,
                }
            }
            if ok {
                composed_out = sess.finish().ok();
            }
        }

        let Some(out) = composed_out else {
            // Incremental CI fallback: when dependencies live in R2 (not local `by_sha`),
            // extract direct external system references from the leaf's own graph plus
            // already-precomputed `external_systems` of its non-core dependencies in `snap_ro`.
            let root_fsha = &root_loaded.desc.file_sha;
            if !graph_cache.contains_key(root_fsha) {
                if let Ok(g) = load_leaf_graph_from_sqlite(&root_loaded.cas_path, false) {
                    graph_cache.insert(root_fsha.clone(), g);
                }
            }
            let mut systems: BTreeSet<String> = BTreeSet::new();
            if let Some(g) = graph_cache.get(root_fsha) {
                let complete_cs: BTreeSet<&str> = g
                    .entries
                    .iter()
                    .filter(|e| e.kind == "CodeSystem" && e.content.as_deref() == Some("complete"))
                    .filter_map(|e| e.url.as_deref())
                    .collect();
                for ed in &g.edges {
                    if !matches!(ed.kind.as_str(), "system" | "fixed" | "pattern" | "supplement") {
                        continue;
                    }
                    let uri = ed.target.split('|').next().unwrap_or(&ed.target).trim();
                    if (uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("urn:"))
                        && !complete_cs.contains(uri)
                        && !uri.starts_with("http://hl7.org/fhir/ValueSet/")
                    {
                        systems.insert(uri.to_string());
                    }
                }
            }
            // Merge precomputed external_systems from direct non-core dependencies already in base snapshot
            for [dep_id, dep_ver] in &v.deps {
                if dep_id == "hl7.fhir.r4.core"
                    || dep_id == "hl7.terminology.r4"
                    || dep_id.starts_with("hl7.fhir.uv.extensions")
                {
                    continue;
                }
                if let Some(dep_row) = snap_ro.versions.iter().find(|r| {
                    snap_ro.pkg_ids.get(r.id_idx as usize).map(String::as_str) == Some(dep_id.as_str())
                        && r.version == *dep_ver
                }) {
                    for s in &dep_row.external_systems {
                        systems.insert(s.clone());
                    }
                }
            }
            snapshot.versions[v_idx].external_systems = systems.into_iter().collect();
            continue;
        };

        // Exclude base FHIR core slot when it is only an implicit dependency (not the requested root).
        let base_slots: BTreeSet<u32> = out
            .lock
            .slots
            .iter()
            .filter(|s| s.master && !out.lock.roots.contains(&s.slot))
            .map(|s| s.slot)
            .collect();

        // Build set of CodeSystem URLs that have a `complete` definition in the composed pack.
        let mut complete_cs_urls: BTreeSet<String> = BTreeSet::new();
        for s in &out.lock.slots {
            let Some(loaded) = by_sha.get(&s.descriptor_sha) else {
                continue;
            };
            let Some(g) = graph_cache.get(&loaded.desc.file_sha) else {
                continue;
            };
            for e in &g.entries {
                if e.kind == "CodeSystem"
                    && e.content.as_deref() == Some("complete")
                {
                    if let Some(ref u) = e.url {
                        complete_cs_urls.insert(u.clone());
                    }
                }
            }
        }

        // Collect every external terminology system URI referenced by reachable resources
        // in non-core slots (covers both unresolved gaps and `not-present` THO/core stubs).
        let mut systems: BTreeSet<String> = BTreeSet::new();
        for s in &out.lock.slots {
            if base_slots.contains(&s.slot) {
                continue;
            }
            let Some(loaded) = by_sha.get(&s.descriptor_sha) else {
                continue;
            };
            let Some(g) = graph_cache.get(&loaded.desc.file_sha) else {
                continue;
            };
            for ed in &g.edges {
                if !matches!(ed.kind.as_str(), "system" | "fixed" | "pattern" | "supplement") {
                    continue;
                }
                let uri = ed.target.split('|').next().unwrap_or(&ed.target).trim();
                if (uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("urn:"))
                    && !complete_cs_urls.contains(uri)
                {
                    systems.insert(uri.to_string());
                }
            }
        }
        snapshot.versions[v_idx].external_systems = systems.into_iter().collect();
    }
}

// Provider identity must survive insertions into the sorted package dictionary.
type Providers = BTreeMap<String, BTreeSet<String>>;

#[derive(serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Canonicals {
    snapshot_sha: String,
    urls: Vec<String>,
    lists: Vec<Vec<u32>>,
    map: Vec<u32>,
}

impl Canonicals {
    fn merge(self, sha: &str, ids: &[String], out: &mut Providers) -> Result<(), String> {
        if self.snapshot_sha != sha || self.urls.len() != self.map.len() {
            return Err("base canonical index does not match base snapshot or map length".into());
        }
        for (url, list) in self.urls.into_iter().zip(self.map) {
            let providers = out.entry(url).or_default();
            for &id in self.lists.get(list as usize).ok_or("invalid provider list")? {
                providers.insert(ids.get(id as usize).ok_or("invalid provider id")?.clone());
            }
        }
        Ok(())
    }

    fn build(snapshot_sha: String, entries: Providers, ids: &BTreeMap<String, u32>) -> Result<Self, String> {
        let mut out = Self { snapshot_sha, urls: vec![], lists: vec![], map: vec![] };
        let mut intern = BTreeMap::new();
        for (url, providers) in entries {
            let list = providers.iter().map(|p| ids.get(p).copied().ok_or("unknown provider"))
                .collect::<Result<Vec<_>, _>>()?;
            let idx = *intern.entry(list.clone()).or_insert_with(|| {
                out.lists.push(list);
                (out.lists.len() - 1) as u32
            });
            out.urls.push(url);
            out.map.push(idx);
        }
        Ok(out)
    }
}

fn collect_urls(path: &Path, id: &str, out: &mut Providers) -> rusqlite::Result<()> {
    let db = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare("SELECT url FROM entry WHERE kind IN ('StructureDefinition','ValueSet') AND url <> ''")?;
    for url in stmt.query_map([], |r| r.get::<_, String>(0))? {
        out.entry(url?).or_default().insert(id.to_owned());
    }
    Ok(())
}

fn preflight(snapshot: &mut RegistrySnapshot, engine_sha: &str) -> (usize, usize) {
    let mut ready = 0;
    let mut failed = 0;
    let frozen = snapshot.clone();
    for v in &mut snapshot.versions {
        v.ready = None;
        v.unresolvable_reason = None;
        if !matches!(v.release.as_str(), "R4" | "R4B" | "R5") || v.status != "ok" {
            continue;
        }
        let request = ComposeRequest {
            roots: vec![format!("{}#{}", frozen.pkg_ids[v.id_idx as usize], v.version)],
            release: v.release.clone(),
            editions: EditionSelection { mode: "none".into(), r#use: vec![] },
            language: "en".into(),
            clock: ClockPolicy::Fixed { epoch: frozen.generated_at },
            allow_ci: false,
        };
        // The snapshot digest isn't available until these annotations are serialized.
        match ComposerSession::begin(frozen.clone(), "0".repeat(64), engine_sha.into(), request) {
            Ok(_) => {
                v.ready = Some(true);
                ready += 1;
            }
            Err(err) => {
                v.ready = Some(false);
                v.unresolvable_reason = Some(err.to_string());
                failed += 1;
            }
        }
    }
    (ready, failed)
}

#[test]
fn canonical_merge_remaps_ordinals_and_interns_lists() {
    let base = Canonicals {
        snapshot_sha: "old".into(),
        urls: vec!["v".into(), "u".into()],
        lists: vec![vec![0]],
        map: vec![0, 0],
    };
    let mut entries = Providers::new();
    base.merge("old", &["b".into()], &mut entries).unwrap();
    let ids = BTreeMap::from([("a".into(), 0), ("b".into(), 1)]);
    let index = Canonicals::build("next".into(), entries, &ids).unwrap();
    assert_eq!(index.urls, ["u", "v"]);
    assert_eq!(index.lists, [vec![1]]);
    assert_eq!(index.map, [0, 0]);
    assert!(index.merge("wrong", &[], &mut Providers::new()).is_err());
}

// Package only terminology. In particular, the support package's R5 dependencies
// do not participate in the guide dependency graph.
fn build_ambient(
    cfg: &RegistryBuildConfig,
    path: &Path,
) -> Result<pack_trust::AmbientTx, Box<dyn std::error::Error>> {
    use pack_trust::{AmbientLeaf, AmbientTx};
    let root = path.parent().ok_or("missing staging directory")?;
    let manifest: Value = serde_json::from_slice(&fs::read(path)?)?;
    let mut result = AmbientTx {
        default_code_system_versions: serde_json::from_value(
            manifest["default_code_system_versions"].clone(),
        )?,
        leaves: vec![],
    };
    let mut sources = Vec::new();
    let mut state = Vec::new();
    for r in manifest["resources"]
        .as_array()
        .ok_or("invalid resources")?
    {
        if let Some(name) = r
            .as_str()
            .and_then(|s| s.strip_prefix("data/state/CodeSystem-"))
        {
            if name.contains('/') {
                return Err("invalid state file".into());
            }
            state.push(root.join(format!("state/CodeSystem-{name}")));
        } else if matches!(r["space"].as_str(), Some("tx" | "dicom" | "ihe")) {
            let name = Path::new(r["source"].as_str().ok_or("missing source")?)
                .file_name()
                .ok_or("invalid package")?;
            let dir = root.join(name).join("package");
            let meta: Value = serde_json::from_slice(&fs::read(dir.join("package.json"))?)?;
            let files = fs::read_dir(dir)?
                .map(|f| f.map(|e| e.path()))
                .collect::<Result<Vec<_>, _>>()?;
            sources.push((meta, files));
        }
    }
    if !state.is_empty() {
        sources.push((
            serde_json::json!({"name":"fhir.tx.state","version":"1.0.0"}),
            state,
        ));
    }
    for (meta, files) in sources {
        let pkg_name = meta["name"].as_str().ok_or("missing ambient name")?;
        let pkg_ver = meta["version"].as_str().ok_or("missing ambient version")?;
        let existing = if cfg.catalog_root.join(".build/inventory.sqlite").exists() {
            let db = crate::leaf::inventory(&cfg.catalog_root)?;
            let row: Option<String> = db
                .query_row(
                    "SELECT metadata FROM artifact WHERE format=?1 AND id=?2 AND version=?3",
                    rusqlite::params![FORMAT_PKG_LEAF, pkg_name, pkg_ver],
                    |r| r.get(0),
                )
                .ok();
            row.and_then(|json| {
                let desc = pack_trust::parse_strict_descriptor(json.as_bytes()).ok()?;
                if desc.source_kind == "ambient-tree-v1" {
                    return None;
                }
                let cas_path = cfg.catalog_root.join(".build").join(&desc.file_sha);
                cas_path.exists().then_some((
                    sha256_hex(&serde_json::to_vec(&desc).ok()?),
                    desc.identity,
                    cas_path,
                ))
            })
        } else {
            None
        };
        let (descriptor_sha, identity, cas_path) = if let Some(hit) = existing {
            hit
        } else {
            let tmp = cfg
                .catalog_root
                .join(format!(".ambient-{}", std::process::id()));
            fs::create_dir(&tmp)?;
            let build = || -> Result<_, Box<dyn std::error::Error>> {
                let dir = tmp.join("package");
                fs::create_dir(&dir)?;
                fs::write(
                    dir.join("package.json"),
                    serde_json::to_vec(&serde_json::json!({
                        "name": meta["name"],"version":meta["version"],"type":"fhir.tx.ambient",
                        "dependencies":{},"fhirVersions":["4.0.1"]
                    }))?,
                )?;
                for file in files {
                    if !file.extension().is_some_and(|e| e == "json") {
                        continue;
                    }
                    let bytes = fs::read(&file)?;
                    let res: Value = serde_json::from_slice(&bytes)?;
                    if matches!(
                        res["resourceType"].as_str(),
                        Some("CodeSystem" | "ValueSet")
                    ) {
                        fs::write(dir.join(file.file_name().unwrap()), bytes)?;
                    }
                }
                Ok(crate::leaf::build_package_leaf(&tmp,&cfg.catalog_root,Some("R4"),"byo-restricted")?)
            };
            let report = build();
            fs::remove_dir_all(&tmp)?;
            let report = report?;
            (report.descriptor_sha, report.identity, PathBuf::from(report.cas_path))
        };
        let db = rusqlite::Connection::open_with_flags(
            cas_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let entries = db
            .prepare(
                "SELECT rid,kind,url,version,content FROM entry WHERE kind IN ('CodeSystem','ValueSet') AND url IS NOT NULL ORDER BY rid",
            )?
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if entries.is_empty() {
            return Err("empty ambient package".into());
        }
        result.leaves.push(AmbientLeaf {
            desc_sha: descriptor_sha,
            identity,
            entries,
        });
    }
    Ok(result)
}
