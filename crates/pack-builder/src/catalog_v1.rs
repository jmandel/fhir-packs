//! Phase 1 Signed 7-IG Showcase Catalog generator (`catalog-v1/`) and fast `re-sign-engine` tool.
//!
//! Produces the exact GCS-ready layout from `DEMO-FEATURE-PLAN.md` §7:
//! - `cas/sha256/<aa>/<fileSha>`
//! - `descriptors/<descriptorSha>.json{,.sig}`
//! - `merkle/<fileSha>.b3tree`
//! - `locks/by-sha/<lockSha>/pack.lock{,.sig}`
//! - `locks/<name>/pack.lock{,.sig}`
//! - `releases/v1/catalog.json`
//! - `releases/v1/trust.json`

use crate::compose::{compose_pack_cached, ComposeConfig, LeafGraphCache};
use crate::leaf::{
    build_compact_derivative_leaf, parse_signing_key,
};
use crate::metrics;
use pack_trust::{
    hex_encode, is_lowercase_hex, parse_strict_lock, sha256_hex, TrustStore, TrustedComposer,
    TrustedLeafSigner, FORMAT_PKG_LEAF, FORMAT_TX_EDITION, ROLE_LOCK, SCHEMA_TRUST_STORE,
    SIG_ALG_HYBRID,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const SHOWCASE_GUIDES: [(&str, &str, &str, &str); 7] = [
    ("us-core-8.0.1", "hl7.fhir.us.core#8.0.1", "US", "US Core 8.0.1"),
    ("au-core-2.0.0", "hl7.fhir.au.core#2.0.0", "AU", "AU Core 2.0.0"),
    ("ch-core-6.0.0", "ch.fhir.ig.ch-core#6.0.0", "CH", "CH Core 6.0.0"),
    ("de-basisprofil-1.5.4", "de.basisprofil.r4#1.5.4", "DE", "DE Basisprofil R4 1.5.4"),
    ("ips-2.0.0", "hl7.fhir.uv.ips#2.0.0", "IPS", "IPS 2.0.0"),
    ("sdc-3.0.0", "hl7.fhir.uv.sdc#3.0.0", "SDC", "SDC 3.0.0"),
    ("mcode-4.0.0", "hl7.fhir.us.mcode#4.0.0", "mCODE", "mCODE 4.0.0"),
];

const HEAVY_AGGREGATORS: [&str; 3] = [
    "us.nlm.vsac#0.24.0",
    "us.nlm.vsac#0.11.0",
    "us.cdc.phinvads#0.12.0",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogGuideEntry {
    pub slug: String,
    pub spec: String,
    pub country: String,
    pub title: String,
    pub preset_lock_sha: String,
    pub preset_lock_path: String,
    pub compact_lock_sha: String,
    pub compact_lock_path: String,
    pub full_leaf_union_bytes: u64,
    pub compact_leaf_union_bytes: u64,
    pub selected_rids: usize,
    pub routes_count: usize,
    pub gaps_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEditionEntry {
    pub id: String,
    pub system: String,
    pub version: String,
    pub descriptor_sha: String,
    pub file_sha: String,
    pub bytes: u64,
    pub merkle_root: Option<String>,
    pub b3tree_path: String,
    pub b3tree_bytes: u64,
    pub rights: String,
    pub default_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogLockEntry {
    pub name: String,
    pub roots: Vec<String>,
    pub compact: bool,
    pub lock_sha: String,
    pub lock_path: String,
    pub mirror_path: Option<String>,
    pub lock_bytes: usize,
    pub package_slots: usize,
    pub edition_slots: usize,
    pub selected_rids: usize,
    pub routes_count: usize,
    pub scoped_override_routes: usize,
    pub gaps_count: usize,
    pub leaf_union_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactDerivativeSummary {
    pub spec: String,
    pub full_descriptor_sha: String,
    pub full_file_sha: String,
    pub full_bytes: u64,
    pub compact_descriptor_sha: String,
    pub compact_file_sha: String,
    pub compact_bytes: u64,
    pub compact_gzip_bytes: u64,
    pub kept_entries: usize,
    pub b3tree_bytes: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn build_showcase_catalog(
    catalog_root: &Path,
    engine_sha: &str,
    composer_seed: Option<&str>,
    leaf_seed: Option<&str>,
    sct_us_desc: &str,
    loinc_desc: &str,
    rxnorm_desc: &str,
    sct_test_desc: &str,
    sequence: u64,
    issued_at: u64,
    expires_at: u64,
    registry_epoch: &str,
) -> Result<Value, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();

    if !is_lowercase_hex(engine_sha, 32) {
        return Err(format!("Invalid 64-hex engineSha: '{engine_sha}'"));
    }

    let cas_dir = catalog_root.join("cas");
    let descriptors_dir = catalog_root.join("descriptors");
    let merkle_dir = catalog_root.join("merkle");
    let locks_by_sha_dir = catalog_root.join("locks").join("by-sha");
    let locks_dir = catalog_root.join("locks");
    let release_dir = catalog_root.join("releases").join("v1");
    fs::create_dir_all(&locks_by_sha_dir).map_err(|e| format!("mkdir locks/by-sha: {e}"))?;
    fs::create_dir_all(&release_dir).map_err(|e| format!("mkdir releases/v1: {e}"))?;

    let comp_sk = parse_signing_key(
        composer_seed.ok_or("build-catalog requires an explicit hybrid composer signing key (--key)")?,
    )?;
    let leaf_sk = parse_signing_key(
        leaf_seed.ok_or("build-catalog requires an explicit hybrid leaf signing key (--leaf-key)")?,
    )?;
    let (comp_ed_pk, comp_ml_pk) = comp_sk.verifying_keys();
    let (leaf_ed_pk, leaf_ml_pk) = leaf_sk.verifying_keys();
    let comp_kid = comp_sk.key_id_hex();
    let leaf_kid = leaf_sk.key_id_hex();

    let main_editions = vec![
        sct_us_desc.to_string(),
        loinc_desc.to_string(),
        rxnorm_desc.to_string(),
    ];

    let mut cache = LeafGraphCache::open(&cas_dir, &descriptors_dir)?;

    // Helper: write a composed lock into locks/by-sha/<lockSha>/ and optional locks/<mirror>/
    let tmp_compose_dir = catalog_root.join(".tmp-compose");
    fs::create_dir_all(&tmp_compose_dir).map_err(|e| format!("mkdir tmp-compose: {e}"))?;

    let mut run_one = |cache: &mut LeafGraphCache,
                       roots: Vec<String>,
                       editions: Vec<String>,
                       overrides: HashMap<(String, String), String>,
                       mirror_name: Option<&str>,
                       compact: bool|
     -> Result<(CatalogLockEntry, pack_trust::PackLock), String> {
        let cfg = ComposeConfig {
            roots: roots.clone(),
            cas_dir: cas_dir.clone(),
            descriptors_dir: Some(descriptors_dir.clone()),
            out_dir: tmp_compose_dir.clone(),
            edition_descriptors: editions,
            leaf_overrides: overrides,
            composer_key: comp_sk.clone(),
            leaf_signer_key_for_merged: None,
            engine_sha: engine_sha.to_string(),
            release: "R4".into(),
            channel: "v1".into(),
            sequence,
            issued_at,
            expires_at,
            registry_epoch: registry_epoch.to_string(),
            emit_merged: None,
        };
        let rep = compose_pack_cached(&cfg, cache)?;
        let lock_bytes = fs::read(tmp_compose_dir.join("pack.lock"))
            .map_err(|e| format!("read tmp lock: {e}"))?;
        let sig_bytes = fs::read(tmp_compose_dir.join("pack.lock.sig"))
            .map_err(|e| format!("read tmp sig: {e}"))?;
        let parsed = parse_strict_lock(&lock_bytes)
            .map_err(|e| format!("parse generated lock: {e}"))?;

        let sha_dir = locks_by_sha_dir.join(&rep.lock_sha);
        fs::create_dir_all(&sha_dir).map_err(|e| format!("mkdir {}: {e}", sha_dir.display()))?;
        fs::write(sha_dir.join("pack.lock"), &lock_bytes)
            .map_err(|e| format!("write lock: {e}"))?;
        fs::write(sha_dir.join("pack.lock.sig"), &sig_bytes)
            .map_err(|e| format!("write sig: {e}"))?;

        let mirror_rel = if let Some(mname) = mirror_name {
            let mdir = locks_dir.join(mname);
            fs::create_dir_all(&mdir).map_err(|e| format!("mkdir {}: {e}", mdir.display()))?;
            fs::write(mdir.join("pack.lock"), &lock_bytes)
                .map_err(|e| format!("write mirror lock: {e}"))?;
            fs::write(mdir.join("pack.lock.sig"), &sig_bytes)
                .map_err(|e| format!("write mirror sig: {e}"))?;
            Some(format!("locks/{mname}/pack.lock"))
        } else {
            None
        };

        let entry = CatalogLockEntry {
            name: mirror_name
                .map(str::to_owned)
                .unwrap_or_else(|| roots.join("+")),
            roots,
            compact,
            lock_sha: rep.lock_sha.clone(),
            lock_path: format!("locks/by-sha/{}/pack.lock", rep.lock_sha),
            mirror_path: mirror_rel,
            lock_bytes: rep.lock_bytes,
            package_slots: rep.package_slots,
            edition_slots: rep.edition_slots,
            selected_rids: rep.total_selected_rids,
            routes_count: rep.routes_count,
            scoped_override_routes: rep.scoped_override_routes,
            gaps_count: rep.gaps_count,
            leaf_union_bytes: rep.leaf_union_bytes,
        };
        Ok((entry, parsed))
    };

    // -------------------------------------------------------------------------
    // Step 1: Compose all 127 nonempty canonical subsets (bitmask 1..=127)
    //         and collect the exact union of referenced rids in VSAC & PHIN VADS!
    // -------------------------------------------------------------------------
    let mut subsets: BTreeMap<String, CatalogLockEntry> = BTreeMap::new();
    let mut presets: BTreeMap<String, CatalogLockEntry> = BTreeMap::new();
    let mut heavy_kept_rids: BTreeMap<(String, String), BTreeSet<u32>> = BTreeMap::new();
    for spec in HEAVY_AGGREGATORS {
        let (id, ver) = spec.split_once('#').unwrap();
        heavy_kept_rids.insert((id.to_string(), ver.to_string()), BTreeSet::new());
    }

    for mask in 1u32..128u32 {
        let mut roots = Vec::new();
        let mut slugs = Vec::new();
        for (bit, (slug, spec, _, _)) in SHOWCASE_GUIDES.iter().enumerate() {
            if (mask & (1u32 << bit)) != 0 {
                roots.push((*spec).to_string());
                slugs.push(*slug);
            }
        }
        let mirror_name: Option<String> = if roots.len() == 1 {
            Some(slugs[0].to_string())
        } else if mask == ((1 << 0) | (1 << 6)) {
            Some("us-core+mcode".to_string())
        } else if mask == 127 {
            Some("all-7-guides".to_string())
        } else {
            None
        };

        let (entry, parsed_lock) = run_one(
            &mut cache,
            roots.clone(),
            main_editions.clone(),
            HashMap::new(),
            mirror_name.as_deref(),
            false,
        )?;

        // Record referenced rids for heavy aggregators across all single guides + all-7 union
        if mask == 127 || roots.len() == 1 {
            for slot in &parsed_lock.slots {
                if let Some(loaded) = cache.by_sha.get(&slot.descriptor_sha) {
                    let key = (
                        loaded.desc.identity[0].clone(),
                        loaded.desc.identity[1].clone(),
                    );
                    if let Some(set) = heavy_kept_rids.get_mut(&key) {
                        set.extend(slot.selected_rids.iter().copied());
                    }
                }
            }
        }

        if let Some(ref mname) = mirror_name {
            presets.insert(mname.clone(), entry.clone());
        }
        let canonical_key = roots.join(",");
        subsets.insert(canonical_key, entry);
    }

    // -------------------------------------------------------------------------
    // Step 2: Reversed featured pair (`mcode+us-core`) + advanced `sct-test` preset
    // -------------------------------------------------------------------------
    let (rev_entry, _) = run_one(
        &mut cache,
        vec![
            "hl7.fhir.us.mcode#4.0.0".into(),
            "hl7.fhir.us.core#8.0.1".into(),
        ],
        main_editions.clone(),
        HashMap::new(),
        Some("mcode+us-core"),
        false,
    )?;
    presets.insert("mcode+us-core".into(), rev_entry);

    let (sct_test_entry, _) = run_one(
        &mut cache,
        vec!["hl7.fhir.us.core#8.0.1".into()],
        vec![sct_test_desc.to_string()],
        HashMap::new(),
        Some("sct-test"),
        false,
    )?;
    presets.insert("sct-test".into(), sct_test_entry);

    // -------------------------------------------------------------------------
    // Step 3: Build reusable compact derivative leaves for heavy aggregators
    //         (`us.nlm.vsac#0.24.0`, `us.nlm.vsac#0.11.0`, `us.cdc.phinvads#0.12.0`)
    // -------------------------------------------------------------------------
    let mut compact_overrides: HashMap<(String, String), String> = HashMap::new();
    let mut compact_derivatives: Vec<CompactDerivativeSummary> = Vec::new();
    for spec in HEAVY_AGGREGATORS {
        let (id, ver) = spec.split_once('#').unwrap();
        let coord_key = (id.to_string(), ver.to_string());
        let kept = &heavy_kept_rids[&coord_key];
        let full_loaded = cache
            .by_coord
            .get(&(FORMAT_PKG_LEAF.to_string(), id.to_string(), ver.to_string()))
            .cloned()
            .ok_or_else(|| format!("Full leaf missing for {spec}"))?;

        let crep = build_compact_derivative_leaf(
            &full_loaded.cas_path,
            &full_loaded.desc,
            kept,
            &cas_dir,
            &descriptors_dir,
            &merkle_dir,
            &leaf_sk,
            true,
            pack_trust::LEAF_CHUNK_BYTES,
            true,
        )?;
        compact_overrides.insert(coord_key, crep.descriptor_sha.clone());
        compact_derivatives.push(CompactDerivativeSummary {
            spec: spec.to_string(),
            full_descriptor_sha: full_loaded.descriptor_sha.clone(),
            full_file_sha: full_loaded.desc.file_sha.clone(),
            full_bytes: full_loaded.desc.bytes,
            compact_descriptor_sha: crep.descriptor_sha,
            compact_file_sha: crep.file_sha,
            compact_bytes: crep.bytes,
            compact_gzip_bytes: crep.gzip_bytes,
            kept_entries: crep.entries,
            b3tree_bytes: crep.b3tree_bytes,
        });
    }
    cache.reload_descriptors(&cas_dir, &descriptors_dir)?;

    // -------------------------------------------------------------------------
    // Step 4: Compose 8 compact preset locks (7 single guides + `us-core+mcode`)
    // -------------------------------------------------------------------------
    let mut compact_presets: BTreeMap<String, CatalogLockEntry> = BTreeMap::new();
    for (slug, spec, _, _) in SHOWCASE_GUIDES {
        let cname = format!("{slug}-compact");
        let (centry, _) = run_one(
            &mut cache,
            vec![spec.to_string()],
            main_editions.clone(),
            compact_overrides.clone(),
            Some(&cname),
            true,
        )?;
        compact_presets.insert(slug.to_string(), centry);
    }
    let (duo_compact, _) = run_one(
        &mut cache,
        vec![
            "hl7.fhir.us.core#8.0.1".into(),
            "hl7.fhir.us.mcode#4.0.0".into(),
        ],
        main_editions.clone(),
        compact_overrides.clone(),
        Some("us-core+mcode-compact"),
        true,
    )?;
    compact_presets.insert("us-core+mcode".to_string(), duo_compact);

    let _ = fs::remove_dir_all(&tmp_compose_dir);

    // -------------------------------------------------------------------------
    // Step 5: Write `releases/v1/trust.json` and `releases/v1/catalog.json`
    // -------------------------------------------------------------------------
    let trust_store = TrustStore {
        schema: SCHEMA_TRUST_STORE.into(),
        pinned_engine_sha: Some(engine_sha.to_string()),
        leaf_signers: vec![TrustedLeafSigner {
            key_id: leaf_kid.clone(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&leaf_ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&leaf_ml_pk)),
            allowed_formats: vec![FORMAT_PKG_LEAF.into(), FORMAT_TX_EDITION.into()],
            allowed_ids: vec!["*".into()],
            allowed_systems: vec![
                "http://snomed.info/sct".into(),
                "http://loinc.org".into(),
                "http://www.nlm.nih.gov/research/umls/rxnorm".into(),
            ],
            allowed_rights: vec![
                "hl7-cc0".into(),
                "byo-restricted".into(),
                "merged-benchmark-control".into(),
            ],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        composers: vec![TrustedComposer {
            key_id: comp_kid.clone(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&comp_ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&comp_ml_pk)),
            allowed_releases: vec!["R4".into()],
            allowed_channels: vec!["v1".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        registry_signers: vec![],
        revoked_key_ids: vec![],
        sequence_state: BTreeMap::new(),
    };
    fs::write(
        release_dir.join("trust.json"),
        serde_json::to_string_pretty(&trust_store).unwrap(),
    )
    .map_err(|e| format!("write trust.json: {e}"))?;

    let guides: Vec<CatalogGuideEntry> = SHOWCASE_GUIDES
        .iter()
        .map(|(slug, spec, country, title)| {
            let full_e = &presets[*slug];
            let comp_e = &compact_presets[*slug];
            CatalogGuideEntry {
                slug: (*slug).to_string(),
                spec: (*spec).to_string(),
                country: (*country).to_string(),
                title: (*title).to_string(),
                preset_lock_sha: full_e.lock_sha.clone(),
                preset_lock_path: full_e.lock_path.clone(),
                compact_lock_sha: comp_e.lock_sha.clone(),
                compact_lock_path: comp_e.lock_path.clone(),
                full_leaf_union_bytes: full_e.leaf_union_bytes,
                compact_leaf_union_bytes: comp_e.leaf_union_bytes,
                selected_rids: full_e.selected_rids,
                routes_count: full_e.routes_count,
                gaps_count: full_e.gaps_count,
            }
        })
        .collect();

    let ed_meta = [
        ("sct-us", sct_us_desc, true),
        ("loinc", loinc_desc, true),
        ("rxnorm", rxnorm_desc, true),
        ("sct-test", sct_test_desc, false),
    ];
    let mut editions_out: Vec<CatalogEditionEntry> = Vec::new();
    for (eid, dsha, default_en) in ed_meta {
        let loaded = cache
            .by_sha
            .get(dsha)
            .ok_or_else(|| format!("Edition descriptor {dsha} missing"))?;
        let b3_rel = format!("merkle/{}.b3tree", loaded.desc.file_sha);
        let b3_len = fs::metadata(catalog_root.join(&b3_rel))
            .map(|m| m.len())
            .unwrap_or(0);
        editions_out.push(CatalogEditionEntry {
            id: eid.to_string(),
            system: loaded.desc.identity[0].clone(),
            version: loaded.desc.identity[1].clone(),
            descriptor_sha: dsha.to_string(),
            file_sha: loaded.desc.file_sha.clone(),
            bytes: loaded.desc.bytes,
            merkle_root: loaded.desc.merkle.as_ref().map(|m| m.root.clone()),
            b3tree_path: b3_rel,
            b3tree_bytes: b3_len,
            rights: loaded.desc.rights.clone(),
            default_enabled: default_en,
        });
    }

    let catalog_json = json!({
        "schema": "fhir-pack-catalog/1",
        "releaseId": "v1",
        "fhirRelease": "R4",
        "engineSha": engine_sha,
        "sequence": sequence,
        "issuedAt": issued_at,
        "expiresAt": expires_at,
        "registryEpoch": registry_epoch,
        "trustStorePath": "releases/v1/trust.json",
        "composerKeyId": comp_kid,
        "leafSignerKeyId": leaf_kid,
        "guides": guides,
        "editions": editions_out,
        "compactDerivatives": compact_derivatives,
        "presets": presets,
        "compactPresets": compact_presets,
        "subsets": subsets,
    });

    fs::write(
        release_dir.join("catalog.json"),
        serde_json::to_string_pretty(&catalog_json).unwrap(),
    )
    .map_err(|e| format!("write catalog.json: {e}"))?;

    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);
    Ok(json!({
        "catalogRoot": catalog_root.display().to_string(),
        "engineSha": engine_sha,
        "guides": guides.len(),
        "editions": editions_out.len(),
        "subsetsCount": subsets.len(),
        "presetsCount": presets.len(),
        "compactPresetsCount": compact_presets.len(),
        "compactDerivatives": compact_derivatives,
        "resources": usage,
    }))
}

/// Fast re-signing of EVERY lock in `catalog-v1/` with a new pinned `engineSha`,
/// updating `locks/by-sha/`, `locks/<name>/` mirrors, `releases/v1/catalog.json`,
/// and `releases/v1/trust.json` in <1 second!
pub fn re_sign_engine(
    catalog_root: &Path,
    new_engine_sha: &str,
    composer_seed: Option<&str>,
) -> Result<Value, String> {
    let t_start = Instant::now();
    if !is_lowercase_hex(new_engine_sha, 32) {
        return Err(format!("Invalid 64-hex engineSha: '{new_engine_sha}'"));
    }
    let comp_sk = parse_signing_key(
        composer_seed.ok_or("re-sign-engine requires an explicit composer signing key (--key)")?,
    )?;
    let locks_by_sha_dir = catalog_root.join("locks").join("by-sha");
    let locks_dir = catalog_root.join("locks");
    let release_dir = catalog_root.join("releases").join("v1");

    // 1. Re-sign every unique lock in locks/by-sha/
    let mut sha_map: HashMap<String, (String, Vec<u8>, Vec<u8>)> = HashMap::new();
    let mut old_dirs: Vec<PathBuf> = fs::read_dir(&locks_by_sha_dir)
        .map_err(|e| format!("read_dir locks/by-sha: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    old_dirs.sort();

    for dir in &old_dirs {
        let old_sha = dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let lock_bytes = fs::read(dir.join("pack.lock"))
            .map_err(|e| format!("read {}: {e}", dir.join("pack.lock").display()))?;
        let mut lock = parse_strict_lock(&lock_bytes)
            .map_err(|e| format!("parse {}: {e}", dir.display()))?;
        lock.engine_sha = new_engine_sha.to_string();
        let new_bytes =
            serde_json::to_vec(&lock).map_err(|e| format!("serialize re-signed lock: {e}"))?;
        let new_sha = sha256_hex(&new_bytes);
        let new_sig = comp_sk
            .sign_detached(ROLE_LOCK, &new_bytes)
            .map_err(|e| format!("re-sign lock: {e}"))?;
        sha_map.insert(old_sha, (new_sha, new_bytes, new_sig));
    }

    // Write new by-sha directories first, then remove superseded old ones
    let mut new_shas: BTreeSet<String> = BTreeSet::new();
    for (new_sha, new_bytes, new_sig) in sha_map.values() {
        new_shas.insert(new_sha.clone());
        let ndir = locks_by_sha_dir.join(new_sha);
        fs::create_dir_all(&ndir).map_err(|e| format!("mkdir {}: {e}", ndir.display()))?;
        fs::write(ndir.join("pack.lock"), new_bytes)
            .map_err(|e| format!("write {}: {e}", ndir.display()))?;
        fs::write(ndir.join("pack.lock.sig"), new_sig)
            .map_err(|e| format!("write sig {}: {e}", ndir.display()))?;
    }
    for dir in &old_dirs {
        let old_sha = dir.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !new_shas.contains(old_sha) {
            fs::remove_dir_all(dir).map_err(|e| format!("rm {}: {e}", dir.display()))?;
        }
    }

    // 2. Update every named mirror in locks/<name>/
    let mut mirrors_updated = 0usize;
    for entry in fs::read_dir(&locks_dir)
        .map_err(|e| format!("read_dir locks: {e}"))?
        .flatten()
    {
        let p = entry.path();
        if !p.is_dir() || p.file_name().and_then(|s| s.to_str()) == Some("by-sha") {
            continue;
        }
        let lp = p.join("pack.lock");
        if !lp.is_file() {
            continue;
        }
        let old_bytes = fs::read(&lp).map_err(|e| format!("read mirror {}: {e}", lp.display()))?;
        let old_sha = sha256_hex(&old_bytes);
        if let Some((_, new_bytes, new_sig)) = sha_map.get(&old_sha) {
            fs::write(&lp, new_bytes).map_err(|e| format!("write mirror: {e}"))?;
            fs::write(p.join("pack.lock.sig"), new_sig)
                .map_err(|e| format!("write mirror sig: {e}"))?;
            mirrors_updated += 1;
        }
    }

    // 3. Update `releases/v1/trust.json`
    let trust_path = release_dir.join("trust.json");
    if trust_path.is_file() {
        let mut ts: TrustStore = serde_json::from_slice(
            &fs::read(&trust_path).map_err(|e| format!("read trust.json: {e}"))?,
        )
        .map_err(|e| format!("parse trust.json: {e}"))?;
        ts.pinned_engine_sha = Some(new_engine_sha.to_string());
        fs::write(&trust_path, serde_json::to_string_pretty(&ts).unwrap())
            .map_err(|e| format!("write trust.json: {e}"))?;
    }

    // 4. Update `releases/v1/catalog.json` (replace old lock SHAs & engineSha cleanly)
    let catalog_path = release_dir.join("catalog.json");
    if catalog_path.is_file() {
        let mut text = fs::read_to_string(&catalog_path)
            .map_err(|e| format!("read catalog.json: {e}"))?;
        let mut val: Value =
            serde_json::from_str(&text).map_err(|e| format!("parse catalog.json: {e}"))?;
        let old_engine = val
            .get("engineSha")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !old_engine.is_empty() && old_engine != new_engine_sha {
            text = text.replace(&old_engine, new_engine_sha);
        }
        for (old_sha, (new_sha, _, _)) in &sha_map {
            if old_sha != new_sha {
                text = text.replace(old_sha, new_sha);
            }
        }
        // Validate updated JSON roundtrips cleanly
        val = serde_json::from_str(&text).map_err(|e| format!("re-parse catalog.json: {e}"))?;
        fs::write(&catalog_path, serde_json::to_string_pretty(&val).unwrap())
            .map_err(|e| format!("write catalog.json: {e}"))?;
    }

    Ok(json!({
        "catalogRoot": catalog_root.display().to_string(),
        "engineSha": new_engine_sha,
        "locksResigned": sha_map.len(),
        "mirrorsUpdated": mirrors_updated,
        "elapsedMs": ((t_start.elapsed().as_secs_f64() * 1000.0) * 100.0).round() / 100.0,
    }))
}
