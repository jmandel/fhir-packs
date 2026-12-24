//! `pack-builder registry`: build & sign `fhir-registry/1` snapshots (`registry/{snapshotSha}.json{,.sig}`)
//! and self-contained signed head envelopes (`releases/v1/registry.json`), plus the M1 equivalence gate!

use crate::compose::{load_cas_descriptors_from, load_leaf_graph_from_sqlite, read_leaf_manifest_deps};
use crate::leaf::compute_compose_graph_spans;
use crate::metrics;
use pack_compose::{
    parse_semver_triple, ClockPolicy, ComposeRequest, ComposeStep, ComposerSession,
    EditionSelection, COMPOSER_REVISION,
};
use pack_trust::{
    is_lowercase_hex, parse_strict_lock, sha256_hex, sign_registry_head_envelope_hybrid,
    verify_descriptor_bytes, verify_registry_head_bytes, verify_registry_snapshot_bytes,
    HybridSigningKey, PackLock, RegistryEditionRow, RegistryHeadPayload,
    RegistryHeadVerifyOptions, RegistryPackageRow, RegistryPreset, RegistrySnapshot,
    RegistryVersionRow, TrustStore, VerifyOptions, DEFAULT_CHUNK_BYTES, FORMAT_PKG_LEAF,
    FORMAT_TX_EDITION, LEAF_CHUNK_BYTES, ROLE_REGISTRY_SNAPSHOT, SCHEMA_REGISTRY_HEAD,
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
    pub catalog_root: PathBuf,
    pub cas_dir: PathBuf,
    pub descriptors_dir: PathBuf,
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

    if !is_lowercase_hex(&cfg.engine_sha, 32) {
        return Err(format!("Invalid 64-hex engineSha: '{}'", cfg.engine_sha));
    }

    let (by_sha, _by_coord) = load_cas_descriptors_from(&cfg.cas_dir, &cfg.descriptors_dir)?;

    // Optional base snapshot to preserve prior/quarantined versions AND existing editions!
    let mut base_versions: Vec<(String, RegistryVersionRow)> = Vec::new();
    let mut base_pkg_meta: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut base_editions: Vec<RegistryEditionRow> = Vec::new();
    let mut providers = Providers::new();
    if let Some(ref base_path) = cfg.base_snapshot {
        let raw = fs::read(base_path)
            .map_err(|e| format!("read base snapshot {}: {e}", base_path.display()))?;
        let base: RegistrySnapshot = serde_json::from_slice(&raw)
            .map_err(|e| format!("parse base snapshot {}: {e}", base_path.display()))?;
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

    // Collect full package leaves (exclude compact derivatives from primary registry index)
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
            if d.source_kind == "compact-subset-v1" || d.source_kind == "merged-control-v1" {
                continue;
            }
            let pkg_id = d.identity[0].clone();
            collect_urls(&loaded.cas_path, &pkg_id, &mut providers)
                .map_err(|e| format!("index canonicals for {pkg_id}: {e}"))?;
            let pkg_ver = d.identity[1].clone();
            let chunk_bytes = d
                .merkle
                .as_ref()
                .map(|m| m.chunk_bytes)
                .unwrap_or(LEAF_CHUNK_BYTES);

            let (pkg_json_str, raw_deps, _is_examples) = read_leaf_manifest_deps(&loaded.cas_path)?;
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
            let spans = compute_compose_graph_spans(&loaded.cas_path, chunk_bytes)?;
            let deps: Vec<[String; 2]> = raw_deps.into_iter().map(|(k, v)| [k, v]).collect();

            let is_ci = pkg_ver == "current" || pkg_ver.contains("cibuild");
            let channel = if is_ci { "ci" } else { "stable" }.to_string();
            let build_id = if is_ci {
                Some(d.source_sha[..16].to_string())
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
            let chunk_bytes = d
                .merkle
                .as_ref()
                .map(|m| m.chunk_bytes)
                .unwrap_or(DEFAULT_CHUNK_BYTES);
            editions_map.retain(|_, existing| existing.file_sha != d.file_sha);
            editions_map.insert(
                key.clone(),
                RegistryEditionRow {
                    compact: None,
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
    for row in &mut editions {
        let dir = cfg.catalog_root.join("compact").join(&row.file_sha);
        if !dir.join("descriptor.json").is_file() {
            continue;
        }
        let raw = fs::read(dir.join("descriptor.json")).map_err(|e| e.to_string())?;
        let sig = fs::read(dir.join("descriptor.json.sig")).map_err(|e| e.to_string())?;
        let store: TrustStore = serde_json::from_slice(
            &fs::read(cfg.catalog_root.join("releases/v1/trust.json"))
                .map_err(|e| format!("compact signer trust: {e}"))?,
        )
        .map_err(|e| e.to_string())?;
        let d = pack_trust::verify::verify_compact(&raw, &sig, &store, cfg.issued_at)
            .map_err(|e| e.to_string())?;
        if d.source_file_sha != row.file_sha
            || d.edition_id != row.edition_id
            || d.system != row.system
            || d.version != row.version
        {
            return Err(format!("compact source mismatch for {}", row.key));
        }
        for sha in std::iter::once(&d.compact.codes_sha).chain(d.compact.displays_sha.iter()) {
            if !is_lowercase_hex(sha, 32)
                || sha256_hex(&fs::read(dir.join(sha)).map_err(|e| e.to_string())?) != *sha
            {
                return Err(format!("bad compact digest for {}", row.key));
            }
        }
        row.compact = Some(d.compact);
    }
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
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 1,
        generated_at: cfg.issued_at,
        composer_revision: COMPOSER_REVISION,
        pkg_ids,
        packages,
        versions,
        editions,
        presets,
    };

    populate_version_external_systems(&mut snapshot, &by_sha, &cfg.engine_sha);

    let (ready_versions, unresolvable_versions) = preflight(&mut snapshot, &cfg.engine_sha);
    let snap_bytes =
        serde_json::to_vec(&snapshot).map_err(|e| format!("serialize RegistrySnapshot: {e}"))?;
    let snapshot_sha = sha256_hex(&snap_bytes);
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
        abi: 2,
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
            let sel: BTreeSet<u32> = s.selected_rids.iter().copied().collect();
            for e in &g.entries {
                if sel.contains(&e.rid)
                    && e.kind == "CodeSystem"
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
            let sel: BTreeSet<u32> = s.selected_rids.iter().copied().collect();
            for ed in &g.edges {
                if !sel.contains(&ed.rid) {
                    continue;
                }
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

// --- M1 Equivalence Gate & Warm Compose CPU Benchmark ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EquivalenceCaseResult {
    pub case_id: String,
    pub roots: Vec<String>,
    pub sql_vs_compose_graph_byte_identical: bool,
    pub golden_packages_match: bool,
    pub golden_selected_rids_match: bool,
    pub golden_routes_match: bool,
    pub golden_supplements_match: bool,
    pub golden_gaps_match: bool,
    pub new_lock_sha: String,
    pub package_slots: usize,
    pub selected_rids: usize,
    pub routes_count: usize,
    pub scoped_overrides: usize,
    pub supplements_count: usize,
    pub gaps_count: usize,
    pub warm_compose_p50_ms: f64,
    pub warm_compose_p95_ms: f64,
    pub warm_compose_max_ms: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct M1EquivalenceReport {
    pub ok: bool,
    pub catalog_root: String,
    pub golden_locks_dir: String,
    pub snapshot_sha: String,
    pub cases: Vec<EquivalenceCaseResult>,
    pub overall_warm_p95_ms: f64,
}

fn canonicalize_lock_semantics(
    lock: &PackLock,
    slot_to_coord: &BTreeMap<u32, (String, String)>,
) -> (
    Vec<(String, String)>,
    BTreeMap<(String, String), Vec<u32>>,
    BTreeSet<(Option<(String, String)>, String, String, Option<String>, Option<(String, String)>, u32)>,
    BTreeSet<((String, String), u32, (String, String), u32)>,
    BTreeSet<((String, String), u32, String, String, String)>,
) {
    let mut pkg_slots = Vec::new();
    let mut sel_map = BTreeMap::new();
    for s in &lock.slots {
        if let Some(coord) = slot_to_coord.get(&s.slot) {
            pkg_slots.push(coord.clone());
            sel_map.insert(coord.clone(), s.selected_rids.clone());
        }
    }
    let routes: BTreeSet<_> = lock
        .routes
        .iter()
        .map(|r| {
            let scope_coord = if r.scope == 0 {
                None
            } else {
                slot_to_coord.get(&r.scope).cloned()
            };
            let target_coord = if r.slot == 0 {
                None
            } else {
                slot_to_coord.get(&r.slot).cloned()
            };
            (
                scope_coord,
                r.kind.clone(),
                r.url.clone(),
                r.version.clone(),
                target_coord,
                r.rid,
            )
        })
        .collect();
    let supplements: BTreeSet<_> = lock
        .supplements
        .iter()
        .map(|s| {
            (
                slot_to_coord[&s.base_slot].clone(),
                s.base_rid,
                slot_to_coord[&s.layer_slot].clone(),
                s.layer_rid,
            )
        })
        .collect();
    let gaps: BTreeSet<_> = lock
        .gaps
        .iter()
        .map(|g| {
            (
                slot_to_coord[&g.scope].clone(),
                g.rid,
                g.path.clone(),
                g.target.clone(),
                g.reason.clone(),
            )
        })
        .collect();
    (pkg_slots, sel_map, routes, supplements, gaps)
}

fn map_lock_pkg_slots(
    lock: &PackLock,
    descriptors_dir: &Path,
) -> Result<BTreeMap<u32, (String, String)>, String> {
    let mut out = BTreeMap::new();
    for s in &lock.slots {
        let p = descriptors_dir.join(format!("{}.json", s.descriptor_sha));
        let bytes = fs::read(&p).map_err(|e| format!("read descriptor {}: {e}", p.display()))?;
        let d = pack_trust::parse_strict_descriptor(&bytes)
            .map_err(|e| format!("parse {}: {e}", p.display()))?;
        if d.format == FORMAT_PKG_LEAF {
            let [id, ver] = d.identity;
            out.insert(s.slot, (id, ver));
        }
    }
    Ok(out)
}

/// Run the full M1 equivalence gate + warm composition CPU p95 benchmark.
pub fn run_m1_equivalence_gate(
    catalog_root: &Path,
    golden_locks_dir: &Path,
    golden_descriptors_dir: &Path,
    bench_iters: usize,
) -> Result<M1EquivalenceReport, String> {
    let trust_bytes = fs::read(catalog_root.join("releases/v1/trust.json"))
        .map_err(|e| format!("read trust.json: {e}"))?;
    let trust_store: TrustStore = serde_json::from_slice(&trust_bytes)
        .map_err(|e| format!("parse trust.json: {e}"))?;

    // 1. Verify signed registry head + snapshot via pack-trust!
    let head_bytes = fs::read(catalog_root.join("releases/v1/registry.json"))
        .map_err(|e| format!("read releases/v1/registry.json: {e}"))?;
    let head = verify_registry_head_bytes(
        &head_bytes,
        &trust_store,
        &RegistryHeadVerifyOptions {
            expected_channel: None,
            min_sequence: Some(1),
            now_epoch: None,
            check_engine_sha: true,
        },
    )
    .map_err(|e| format!("verify registry head failed: {e}"))?;

    let snap_path = catalog_root
        .join("registry")
        .join(format!("{}.json", head.snapshot_sha));
    let snap_sig_path = catalog_root
        .join("registry")
        .join(format!("{}.json.sig", head.snapshot_sha));
    let snap_bytes = fs::read(&snap_path).map_err(|e| format!("read snapshot: {e}"))?;
    let snap_sig = fs::read(&snap_sig_path).map_err(|e| format!("read snapshot sig: {e}"))?;
    let snapshot =
        verify_registry_snapshot_bytes(&snap_bytes, &snap_sig, &head.snapshot_sha, &trust_store)
            .map_err(|e| format!("verify registry snapshot failed: {e}"))?;

    let cas_dir = catalog_root.join("cas");
    let descriptors_dir = catalog_root.join("descriptors");

    // Pre-verify descriptors & preload raw compose_graph parts in memory to measure warm CPU p95!
    let mut verified_descs: BTreeMap<String, (pack_trust::LeafDescriptor, String)> = BTreeMap::new();
    let mut raw_cg_parts_cache: BTreeMap<String, Vec<(u32, Vec<u8>)>> = BTreeMap::new();
    let mut sql_graph_cache: BTreeMap<String, pack_compose::LeafGraphInput> = BTreeMap::new();

    for v in &snapshot.versions {
        if v.status != "ok" {
            continue;
        }
        let dsha = v.desc_sha.as_ref().unwrap();
        let fsha = v.file_sha.as_ref().unwrap();
        let dp = descriptors_dir.join(format!("{dsha}.json"));
        let sp = descriptors_dir.join(format!("{dsha}.json.sig"));
        let (desc, _, signer_kid) = verify_descriptor_bytes(
            &fs::read(&dp).map_err(|e| format!("read {}: {e}", dp.display()))?,
            &fs::read(&sp).map_err(|e| format!("read {}: {e}", sp.display()))?,
            Some(dsha),
            None,
            &trust_store,
            VerifyOptions {
                now_epoch: None,
                check_engine_sha: true,
            },
        )
        .map_err(|e| format!("verify desc {dsha}: {e}"))?;
        verified_descs.insert(dsha.clone(), (desc, signer_kid));

        let cas_path = cas_dir.join("sha256").join(&fsha[..2]).join(fsha);
        let db = rusqlite::Connection::open_with_flags(
            &cas_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open {}: {e}", cas_path.display()))?;
        let mut parts = Vec::new();
        {
            let mut stmt = db
                .prepare("SELECT part, raw_deflate FROM compose_graph ORDER BY part")
                .map_err(|e| format!("prepare compose_graph: {e}"))?;
            let mut rows = stmt.query([]).map_err(|e| format!("query compose_graph: {e}"))?;
            while let Some(r) = rows.next().map_err(|e| format!("next: {e}"))? {
                parts.push((r.get::<_, i64>(0).unwrap() as u32, r.get::<_, Vec<u8>>(1).unwrap()));
            }
        }
        raw_cg_parts_cache.insert(fsha.clone(), parts);
        let sql_g = load_leaf_graph_from_sqlite(&cas_path, false)?;
        sql_graph_cache.insert(fsha.clone(), sql_g);
    }
    for e in &snapshot.editions {
        let dsha = &e.desc_sha;
        let dp = descriptors_dir.join(format!("{dsha}.json"));
        let sp = descriptors_dir.join(format!("{dsha}.json.sig"));
        let (desc, _, signer_kid) = verify_descriptor_bytes(
            &fs::read(&dp).map_err(|e| format!("read {}: {e}", dp.display()))?,
            &fs::read(&sp).map_err(|e| format!("read {}: {e}", sp.display()))?,
            Some(dsha),
            None,
            &trust_store,
            VerifyOptions {
                now_epoch: None,
                check_engine_sha: true,
            },
        )
        .map_err(|e| format!("verify edition desc {dsha}: {e}"))?;
        verified_descs.insert(dsha.clone(), (desc, signer_kid));
    }

    let test_cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("us-core-8.0.1", "us-core-8.0.1", vec!["hl7.fhir.us.core#8.0.1"]),
        ("au-core-2.0.0", "au-core-2.0.0", vec!["hl7.fhir.au.core#2.0.0"]),
        ("ch-core-6.0.0", "ch-core-6.0.0", vec!["ch.fhir.ig.ch-core#6.0.0"]),
        ("de-basisprofil-1.5.4", "de-basisprofil-1.5.4", vec!["de.basisprofil.r4#1.5.4"]),
        ("ips-2.0.0", "ips-2.0.0", vec!["hl7.fhir.uv.ips#2.0.0"]),
        ("sdc-3.0.0", "sdc-3.0.0", vec!["hl7.fhir.uv.sdc#3.0.0"]),
        ("mcode-4.0.0", "mcode-4.0.0", vec!["hl7.fhir.us.mcode#4.0.0"]),
        (
            "us-core+mcode",
            "us-core+mcode",
            vec!["hl7.fhir.us.core#8.0.1", "hl7.fhir.us.mcode#4.0.0"],
        ),
        (
            "mcode+us-core",
            "mcode+us-core",
            vec!["hl7.fhir.us.mcode#4.0.0", "hl7.fhir.us.core#8.0.1"],
        ),
    ];

    let mut all_ok = true;
    let mut results = Vec::new();
    let mut all_timings_ms: Vec<f64> = Vec::new();

    for (case_id, golden_subdir, roots) in test_cases {
        let req = ComposeRequest {
            roots: roots.iter().map(|s| (*s).to_string()).collect(),
            release: "R4".into(),
            editions: EditionSelection {
                mode: "explicit".into(),
                r#use: vec!["sct-us".into(), "loinc".into(), "rxnorm".into()],
            },
            language: "en".into(),
            clock: ClockPolicy::Fixed { epoch: 1_750_000_000 },
            allow_ci: false,
        };

        // Run compose via compose_graph (and time warm decode + resolve + serialize!)
        let run_once = |use_cg: bool| -> Result<pack_compose::ComposeOutput, String> {
            let (mut sess, mut step) = ComposerSession::begin(
                snapshot.clone(),
                head.snapshot_sha.clone(),
                head.engine_sha.clone(),
                req.clone(),
            )
            .map_err(|e| format!("begin {case_id}: {e}"))?;
            while step != ComposeStep::Ready {
                match step.clone() {
                    ComposeStep::NeedDescriptors(shas) => {
                        for sha in shas {
                            let (d, kid) = verified_descs[&sha].clone();
                            step = sess
                                .provide_descriptor(&sha, d, kid)
                                .map_err(|e| format!("provide_descriptor {case_id}: {e}"))?;
                        }
                    }
                    ComposeStep::NeedGraphs(needs) => {
                        for n in needs {
                            let g = if use_cg {
                                let parts = &raw_cg_parts_cache[&n.file_sha];
                                let slices: Vec<(u32, &[u8])> = parts
                                    .iter()
                                    .map(|(p, b)| (*p, b.as_slice()))
                                    .collect();
                                pack_compose::decode_compose_graph_parts(&slices)
                                    .map_err(|e| format!("decode_cg: {e}"))?
                            } else {
                                sql_graph_cache[&n.file_sha].clone()
                            };
                            step = sess
                                .provide_graph(&n.file_sha, g)
                                .map_err(|e| format!("provide_graph {case_id}: {e}"))?;
                        }
                    }
                    ComposeStep::Ready => break,
                }
            }
            sess.finish().map_err(|e| format!("finish {case_id}: {e}"))
        };

        let out_cg = run_once(true)?;
        let out_sql = run_once(false)?;
        let byte_identical = out_cg.lock_json == out_sql.lock_json && out_cg.lock_sha == out_sql.lock_sha;

        // Warm CPU timing benchmark (includes verified compose_graph inflate+parse, resolution, and lock serialization)
        let mut times = Vec::with_capacity(bench_iters.max(1));
        for _ in 0..bench_iters.max(1) {
            let t0 = Instant::now();
            let o = run_once(true)?;
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            debug_assert_eq!(o.lock_sha, out_cg.lock_sha);
            times.push(dt);
            all_timings_ms.push(dt);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = (times[times.len() / 2] * 100.0).round() / 100.0;
        let p95 = (times[((times.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(times.len() - 1)] * 100.0).round() / 100.0;
        let max_ms = (times[times.len() - 1] * 100.0).round() / 100.0;

        // Compare against pre-M1 golden lock!
        let golden_lock_path = golden_locks_dir.join(golden_subdir).join("pack.lock");
        let golden_lock = parse_strict_lock(
            &fs::read(&golden_lock_path)
                .map_err(|e| format!("read golden {}: {e}", golden_lock_path.display()))?,
        )
        .map_err(|e| format!("parse golden {}: {e}", golden_lock_path.display()))?;

        let new_slot_map = map_lock_pkg_slots(&out_cg.lock, &descriptors_dir)?;
        let gold_slot_map = map_lock_pkg_slots(&golden_lock, golden_descriptors_dir)?;

        let (new_pkgs, new_sel, new_routes, new_supps, new_gaps) =
            canonicalize_lock_semantics(&out_cg.lock, &new_slot_map);
        let (gold_pkgs, gold_sel, gold_routes, gold_supps, gold_gaps) =
            canonicalize_lock_semantics(&golden_lock, &gold_slot_map);

        let pkgs_ok = new_pkgs == gold_pkgs;
        let sel_ok = new_sel == gold_sel;
        let routes_ok = new_routes == gold_routes;
        let supps_ok = new_supps == gold_supps;
        let gaps_ok = new_gaps == gold_gaps;

        if !(byte_identical && pkgs_ok && sel_ok && routes_ok && supps_ok && gaps_ok) {
            all_ok = false;
        }

        let sel_count: usize = out_cg.lock.slots.iter().map(|s| s.selected_rids.len()).sum();
        results.push(EquivalenceCaseResult {
            case_id: case_id.to_string(),
            roots: roots.into_iter().map(str::to_owned).collect(),
            sql_vs_compose_graph_byte_identical: byte_identical,
            golden_packages_match: pkgs_ok,
            golden_selected_rids_match: sel_ok,
            golden_routes_match: routes_ok,
            golden_supplements_match: supps_ok,
            golden_gaps_match: gaps_ok,
            new_lock_sha: out_cg.lock_sha,
            package_slots: new_pkgs.len(),
            selected_rids: sel_count,
            routes_count: out_cg.lock.routes.len(),
            scoped_overrides: out_cg.scoped_override_routes,
            supplements_count: out_cg.lock.supplements.len(),
            gaps_count: out_cg.lock.gaps.len(),
            warm_compose_p50_ms: p50,
            warm_compose_p95_ms: p95,
            warm_compose_max_ms: max_ms,
        });
    }

    all_timings_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let overall_p95 = if all_timings_ms.is_empty() {
        0.0
    } else {
        let idx = ((all_timings_ms.len() as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(all_timings_ms.len() - 1);
        (all_timings_ms[idx] * 100.0).round() / 100.0
    };

    Ok(M1EquivalenceReport {
        ok: all_ok,
        catalog_root: catalog_root.display().to_string(),
        golden_locks_dir: golden_locks_dir.display().to_string(),
        snapshot_sha: head.snapshot_sha,
        cases: results,
        overall_warm_p95_ms: overall_p95,
    })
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
