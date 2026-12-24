//! Main SNOMED CT `.cache` -> `tx-terminology/1` conversion pipeline, broken into cohesive
//! phase helpers (concept decoding & numbering, language refsets, descriptions, relationships &
//! concrete values, refset records, walk order, and normal forms).

use super::cache::{
    CONCEPT_SIZE, CacheData, DESC_SIZE, MASK_CONCEPT_PRIMITIVE, MASK_CONCEPT_STATUS, REL_SIZE,
    RefSetEntry, cache_default_language, decode_field_values, format_sct_date, get_member_count,
    get_members, get_refs, get_string, i32_le, iso_date, json_to_string, language_code,
    parse_cache, parse_concrete, parse_refset_index, parse_version_uri, pascal_epoch,
    typed_literal_sql, u16_le, u32_le, u64_le,
};
use super::normal_form::NormalFormBuilder;
use super::{
    DEFINED_U64, DEFINITION_U64, FSN_U64, IS_A, IS_A_U64, LANGUAGE_TYPE_REFSET_U64,
    MODULE_DEPENDENCY_U64, PREFERRED, PREFERRED_U64, PRIMITIVE_U64, SCT, SYNONYM, SYNONYM_U64,
    SnomedOptions, catalog_rule, display_refsets_for, edition_info, edition_name,
    explicit_display_refsets, meta, resource_fields, semantic_tag_property, write_semantic_tags,
};
use crate::importers::sql_util::{number_concepts, push_property};
use crate::writer::{PropertySpec, Result, Writer, check_dest_overwrite, id_value, source_info};
use chrono::NaiveDate;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct ConceptIndex {
    n_c: usize,
    code_u64: Vec<u64>,
    codes: Vec<String>,
    active: Vec<bool>,
    ord_of: HashMap<u64, usize>,
}

impl ConceptIndex {
    fn ord(&self, offset: u32) -> Result<usize> {
        let o = offset as usize;
        if !o.is_multiple_of(CONCEPT_SIZE) {
            return Err(format!("bad concept offset {offset}"));
        }
        let idx = o / CONCEPT_SIZE;
        if idx >= self.n_c {
            return Err(format!("bad concept offset {offset}"));
        }
        Ok(idx)
    }
}

fn format_date_days(days: u16, shift: i64) -> Option<String> {
    if days == 0 {
        None
    } else {
        format_sct_date(days as i64 + shift)
    }
}

fn decode_concepts(cbuf: &[u8]) -> Result<ConceptIndex> {
    let n_c = cbuf.len() / CONCEPT_SIZE;
    let mut code_u64 = Vec::with_capacity(n_c);
    let mut codes = Vec::with_capacity(n_c);
    let mut active = Vec::with_capacity(n_c);
    let mut ord_of: HashMap<u64, usize> = HashMap::with_capacity(n_c);
    for k in 0..n_c {
        let o = k * CONCEPT_SIZE;
        let id = u64_le(cbuf, o);
        let flags = cbuf[o + 8];
        if ord_of.insert(id, k).is_some() {
            return Err(format!("duplicate concept {id} in cache"));
        }
        code_u64.push(id);
        codes.push(id.to_string());
        active.push((flags & MASK_CONCEPT_STATUS) == 0);
    }
    Ok(ConceptIndex {
        n_c,
        code_u64,
        codes,
        active,
        ord_of,
    })
}

/// Date shift detection ('auto': +1 day for caches built east of UTC before upstream b082f98).
fn detect_date_shift(cbuf: &[u8], n_c: usize, version: &str) -> Result<i64> {
    let y: i32 = version[0..4].parse().unwrap();
    let m: u32 = version[4..6].parse().unwrap();
    let day: u32 = version[6..8].parse().unwrap();
    let rel_date = NaiveDate::from_ymd_opt(y, m, day)
        .ok_or_else(|| format!("invalid version date {version}"))?;
    let rel = (rel_date - pascal_epoch()).num_days();
    let mut on_release = 0usize;
    let mut day_before = 0usize;
    for k in 0..n_c {
        let t = u16_le(cbuf, k * CONCEPT_SIZE + 34) as i64;
        if t == rel {
            on_release += 1;
        } else if t == rel - 1 {
            day_before += 1;
        }
    }
    Ok(if on_release == 0 && day_before > 0 {
        1
    } else {
        0
    })
}

/// Check known defects of older cache vintages; returns collected warnings or fails unless `force`.
fn validate_cache(
    d: &CacheData<'_>,
    idx: &ConceptIndex,
    refsets: &[RefSetEntry],
    edition: &str,
    shift: i64,
    source: &Path,
    force: bool,
) -> Result<Vec<String>> {
    let cbuf = d.concept;
    let n_c = idx.n_c;
    let mut warnings: Vec<String> = Vec::new();
    let mut fatal: Vec<String> = Vec::new();

    let mut no_module = 0usize;
    let mut primitive = 0usize;
    for k in 0..n_c {
        let o = k * CONCEPT_SIZE;
        if u32_le(cbuf, o + 36) == 0 {
            no_module += 1;
        }
        if (cbuf[o + 8] & MASK_CONCEPT_PRIMITIVE) != 0 {
            primitive += 1;
        }
    }
    if no_module.saturating_mul(100) > n_c {
        fatal.push(format!("{no_module} of {n_c} concepts have no module"));
    }
    if primitive == 0 {
        fatal.push("no concept is primitive (definition status lost)".into());
    }

    let mut defs_count: HashMap<u32, usize> = HashMap::new();
    let mut members_count: HashMap<u32, usize> = HashMap::new();
    let mut seen_nonempty_members: HashSet<u32> = HashSet::new();
    for e in refsets {
        *defs_count.entry(e.definition).or_insert(0) += 1;
        let mc = get_member_count(d.ref_set_members, e.members_by_ref)? as usize;
        if mc > 0 && !seen_nonempty_members.insert(e.members_by_ref) {
            return Err(format!(
                "duplicate non-empty refSetMembers offset {} in SNOMED cache",
                e.members_by_ref
            ));
        }
        let entry = members_count.entry(e.definition).or_insert(0);
        *entry = entry.saturating_add(mc);
    }
    let mut dups: Vec<String> = defs_count
        .iter()
        .filter(|(_, c)| **c > 1)
        .map(|(&off, &cnt)| {
            let c = idx.ord(off).map(|i| idx.codes[i].as_str()).unwrap_or("?");
            format!("{c} x{cnt}")
        })
        .collect();
    if !dups.is_empty() {
        dups.sort();
        fatal.push(format!(
            "refset index names {} (refsets collapsed onto one concept)",
            dups.join(", ")
        ));
    }

    let present_display: Vec<&str> = display_refsets_for(edition)
        .iter()
        .copied()
        .filter(|r| {
            r.parse::<u64>()
                .ok()
                .is_some_and(|u| idx.ord_of.contains_key(&u))
        })
        .collect();
    let has_explicit = explicit_display_refsets(edition).is_some();
    for (k, &r) in present_display.iter().enumerate() {
        let r_ord = idx.ord_of[&r.parse::<u64>().unwrap()];
        let def_off = (r_ord * CONCEPT_SIZE) as u32;
        let n = members_count.get(&def_off).copied().unwrap_or(0);
        if n == 0 && k == 0 && has_explicit {
            fatal.push(format!("display language refset {r} has no members"));
        } else if n == 0 {
            warnings.push(format!(
                "display language refset {r} has no members{}",
                if k > 0 {
                    " (a fallback; displays come from the refsets before it)"
                } else {
                    ""
                }
            ));
        } else if n.saturating_mul(10) < n_c {
            warnings.push(format!(
                "display language refset {r} has only {n} members (displays fall back to the FSN)"
            ));
        }
    }
    if shift != 0 {
        warnings.push(format!(
            "dates shifted by {shift} day(s) (cache built east of UTC before upstream b082f98)"
        ));
    }
    if d.concrete_values.as_ref().is_none_or(|v| v.is_empty()) {
        warnings.push(format!(
            "no concrete values (cache v{}; carried from v19)",
            d.cache_version
        ));
    }
    warnings.extend(fatal.iter().cloned());
    if !fatal.is_empty() && !force {
        return Err(format!(
            "{}: defective cache ({}); use --force to import anyway",
            source.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            fatal.join("; ")
        ));
    }
    Ok(warnings)
}

fn resolve_dest(
    dest_dir_or_file: &Path,
    name_override: Option<&str>,
    edition: &str,
    version: &str,
) -> PathBuf {
    if dest_dir_or_file.extension().and_then(|s| s.to_str()) == Some("db") {
        dest_dir_or_file.to_path_buf()
    } else if let Some(ov) = name_override {
        let fname = if ov.ends_with(".db") {
            ov.to_owned()
        } else {
            format!("{ov}.db")
        };
        dest_dir_or_file.join(fname)
    } else {
        let tag = edition_info(edition)
            .map(|(_, short)| short.to_ascii_lowercase().replace('+', "-plus"))
            .unwrap_or_else(|| edition.to_owned());
        dest_dir_or_file.join(format!("sct-{tag}-{version}.db"))
    }
}

/// Collect active `is-a` edges and compute dense active-first topological concept numbering.
fn number_snomed_concepts(
    rbuf: &[u8],
    n_r: usize,
    idx: &ConceptIndex,
) -> Result<(Vec<u32>, Vec<u32>, usize)> {
    let mut isa_edges: Vec<(u32, u32)> = Vec::new();
    if let Some(&isa_o) = idx.ord_of.get(&IS_A_U64) {
        let isa_byte_off = (isa_o * CONCEPT_SIZE) as u32;
        for k in 0..n_r {
            let o = k * REL_SIZE;
            if rbuf[o + 26] != 0 && u32_le(rbuf, o + 8) == isa_byte_off {
                let s = idx.ord(u32_le(rbuf, o))? as u32;
                let t = idx.ord(u32_le(rbuf, o + 4))? as u32;
                isa_edges.push((s, t));
            }
        }
    }
    // All SNOMED concept codes are canonical positive decimal integers; numeric order matches
    // `numbering.js` compareCodes (length then lexical).
    Ok(number_concepts(idx.n_c, &idx.active, &isa_edges, |a, b| {
        idx.code_u64[a as usize].cmp(&idx.code_u64[b as usize])
    }))
}

struct LangRefsetScan {
    langs: HashSet<usize>,
    lang_refset_codes: Vec<String>,
    /// `(desc_id, refset_ord, acc_ord)`
    lang_rows: Vec<(u64, usize, usize)>,
    pref_rank: HashMap<u64, usize>,
    any_preferred: HashSet<u64>,
    preferred_keys: HashSet<u64>,
}

fn decode_language_refsets(
    d: &CacheData<'_>,
    idx: &ConceptIndex,
    refsets: &[RefSetEntry],
    display_refset_u64: &[u64],
) -> Result<LangRefsetScan> {
    let cbuf = d.concept;
    let dbuf = d.desc;
    let preferred_refset_u64 = display_refset_u64.first().copied();
    let lang_root = idx.ord_of.get(&LANGUAGE_TYPE_REFSET_U64).copied();
    let is_language_refset = |start_ord: usize| -> Result<bool> {
        let Some(lr) = lang_root else {
            return Ok(false);
        };
        let mut seen = HashSet::new();
        let mut stack = vec![start_ord];
        while let Some(x) = stack.pop() {
            if x == lr {
                return Ok(true);
            }
            if !seen.insert(x) {
                continue;
            }
            let pref = u32_le(cbuf, x * CONCEPT_SIZE + 9);
            for p_off in get_refs(d.refs, pref)? {
                let p = idx.ord(p_off)?;
                if !seen.contains(&p) {
                    stack.push(p);
                }
            }
        }
        Ok(false)
    };

    let mut langs: HashSet<usize> = HashSet::new();
    let mut lang_refset_codes: Vec<String> = Vec::new();
    let mut lang_rows: Vec<(u64, usize, usize)> = Vec::new();
    let mut pref_rank: HashMap<u64, usize> = HashMap::new();
    let mut any_preferred: HashSet<u64> = HashSet::new();
    let mut preferred_keys: HashSet<u64> = HashSet::new();

    for e in refsets {
        let r = idx.ord(e.definition)?;
        let members = get_members(d.ref_set_members, e.members_by_ref)?;
        if !members.iter().any(|x| x.kind == 1) || !is_language_refset(r)? {
            continue;
        }
        lang_refset_codes.push(idx.codes[r].clone());
        langs.insert(r);
        let r_code_u64 = idx.code_u64[r];
        let disp_pos = display_refset_u64.iter().position(|&x| x == r_code_u64);
        let is_pref_rs = preferred_refset_u64 == Some(r_code_u64);

        for x in members {
            if x.kind != 1 {
                continue;
            }
            let acc = get_refs(d.refs, x.values)?;
            if acc.len() < 2 || acc[1] != 1 {
                continue;
            }
            let ref_o = x.ref_off as usize;
            if ref_o + DESC_SIZE > dbuf.len() {
                continue;
            }
            let d_id = u64_le(dbuf, ref_o + 5);
            let acc_ord = idx.ord(acc[0])?;
            lang_rows.push((d_id, r, acc_ord));
            if idx.code_u64[acc_ord] == PREFERRED_U64 {
                any_preferred.insert(d_id);
                if is_pref_rs {
                    preferred_keys.insert(d_id);
                }
                if let Some(pos) = disp_pos {
                    pref_rank
                        .entry(d_id)
                        .and_modify(|cur| {
                            if pos < *cur {
                                *cur = pos;
                            }
                        })
                        .or_insert(pos);
                }
            }
        }
    }

    Ok(LangRefsetScan {
        langs,
        lang_refset_codes,
        lang_rows,
        pref_rank,
        any_preferred,
        preferred_keys,
    })
}

struct DescriptionScan {
    uses_order: Vec<u64>,
    concept_display: Vec<Option<String>>,
    last_def_k: Vec<Option<usize>>,
    kept_desc_use: Vec<i64>,
    descs_by_item_order: Vec<usize>,
    desc_item_id: HashMap<u64, u32>,
    n_kept_descs: usize,
    has_lang_records: bool,
}

fn scan_descriptions(
    d: &CacheData<'_>,
    idx: &ConceptIndex,
    id_of: &[u32],
    k_disp: usize,
    lang_scan: &LangRefsetScan,
) -> Result<DescriptionScan> {
    let dbuf = d.desc;
    let n_c = idx.n_c;
    let n_d = dbuf.len() / DESC_SIZE;

    let mut uses_order: Vec<u64> = Vec::new();
    let mut use_id_by_code: HashMap<u64, i64> = HashMap::new();
    // best[concept_ord] = Some((tier, desc_id, term_str_off))
    let mut best: Vec<Option<(usize, u64, u32)>> = vec![None; n_c];
    let mut last_def_k: Vec<Option<usize>> = vec![None; n_c];
    let mut desc_counts_by_cid = vec![0usize; n_c + 2];
    let mut kept_desc_cids: Vec<u32> = vec![0u32; n_d];
    let mut kept_desc_use: Vec<i64> = vec![0i64; n_d];
    let mut n_kept_descs = 0usize;

    for k in 0..n_d {
        let o = k * DESC_SIZE;
        let term_off = u32_le(dbuf, o);
        let d_active = dbuf[o + 4] != 0;
        let d_id = u64_le(dbuf, o + 5);
        let c_ord = idx.ord(u32_le(dbuf, o + 13))?;
        let type_ord = idx.ord(u32_le(dbuf, o + 21))?;
        let type_u64 = idx.code_u64[type_ord];
        let term = get_string(d.strings, term_off)?;

        if !term.is_empty() {
            let uid = *use_id_by_code.entry(type_u64).or_insert_with(|| {
                uses_order.push(type_u64);
                uses_order.len() as i64
            });
            let cid = id_of[c_ord];
            kept_desc_cids[k] = cid;
            kept_desc_use[k] = uid;
            desc_counts_by_cid[cid as usize + 1] += 1;
            n_kept_descs += 1;
            if type_u64 == DEFINITION_U64 && d_active {
                last_def_k[c_ord] = Some(k);
            }
        }

        if d_active {
            let syn = type_u64 == SYNONYM_U64;
            let tier = if syn && let Some(&pr) = lang_scan.pref_rank.get(&d_id) {
                pr
            } else if syn && lang_scan.any_preferred.contains(&d_id) {
                k_disp
            } else if type_u64 == FSN_U64 {
                k_disp + 1
            } else {
                k_disp + 2
            };
            let replace = match best[c_ord] {
                None => true,
                Some((cur_tier, cur_id, _)) => {
                    tier < cur_tier || (tier == cur_tier && d_id < cur_id)
                }
            };
            if replace {
                best[c_ord] = Some((tier, d_id, term_off));
            }
        }
    }

    let mut concept_display: Vec<Option<String>> = vec![None; n_c];
    for c_ord in 0..n_c {
        if let Some((_, _, term_off)) = best[c_ord] {
            let s = get_string(d.strings, term_off)?;
            concept_display[c_ord] = Some(s.trim().to_owned());
        }
    }

    // Counting-sort non-empty descriptions by (concept_id, arrival k) to assign item IDs n_c+1..
    for i in 1..=n_c + 1 {
        desc_counts_by_cid[i] += desc_counts_by_cid[i - 1];
    }
    let mut descs_by_item_order = vec![0usize; n_kept_descs];
    let mut fill_desc = desc_counts_by_cid[..=n_c].to_vec();
    for (k, &cid) in kept_desc_cids.iter().enumerate().take(n_d) {
        if cid != 0 {
            let pos = fill_desc[cid as usize];
            descs_by_item_order[pos] = k;
            fill_desc[cid as usize] = pos + 1;
        }
    }

    let mut desc_item_id: HashMap<u64, u32> = HashMap::with_capacity(n_kept_descs);
    for (idx_pos, &k) in descs_by_item_order.iter().enumerate() {
        let item_id = (n_c + 1 + idx_pos) as u32;
        let d_id = u64_le(dbuf, k * DESC_SIZE + 5);
        desc_item_id.insert(d_id, item_id);
    }

    let has_lang_records = lang_scan
        .lang_rows
        .iter()
        .any(|(d_id, _, _)| desc_item_id.contains_key(d_id));

    Ok(DescriptionScan {
        uses_order,
        concept_display,
        last_def_k,
        kept_desc_use,
        descs_by_item_order,
        desc_item_id,
        n_kept_descs,
        has_lang_records,
    })
}

struct CoreWriteResult {
    is_a_pid: i64,
    concepts_without_module: usize,
    desc_module_rows: Vec<(u32, u32)>,
    desc_time_rows: Vec<(u32, u16)>,
}

#[allow(clippy::too_many_arguments)]
fn write_concepts_and_items(
    w: &mut Writer,
    d: &CacheData<'_>,
    source: &Path,
    edition: &str,
    version: &str,
    default_lang: &str,
    display_refsets: &[&str],
    shift: i64,
    idx: &ConceptIndex,
    order: &[u32],
    id_of: &[u32],
    active_count: usize,
    lang_scan: &LangRefsetScan,
    desc_scan: &DescriptionScan,
) -> Result<CoreWriteResult> {
    let cbuf = d.concept;
    let dbuf = d.desc;
    let n_c = idx.n_c;

    let cs_name = edition_name(edition);
    let src_filename = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("snomed.cache");
    let cs_desc = format!(
        "SNOMED CT edition {edition} version {version}, from FHIRsmith cache v{} ({src_filename})",
        d.cache_version
    );
    let rel_date_iso = iso_date(version);

    w.db.execute(
        "INSERT INTO code_system (cs_id, uri, version, name, title, description, release_date, \
         content, case_sensitive, hierarchy_meaning, default_language, compositional, served, \
         concept_count, active_count, resource) \
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, 'complete', 1, 'is-a', ?7, 1, 1, ?8, ?9, NULL)",
        params![
            SCT,
            &d.version_uri,
            &cs_name,
            &cs_name,
            &cs_desc,
            &rel_date_iso,
            default_lang,
            n_c as i64,
            active_count as i64,
        ],
    )
    .map_err(|e| format!("insert code_system: {e}"))?;

    w.set_meta("edition", edition);
    w.set_meta(
        "provenance.sourceFormat",
        format!("fhirsmith-cache-v{}", d.cache_version),
    );
    for (key, value) in meta() {
        w.set_meta(key, value);
    }
    w.set_meta(
        "displayContexts",
        json!({
            "relations": display_refsets,
            "preferred": PREFERRED,
            "use": { "system": SCT, "code": SYNONYM }
        })
        .to_string(),
    );

    // Core catalog properties
    let is_a_pid = w.add_property(
        PropertySpec::new(IS_A, "link")
            .uri(format!("{SCT}/{IS_A}"))
            .subsumption(true)
            .refinable(true)
            .wildcard(false)
            .by_target(true),
    );
    let module_pid = w.add_property(
        PropertySpec::new("moduleId", "link")
            .display("Module")
            .refinable(false)
            .wildcard(false),
    );
    let def_status_pid = w.add_property(
        PropertySpec::new("definitionStatusId", "link")
            .display("Definition status")
            .refinable(false)
            .wildcard(false),
    );
    let eff_time_pid = w.add_property(
        PropertySpec::new("effectiveTime", "literal")
            .fhir_type("dateTime")
            .display("Effective time")
            .refinable(false)
            .wildcard(false),
    );

    // Write item_use
    {
        let mut ins = w
            .db
            .prepare("INSERT INTO item_use (use_id, system, code, display) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        for (i, &u_u64) in desc_scan.uses_order.iter().enumerate() {
            let u_code = u_u64.to_string();
            let u_disp = idx
                .ord_of
                .get(&u_u64)
                .and_then(|&c_ord| desc_scan.concept_display[c_ord].as_deref());
            ins.execute(params![(i + 1) as i64, SCT, &u_code, u_disp])
                .map_err(|e| e.to_string())?;
        }
    }

    // Write concept rows in 1..=n_c order
    {
        let mut ins =
            w.db.prepare("INSERT INTO concept VALUES (?1, 1, ?2, ?3, ?4)")
                .map_err(|e| e.to_string())?;
        for (k, &orig_ord_u32) in order.iter().enumerate() {
            let orig_ord = orig_ord_u32 as usize;
            let cid = (k + 1) as i64;
            ins.execute(params![
                cid,
                &idx.codes[orig_ord],
                i64::from(idx.active[orig_ord]),
                desc_scan.concept_display[orig_ord].as_deref(),
            ])
            .map_err(|e| e.to_string())?;
        }
    }

    // Write concept metadata (moduleId, definitionStatusId, effectiveTime)
    let prim_ord = idx.ord_of.get(&PRIMITIVE_U64).copied();
    let defd_ord = idx.ord_of.get(&DEFINED_U64).copied();
    let mut concepts_without_module = 0usize;
    {
        let mut ins_link =
            w.db.prepare("INSERT OR IGNORE INTO link VALUES (?1, ?2, 0, ?3, 1, NULL)")
                .map_err(|e| e.to_string())?;
        let mut ins_lit =
            w.db.prepare("INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) VALUES (?1, ?2, 0, ?3, 1)")
                .map_err(|e| e.to_string())?;
        for (k, &orig_ord_u32) in order.iter().enumerate() {
            let orig_ord = orig_ord_u32 as usize;
            let cid = (k + 1) as i64;
            let o = orig_ord * CONCEPT_SIZE;
            let mod_off = u32_le(cbuf, o + 36);
            if mod_off != 0 {
                let mod_cid = id_of[idx.ord(mod_off)?] as i64;
                ins_link
                    .execute(params![cid, module_pid, mod_cid])
                    .map_err(|e| e.to_string())?;
            } else {
                concepts_without_module += 1;
            }
            let ds_ord = if (cbuf[o + 8] & MASK_CONCEPT_PRIMITIVE) != 0 {
                prim_ord
            } else {
                defd_ord
            };
            if let Some(ds_o) = ds_ord {
                ins_link
                    .execute(params![cid, def_status_pid, id_of[ds_o] as i64])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(t) = format_date_days(u16_le(cbuf, o + 34), shift) {
                let iso = iso_date(&t);
                ins_lit
                    .execute(params![cid, eff_time_pid, &iso])
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    // Write items (in final item_id order n_c+1..) and buffer description metadata rows
    // so `descModuleId` and `descEffectiveTime` can be appended after all standard properties
    // (preserving 1-for-1 property IDs with upstream JS builds).
    let mut desc_module_rows: Vec<(u32, u32)> = Vec::with_capacity(desc_scan.n_kept_descs);
    let mut desc_time_rows: Vec<(u32, u16)> = Vec::with_capacity(desc_scan.n_kept_descs);
    {
        let mut ins_item =
            w.db.prepare("INSERT INTO item VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10)")
                .map_err(|e| e.to_string())?;

        for (item_idx, &k) in desc_scan.descs_by_item_order.iter().enumerate() {
            let item_id = (n_c + 1 + item_idx) as i64;
            let o = k * DESC_SIZE;
            let term = get_string(d.strings, u32_le(dbuf, o))?;
            let d_active = dbuf[o + 4] != 0;
            let d_id = u64_le(dbuf, o + 5);
            let c_ord = idx.ord(u32_le(dbuf, o + 13))?;
            let cid = id_of[c_ord] as i64;
            let module_off = u32_le(dbuf, o + 17);
            let type_ord = idx.ord(u32_le(dbuf, o + 21))?;
            let type_u64 = idx.code_u64[type_ord];
            let date_days = u16_le(dbuf, o + 29);
            let lang = language_code(dbuf[o + 31]).unwrap_or("en");
            let uid = desc_scan.kept_desc_use[k];

            let is_def = type_u64 == DEFINITION_U64;
            let kind = i64::from(is_def);
            let preferred = if is_def {
                desc_scan.last_def_k[c_ord] == Some(k)
            } else {
                lang_scan.preferred_keys.contains(&d_id)
            };
            let rank: Option<i64> = if !desc_scan.has_lang_records {
                None
            } else if type_u64 != SYNONYM_U64 {
                Some(2)
            } else if lang_scan.pref_rank.contains_key(&d_id) {
                Some(0)
            } else if lang_scan.any_preferred.contains(&d_id) {
                Some(1)
            } else {
                Some(2)
            };

            let ext_id = id_value(&d_id.to_string());
            ins_item
                .execute(params![
                    item_id,
                    cid,
                    kind,
                    ext_id,
                    lang,
                    uid,
                    &term,
                    i64::from(d_active),
                    i64::from(preferred),
                    rank,
                ])
                .map_err(|e| e.to_string())?;

            // Description moduleId link (`ecl-00341`)
            if module_off != 0
                && (module_off as usize).is_multiple_of(CONCEPT_SIZE)
                && (module_off as usize) / CONCEPT_SIZE < n_c
            {
                let mod_cid = id_of[(module_off as usize) / CONCEPT_SIZE];
                desc_module_rows.push((item_id as u32, mod_cid));
            }
            // Description effectiveTime literal (`ecl-00341`)
            if date_days != 0 {
                desc_time_rows.push((item_id as u32, date_days));
            }
        }
    }

    Ok(CoreWriteResult {
        is_a_pid,
        concepts_without_module,
        desc_module_rows,
        desc_time_rows,
    })
}

struct RelationshipWriteResult {
    /// Map `property_id -> attribute concept_id` for `shape == 'link' && refinable && code != IS_A`.
    link_attr_cid_by_pid: HashMap<i64, u32>,
    rel_count: usize,
    concrete_values_count: usize,
    concrete_type_links_count: usize,
}

fn write_relationships_and_concrete_values(
    w: &mut Writer,
    d: &CacheData<'_>,
    idx: &ConceptIndex,
    id_of: &[u32],
    is_a_pid: i64,
) -> Result<RelationshipWriteResult> {
    let rbuf = d.rel;
    let n_r = rbuf.len() / REL_SIZE;

    let mut concrete_types: HashMap<String, &'static str> = HashMap::new();
    if let Some(ref cvs) = d.concrete_values {
        for row in cvs {
            if let Some(arr) = row.as_array()
                && arr.len() >= 4
            {
                let src_s = json_to_string(&arr[0]);
                if src_s
                    .parse::<u64>()
                    .ok()
                    .is_some_and(|u| idx.ord_of.contains_key(&u))
                {
                    let type_s = json_to_string(&arr[1]);
                    concrete_types.entry(type_s).or_insert_with(|| {
                        let raw = json_to_string(&arr[3]);
                        parse_concrete(&raw).fhir_type
                    });
                }
            }
        }
    }

    let mut attr_pids: HashMap<String, i64> = HashMap::new();
    let mut link_attr_cid_by_pid: HashMap<i64, u32> = HashMap::new();
    let mut deferred_concrete_links: Vec<(u32, u32, String, i32, bool, i64)> = Vec::new();
    let mut rel_count = 0usize;
    let mut concrete_values_count = 0usize;
    let mut concrete_type_links_count = 0usize;

    {
        let mut ins_link =
            w.db.prepare("INSERT OR IGNORE INTO link VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
                .map_err(|e| e.to_string())?;
        for k in 0..n_r {
            let o = k * REL_SIZE;
            let s_ord = idx.ord(u32_le(rbuf, o))?;
            let t_ord = idx.ord(u32_le(rbuf, o + 4))?;
            let type_ord = idx.ord(u32_le(rbuf, o + 8))?;
            let type_code = &idx.codes[type_ord];
            let group = i32_le(rbuf, o + 28);
            let r_active = rbuf[o + 26] != 0;
            let seq = k as i64;
            let s_cid = id_of[s_ord];
            let t_cid = id_of[t_ord];

            if concrete_types.contains_key(type_code) {
                deferred_concrete_links.push((
                    s_cid,
                    t_cid,
                    type_code.clone(),
                    group,
                    r_active,
                    seq,
                ));
                continue;
            }
            let pid = if idx.code_u64[type_ord] == IS_A_U64 {
                is_a_pid
            } else if let Some(&p) = attr_pids.get(type_code) {
                p
            } else {
                let p = push_property(
                    &mut w.properties,
                    PropertySpec::new(type_code, "link")
                        .uri(format!("{SCT}/{type_code}"))
                        .refinable(true)
                        .wildcard(true)
                        .by_target(true),
                );
                attr_pids.insert(type_code.clone(), p);
                link_attr_cid_by_pid.insert(p, id_of[type_ord]);
                p
            };
            ins_link
                .execute(params![
                    s_cid as i64,
                    pid,
                    group as i64,
                    t_cid as i64,
                    i64::from(r_active),
                    seq,
                ])
                .map_err(|e| e.to_string())?;
            rel_count += 1;
        }
    }

    // Concrete values
    let deferred_type_set: HashSet<String> = deferred_concrete_links
        .iter()
        .map(|r| r.2.clone())
        .collect();
    let mut concrete_pids: HashMap<String, (i64, &'static str)> = HashMap::new();

    if let Some(ref cvs) = d.concrete_values {
        let mut ins_lit =
            w.db.prepare("INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) VALUES (?1, ?2, ?3, ?4, 1)")
                .map_err(|e| e.to_string())?;
        for row in cvs {
            let Some(arr) = row.as_array() else {
                continue;
            };
            if arr.len() < 4 {
                continue;
            }
            let src_s = json_to_string(&arr[0]);
            let Some(&src_ord) = src_s.parse::<u64>().ok().and_then(|u| idx.ord_of.get(&u)) else {
                continue;
            };
            let type_s = json_to_string(&arr[1]);
            let group: i64 = arr[2]
                .as_i64()
                .or_else(|| json_to_string(&arr[2]).parse().ok())
                .unwrap_or(0);
            let raw = json_to_string(&arr[3]);
            let cv = parse_concrete(&raw);
            let (pid, prop_fhir_type) = if let Some(&entry) = concrete_pids.get(&type_s) {
                entry
            } else {
                let both = deferred_type_set.contains(&type_s);
                let p = push_property(
                    &mut w.properties,
                    PropertySpec::new(&type_s, if both { "both" } else { "literal" })
                        .uri(format!("{SCT}/{type_s}"))
                        .fhir_type(cv.fhir_type)
                        .refinable(true)
                        .wildcard(true)
                        .by_target(both),
                );
                concrete_pids.insert(type_s.clone(), (p, cv.fhir_type));
                (p, cv.fhir_type)
            };
            if !cv.value.is_empty() {
                let sql_v = typed_literal_sql(prop_fhir_type, cv.value, &type_s)?;
                ins_lit
                    .execute(params![id_of[src_ord] as i64, pid, group, sql_v])
                    .map_err(|e| e.to_string())?;
            }
            concrete_values_count += 1;
        }
    }

    // Deferred links on concrete-value attributes (shape = 'both')
    if !deferred_concrete_links.is_empty() {
        let mut ins_link =
            w.db.prepare("INSERT OR IGNORE INTO link VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
                .map_err(|e| e.to_string())?;
        for (s_cid, t_cid, type_code, group, r_active, seq) in deferred_concrete_links {
            let (pid, _) = if let Some(&entry) = concrete_pids.get(&type_code) {
                entry
            } else {
                let ft = concrete_types.get(&type_code).copied().unwrap_or("string");
                let p = push_property(
                    &mut w.properties,
                    PropertySpec::new(&type_code, "both")
                        .uri(format!("{SCT}/{type_code}"))
                        .fhir_type(ft)
                        .refinable(true)
                        .wildcard(true)
                        .by_target(true),
                );
                concrete_pids.insert(type_code.clone(), (p, ft));
                (p, ft)
            };
            ins_link
                .execute(params![
                    s_cid as i64,
                    pid,
                    group as i64,
                    t_cid as i64,
                    i64::from(r_active),
                    seq,
                ])
                .map_err(|e| e.to_string())?;
            concrete_type_links_count += 1;
        }
    }

    // Inverse catalog row: child (reverse of is-a)
    let _child_pid = w.add_property(
        PropertySpec::new("child", "link")
            .display("Child")
            .inverse_of(is_a_pid)
            .filterable(false)
            .refinable(false)
            .wildcard(false),
    );

    Ok(RelationshipWriteResult {
        link_attr_cid_by_pid,
        rel_count,
        concrete_values_count,
        concrete_type_links_count,
    })
}

fn write_language_refset_records(
    w: &mut Writer,
    idx: &ConceptIndex,
    id_of: &[u32],
    desc_item_id: &HashMap<u64, u32>,
    lang_rows: Vec<(u64, usize, usize)>,
    relation_seq: &mut HashMap<i64, i64>,
) -> Result<(usize, usize)> {
    let mut lang_rows_written = 0usize;
    let mut lang_rows_skipped = 0usize;
    let mut relation_pids: HashMap<u64, i64> = HashMap::new();
    let mut ins_rec =
        w.db.prepare("INSERT INTO record VALUES (?1, ?2, ?3, ?4, 1, NULL)")
            .map_err(|e| e.to_string())?;

    for (d_id, r_ord, acc_ord) in lang_rows {
        let Some(&item_id) = desc_item_id.get(&d_id) else {
            lang_rows_skipped += 1;
            continue;
        };
        let r_u64 = idx.code_u64[r_ord];
        let rel_pid = if let Some(&p) = relation_pids.get(&r_u64) {
            p
        } else {
            let rc = &idx.codes[r_ord];
            let p = push_property(
                &mut w.properties,
                PropertySpec::new(rc, "record")
                    .uri(format!("{SCT}/{rc}"))
                    .role("language")
                    .concept_id(id_of[r_ord] as i64)
                    .refinable(false)
                    .wildcard(false)
                    .fields(&json!([{"name": "acceptabilityId", "type": "c", "target": true}])),
            );
            relation_pids.insert(r_u64, p);
            p
        };
        let seq = relation_seq.entry(rel_pid).or_insert(0);
        let cur_seq = *seq;
        *seq += 1;
        ins_rec
            .execute(params![
                rel_pid,
                item_id as i64,
                cur_seq,
                id_of[acc_ord] as i64,
            ])
            .map_err(|e| e.to_string())?;
        lang_rows_written += 1;
    }

    Ok((lang_rows_written, lang_rows_skipped))
}

fn write_identifiers(
    w: &mut Writer,
    identifiers: &[Value],
    idx: &ConceptIndex,
    id_of: &[u32],
) -> Result<usize> {
    let mut scheme_pids: HashMap<u64, i64> = HashMap::new();
    let mut identifiers_count = 0usize;
    let mut ins_id =
        w.db.prepare("INSERT OR IGNORE INTO identifier VALUES (?1, ?2, ?3, 0)")
            .map_err(|e| e.to_string())?;

    for row in identifiers {
        let Some(arr) = row.as_array() else {
            continue;
        };
        if arr.len() < 4 {
            continue;
        }
        let scheme_s = json_to_string(&arr[0]);
        let val_s = json_to_string(&arr[2]);
        let concept_s = json_to_string(&arr[3]);
        let (Some(scheme_u64), Some(c_u64)) =
            (scheme_s.parse::<u64>().ok(), concept_s.parse::<u64>().ok())
        else {
            continue;
        };
        let (Some(&scheme_ord), Some(&c_ord)) =
            (idx.ord_of.get(&scheme_u64), idx.ord_of.get(&c_u64))
        else {
            continue;
        };
        let pid = if let Some(&p) = scheme_pids.get(&scheme_u64) {
            p
        } else {
            let p = push_property(
                &mut w.properties,
                PropertySpec::new(&scheme_s, "identifier")
                    .uri(format!("{SCT}/{scheme_s}"))
                    .concept_id(id_of[scheme_ord] as i64)
                    .refinable(false)
                    .wildcard(false)
                    .by_subject(true),
            );
            scheme_pids.insert(scheme_u64, p);
            p
        };
        ins_id
            .execute(params![pid, id_value(&val_s), id_of[c_ord] as i64])
            .map_err(|e| e.to_string())?;
        identifiers_count += 1;
    }

    Ok(identifiers_count)
}

struct RefsetWriteResult {
    unknown_field_values: usize,
    refsets_without_concept: usize,
    other_refset_rows_skipped: usize,
    refset_rows_written: usize,
    refset_rows_on_descs: usize,
    refset_rows_unknown: usize,
    refset_targets_not_nodes: usize,
    module_dependencies: Vec<[Value; 4]>,
}

#[allow(clippy::too_many_arguments)]
fn write_non_language_refsets(
    w: &mut Writer,
    d: &CacheData<'_>,
    idx: &ConceptIndex,
    id_of: &[u32],
    refsets: &[RefSetEntry],
    langs: &HashSet<usize>,
    desc_item_id: &HashMap<u64, u32>,
    shift: i64,
    relation_seq: &mut HashMap<i64, i64>,
) -> Result<RefsetWriteResult> {
    let cbuf = d.concept;
    let dbuf = d.desc;

    let mut unknown_field_values = 0usize;
    let mut refsets_without_concept = 0usize;
    let mut other_refset_rows_skipped = 0usize;
    let mut refset_rows_written = 0usize;
    let mut refset_rows_on_descs = 0usize;
    let mut refset_rows_unknown = 0usize;
    let mut refset_targets_not_nodes = 0usize;
    let mut module_dependencies: Vec<[Value; 4]> = Vec::new();

    #[derive(Clone)]
    struct ColDef {
        col_type: char,
        is_target: bool,
    }
    let mut refset_defs: HashMap<u64, (i64, Vec<ColDef>)> = HashMap::new();
    let mut ins_rec =
        w.db.prepare("INSERT INTO record VALUES (?1, ?2, ?3, ?4, 1, ?5)")
            .map_err(|e| e.to_string())?;

    for e in refsets {
        let r = idx.ord(e.definition)?;
        let r_u64 = idx.code_u64[r];
        let rname = get_string(d.strings, e.name).unwrap_or_default();

        if r_u64 == MODULE_DEPENDENCY_U64 || rname.starts_with("ModuleDependency") {
            for x in get_members(d.ref_set_members, e.members_by_ref)? {
                if x.kind != 0 {
                    continue;
                }
                let Some(m_off) = x.module else {
                    continue;
                };
                let fvals = decode_field_values(
                    d.refs,
                    d.strings,
                    cbuf,
                    dbuf,
                    &idx.codes,
                    x.values,
                    2,
                    &mut unknown_field_values,
                )?;
                let src_t = fvals
                    .first()
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.clone()))
                    .unwrap_or(Value::Null);
                let tgt_t = fvals
                    .get(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.clone()))
                    .unwrap_or(Value::Null);
                module_dependencies.push([
                    Value::String(idx.codes[idx.ord(m_off)?].clone()),
                    Value::String(idx.codes[idx.ord(x.ref_off)?].clone()),
                    src_t,
                    tgt_t,
                ]);
            }
            continue;
        }
        if langs.contains(&r) {
            continue;
        }
        if r == 0 {
            refsets_without_concept += 1;
            continue;
        }

        let raw_types: Vec<char> = get_refs(d.refs, e.field_types)?
            .into_iter()
            .map(|t| char::from_u32(t).unwrap_or('s'))
            .collect();
        let raw_names: Vec<String> = get_refs(d.refs, e.field_names)?
            .into_iter()
            .map(|s| get_string(d.strings, s))
            .collect::<Result<Vec<_>>>()?;
        let col_names: Vec<String> = if raw_names.len() == raw_types.len() {
            raw_names
        } else {
            (0..raw_types.len())
                .map(|j| format!("field{}", j + 1))
                .collect()
        };

        for x in get_members(d.ref_set_members, e.members_by_ref)? {
            if x.kind != 0 && x.kind != 1 {
                other_refset_rows_skipped += 1;
                continue;
            }
            let subject_id: u32 = if x.kind == 0 {
                id_of[idx.ord(x.ref_off)?]
            } else {
                let ref_o = x.ref_off as usize;
                if ref_o + DESC_SIZE > dbuf.len() {
                    refset_rows_unknown += 1;
                    continue;
                }
                let d_id = u64_le(dbuf, ref_o + 5);
                if let Some(&iid) = desc_item_id.get(&d_id) {
                    refset_rows_on_descs += 1;
                    iid
                } else {
                    refset_rows_unknown += 1;
                    continue;
                }
            };

            let (rel_pid, own_cols) = if let Some(existing) = refset_defs.get(&r_u64) {
                (existing.0, existing.1.clone())
            } else {
                let first_c = raw_types.iter().position(|&t| t == 'c');
                let mut fields_json = vec![
                    json!({"name": "effectiveTime", "type": "t"}),
                    json!({"name": "moduleId", "type": "c"}),
                ];
                let mut own_defs = Vec::with_capacity(raw_types.len());
                for (j, (&ct, cname)) in raw_types.iter().zip(col_names.iter()).enumerate() {
                    let is_target = first_c == Some(j);
                    let ts = ct.to_string();
                    if is_target {
                        fields_json.push(json!({"name": cname, "type": ts, "target": true}));
                    } else {
                        fields_json.push(json!({"name": cname, "type": ts}));
                    }
                    own_defs.push(ColDef {
                        col_type: ct,
                        is_target,
                    });
                }
                let rc = &idx.codes[r];
                let p = push_property(
                    &mut w.properties,
                    PropertySpec::new(rc, "record")
                        .uri(format!("{SCT}/{rc}"))
                        .concept_id(id_of[r] as i64)
                        .refinable(false)
                        .wildcard(false)
                        .fields(&Value::Array(fields_json)),
                );
                refset_defs.insert(r_u64, (p, own_defs.clone()));
                (p, own_defs)
            };

            let vals = if !raw_types.is_empty() {
                Some(decode_field_values(
                    d.refs,
                    d.strings,
                    cbuf,
                    dbuf,
                    &idx.codes,
                    x.values,
                    own_cols.len(),
                    &mut unknown_field_values,
                )?)
            } else {
                None
            };

            let mut fields: Vec<Value> = Vec::with_capacity(2 + own_cols.len());
            let time_val = x
                .date
                .and_then(|days| format_date_days(days, shift))
                .and_then(|s| s.parse::<i64>().ok())
                .map(|n| Value::Number(n.into()))
                .unwrap_or(Value::Null);
            let mod_val = match x.module {
                Some(m_off) => {
                    let m_ord = idx.ord(m_off)?;
                    Value::Number((id_of[m_ord] as i64).into())
                }
                None => Value::Null,
            };
            fields.push(time_val);
            fields.push(mod_val);

            let mut target_id: Option<i64> = None;
            let mut tail: Option<Value> = None;
            let has_target_col = own_cols.iter().any(|c| c.is_target);

            for (j, col) in own_cols.iter().enumerate() {
                let v_opt = vals.as_ref().and_then(|vs| vs.get(j));
                let (val_json, resolved_node) = match v_opt {
                    None => (Value::Null, None),
                    Some(v) => match col.col_type {
                        'c' => {
                            if v.is_empty() {
                                (Value::String(String::new()), None)
                            } else if let Ok(u) = v.parse::<u64>() {
                                if let Some(&co) = idx.ord_of.get(&u) {
                                    let nid = id_of[co] as i64;
                                    (Value::Number(nid.into()), Some(nid))
                                } else if let Some(&iid) = desc_item_id.get(&u) {
                                    let nid = iid as i64;
                                    (Value::Number(nid.into()), Some(nid))
                                } else {
                                    (Value::String(v.clone()), None)
                                }
                            } else {
                                (Value::String(v.clone()), None)
                            }
                        }
                        'i' => {
                            if v.is_empty() {
                                (Value::Null, None)
                            } else if let Ok(i) = v.parse::<i64>() {
                                (Value::Number(i.into()), None)
                            } else if let Ok(f) = v.parse::<f64>()
                                && let Some(num) = serde_json::Number::from_f64(f)
                            {
                                (Value::Number(num), None)
                            } else {
                                (Value::Null, None)
                            }
                        }
                        _ => (Value::String(v.clone()), None),
                    },
                };
                if col.is_target {
                    if let Some(nid) = resolved_node {
                        target_id = Some(nid);
                    } else {
                        tail = Some(val_json);
                        refset_targets_not_nodes += 1;
                    }
                } else {
                    fields.push(val_json);
                }
            }
            if target_id.is_none() && has_target_col {
                fields.push(tail.unwrap_or(Value::Null));
            }

            let seq = relation_seq.entry(rel_pid).or_insert(0);
            let cur_seq = *seq;
            *seq += 1;
            let fields_str =
                serde_json::to_string(&Value::Array(fields)).map_err(|e| e.to_string())?;
            ins_rec
                .execute(params![
                    rel_pid,
                    subject_id as i64,
                    cur_seq,
                    target_id,
                    &fields_str,
                ])
                .map_err(|e| e.to_string())?;
            refset_rows_written += 1;
        }
    }

    Ok(RefsetWriteResult {
        unknown_field_values,
        refsets_without_concept,
        other_refset_rows_skipped,
        refset_rows_written,
        refset_rows_on_descs,
        refset_rows_unknown,
        refset_targets_not_nodes,
        module_dependencies,
    })
}

/// Optional description metadata properties (`ecl-00341`), appended after all standard
/// properties so every existing property ID matches upstream JS builds 1-for-1.
fn write_description_metadata(
    w: &mut Writer,
    desc_module_rows: Vec<(u32, u32)>,
    desc_time_rows: Vec<(u32, u16)>,
    shift: i64,
) -> Result<()> {
    let desc_module_pid = w.add_property(
        PropertySpec::new("descModuleId", "link")
            .filterable(false)
            .refinable(false)
            .by_target(false)
            .wildcard(false),
    );
    let desc_time_pid = w.add_property(
        PropertySpec::new("descEffectiveTime", "literal")
            .fhir_type("string")
            .filterable(false)
            .refinable(false)
            .wildcard(false),
    );
    let mut ins_link =
        w.db.prepare("INSERT OR IGNORE INTO link VALUES (?1, ?2, 0, ?3, 1, NULL)")
            .map_err(|e| e.to_string())?;
    for (item_id, mod_cid) in desc_module_rows {
        ins_link
            .execute(params![item_id as i64, desc_module_pid, mod_cid as i64])
            .map_err(|e| e.to_string())?;
    }
    let mut ins_lit =
        w.db.prepare("INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) VALUES (?1, ?2, 0, ?3, 1)")
            .map_err(|e| e.to_string())?;
    for (item_id, date_days) in desc_time_rows {
        if let Some(yyyymmdd) = format_date_days(date_days, shift) {
            ins_lit
                .execute(params![item_id as i64, desc_time_pid, &yyyymmdd])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Derived index 1: SNOMED walk order (exact port of orders.js snomedWalk)
// ---------------------------------------------------------------------------

fn compute_snomed_walk(
    db: &Connection,
    n: usize,
    active_count: usize,
    is_a_pid: i64,
    code_by_id: &[String],
) -> Result<(Vec<u32>, usize)> {
    // Concept IDs 1..=n sorted by numeric SCTID (length then lexical)
    let mut by_code: Vec<u32> = (1..=n as u32).collect();
    by_code.sort_unstable_by(|&a, &b| {
        let ca = &code_by_id[a as usize];
        let cb = &code_by_id[b as usize];
        ca.len().cmp(&cb.len()).then_with(|| ca.cmp(cb))
    });

    // Active group-0 is-a links (parent, child) in (target_id, seq, subject_id) order
    let pairs: Vec<(u32, u32)> = {
        let mut stmt = db
            .prepare(
                "SELECT target_id, subject_id FROM link \
                 WHERE property_id = ?1 AND active = 1 AND group_id = 0 \
                   AND subject_id <= ?2 AND target_id <= ?2 \
                 ORDER BY target_id, coalesce(seq, 0), subject_id",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_map(params![is_a_pid, n as i64], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };

    // Any concept with ANY is-a link (active or inactive, any group) is not a root
    let mut has_parent = vec![false; n + 1];
    {
        let mut stmt = db
            .prepare(
                "SELECT DISTINCT subject_id FROM link \
                 WHERE property_id = ?1 AND subject_id <= ?2 AND target_id <= ?2",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query(params![is_a_pid, n as i64])
            .map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let sid: u32 = r.get(0).map_err(|e| e.to_string())?;
            has_parent[sid as usize] = true;
        }
    }

    let mut start = vec![0usize; n + 2];
    for &(t, _) in &pairs {
        start[t as usize + 1] += 1;
    }
    for i in 1..=n + 1 {
        start[i] += start[i - 1];
    }
    let mut kids = vec![0u32; pairs.len()];
    let mut fill = start.clone();
    for &(t, c) in &pairs {
        let pos = fill[t as usize];
        kids[pos] = c;
        fill[t as usize] = pos + 1;
    }

    let mut out = Vec::with_capacity(n);
    let mut seen = vec![false; n + 1];
    let mut stack: Vec<u32> = Vec::with_capacity(64);
    let act_limit = active_count as u32;

    for &id in &by_code {
        if id > act_limit || has_parent[id as usize] {
            continue;
        }
        stack.push(id);
        while let Some(c) = stack.pop() {
            if seen[c as usize] {
                continue;
            }
            seen[c as usize] = true;
            out.push(c);
            let lo = start[c as usize];
            let hi = start[c as usize + 1];
            for j in (lo..hi).rev() {
                let kid = kids[j];
                if !seen[kid as usize] {
                    stack.push(kid);
                }
            }
        }
    }
    let reached = out.len();
    for &id in &by_code {
        if !seen[id as usize] {
            out.push(id);
        }
    }
    Ok((out, reached))
}

fn write_normal_forms(
    w: &mut Writer,
    n_c: usize,
    active_count: usize,
    is_a_pid: i64,
    link_attr_cid_by_pid: &HashMap<i64, u32>,
    code_by_id: &[String],
    is_primitive: &[bool],
) -> Result<Value> {
    let t_nf = Instant::now();
    let mut nf_builder = NormalFormBuilder::new(
        &w.db,
        n_c,
        is_a_pid,
        link_attr_cid_by_pid,
        code_by_id,
        is_primitive,
    )?;
    let mut nf_entries: Vec<(String, u32)> = Vec::new();
    let mut failed = 0usize;
    let mut render_buf = String::with_capacity(128);
    for cid in 1..=active_count as u32 {
        if is_primitive[cid as usize] {
            continue;
        }
        match nf_builder.create_normal_form(cid) {
            Ok(expr) => {
                render_buf.clear();
                expr.render_minimal(code_by_id, &mut render_buf);
                if render_buf != code_by_id[cid as usize] {
                    nf_entries.push((render_buf.clone(), cid));
                }
            }
            Err(_) => {
                failed += 1;
            }
        }
    }
    let written = w.write_keys(
        "normalForm",
        nf_entries.iter().map(|(k, id)| (k.as_str(), *id)),
    )?;
    let seconds = (t_nf.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
    let stats = json!({
        "written": written,
        "failed": failed,
        "seconds": seconds,
    });
    w.set_meta("ix.ix_key.normalForm.stats", stats.to_string());
    Ok(stats)
}

/// Convert a FHIRsmith SNOMED CT binary `.cache` file (v16–v21) into a `tx-terminology/1` SQLite DB.
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    name_override: Option<&str>,
    opts: &SnomedOptions,
) -> Result<Value> {
    let t_start = Instant::now();
    let raw_bytes = std::fs::read(source).map_err(|e| format!("read {}: {e}", source.display()))?;
    let d = parse_cache(&raw_bytes, source)?;
    let cache_version = d.cache_version.clone();
    let version_uri = d.version_uri.clone();
    let (edition, version) = parse_version_uri(&version_uri)?;

    let n_d = d.desc.len() / DESC_SIZE;
    let n_r = d.rel.len() / REL_SIZE;

    // 1. Decode concept codes and build lookup map
    let idx = decode_concepts(d.concept)?;
    let n_c = idx.n_c;

    // 2. Date shift detection ('auto': +1 day for caches built east of UTC before upstream b082f98)
    let shift = detect_date_shift(d.concept, n_c, &version)?;

    // 3. Parse refset index and check known defects of older cache vintages
    let refsets = parse_refset_index(d.ref_set_index, d.has_langs);
    let warnings = validate_cache(&d, &idx, &refsets, &edition, shift, source, opts.force)?;

    let display_refsets: Vec<&'static str> = display_refsets_for(&edition)
        .iter()
        .copied()
        .filter(|r| {
            r.parse::<u64>()
                .ok()
                .is_some_and(|u| idx.ord_of.contains_key(&u))
        })
        .collect();
    let display_refset_u64: Vec<u64> = display_refsets
        .iter()
        .map(|r| r.parse::<u64>().unwrap())
        .collect();

    let def_byte = cache_default_language(&d, &refsets);
    let default_lang = if def_byte != 1 {
        language_code(def_byte).unwrap_or("en-US")
    } else {
        "en-US"
    };

    // 4. Resolve destination path
    let dest = resolve_dest(dest_dir_or_file, name_override, &edition, &version);
    check_dest_overwrite(&dest)?;

    // 5. Collect active is-a edges and compute active-first concept numbering
    let (order, id_of, active_count) = number_snomed_concepts(d.rel, n_r, &idx)?;

    let mut code_by_id = vec![String::new(); n_c + 1];
    let mut is_primitive = vec![false; n_c + 1];
    let has_prim_concept = idx.ord_of.contains_key(&PRIMITIVE_U64);
    for (k, &orig_ord_u32) in order.iter().enumerate() {
        let orig_ord = orig_ord_u32 as usize;
        let cid = k + 1;
        code_by_id[cid] = idx.codes[orig_ord].clone();
        is_primitive[cid] = has_prim_concept
            && (d.concept[orig_ord * CONCEPT_SIZE + 8] & MASK_CONCEPT_PRIMITIVE) != 0;
    }

    // 6. Decode language refsets (before descriptions, for display + preferred + rank)
    let lang_scan = decode_language_refsets(&d, &idx, &refsets, &display_refset_u64)?;

    // 7. Scan descriptions: displays, item_use codings, item ID ordering
    let desc_scan = scan_descriptions(&d, &idx, &id_of, display_refsets.len(), &lang_scan)?;
    let n_kept_descs = desc_scan.n_kept_descs;

    // 8. Open Writer and write code_system, meta, item_use, concept, concept metadata, and items
    let mut w = Writer::create(&dest)?;
    let core = write_concepts_and_items(
        &mut w,
        &d,
        source,
        &edition,
        &version,
        default_lang,
        &display_refsets,
        shift,
        &idx,
        &order,
        &id_of,
        active_count,
        &lang_scan,
        &desc_scan,
    )?;

    let LangRefsetScan {
        langs,
        lang_refset_codes,
        lang_rows,
        ..
    } = lang_scan;
    let desc_item_id = desc_scan.desc_item_id;
    drop(desc_scan.descs_by_item_order);
    drop(desc_scan.kept_desc_use);
    drop(desc_scan.last_def_k);
    drop(desc_scan.concept_display);

    // 9. Relationships & concrete values (v19+)
    let rels = write_relationships_and_concrete_values(&mut w, &d, &idx, &id_of, core.is_a_pid)?;

    // 10. Language refset records
    let mut relation_seq: HashMap<i64, i64> = HashMap::new();
    let (lang_rows_written, lang_rows_skipped) = write_language_refset_records(
        &mut w,
        &idx,
        &id_of,
        &desc_item_id,
        lang_rows,
        &mut relation_seq,
    )?;

    // 11. Alternate identifiers (v18+)
    let identifiers_count = write_identifiers(&mut w, &d.identifiers, &idx, &id_of)?;

    // 12. Non-language refsets and module dependencies
    let refset_stats = write_non_language_refsets(
        &mut w,
        &d,
        &idx,
        &id_of,
        &refsets,
        &langs,
        &desc_item_id,
        shift,
        &mut relation_seq,
    )?;
    drop(desc_item_id);
    // Free the raw .cache buffer (up to ~1.8 GB for UK edition) before writing optional
    // description metadata, walk, normalForm, and SQLite index/VACUUM passes.
    drop(d);
    drop(raw_bytes);

    write_description_metadata(&mut w, core.desc_module_rows, core.desc_time_rows, shift)?;

    if !refset_stats.module_dependencies.is_empty() {
        w.set_meta(
            "moduleDependencies",
            serde_json::to_string(&refset_stats.module_dependencies).map_err(|e| e.to_string())?,
        );
    }

    // 13. Derived-by-importer index 1: `ix_order` `"walk"`
    let t_walk = Instant::now();
    let (walk, walk_reached) =
        compute_snomed_walk(&w.db, n_c, active_count, core.is_a_pid, &code_by_id)?;
    w.write_order("walk", &walk, Some(walk_reached))?;
    let walk_secs = t_walk.elapsed().as_secs_f64();

    // 14. Derived-by-importer index 2: `ix_key` `"normalForm"`
    let nf_summary = if opts.normal_forms {
        Some(write_normal_forms(
            &mut w,
            n_c,
            active_count,
            core.is_a_pid,
            &rels.link_attr_cid_by_pid,
            &code_by_id,
            &is_primitive,
        )?)
    } else {
        None
    };

    // 15. Finalize (properties, fact indexes, meta, ix_* indexes, ANALYZE, VACUUM, integrity check)
    let importer_stats = json!({
        "cacheVersion": cache_version,
        "dateShiftDays": shift,
        "cacheWarnings": warnings,
        "conceptsWithoutModule": core.concepts_without_module,
        "unknownFieldValues": refset_stats.unknown_field_values,
        "refsetsWithoutConcept": refset_stats.refsets_without_concept,
        "otherRefsetRowsSkipped": refset_stats.other_refset_rows_skipped,
        "languageRefsets": lang_refset_codes,
        "languageRows": lang_rows_written,
        "languageRowsSkipped": lang_rows_skipped,
        "descriptions": n_d,
        "relationships": rels.rel_count,
        "relationshipsSkipped": 0,
        "concreteTypeLinks": rels.concrete_type_links_count,
        "concreteValues": rels.concrete_values_count,
        "identifiers": identifiers_count,
        "refsetRows": refset_stats.refset_rows_written,
        "refsetRowsOnDescriptions": refset_stats.refset_rows_on_descs,
        "refsetRowsUnknown": refset_stats.refset_rows_unknown,
        "refsetTargetsNotNodes": refset_stats.refset_targets_not_nodes,
        "moduleDependencies": refset_stats.module_dependencies.len(),
    });

    // the semantic tag of each concept, as data (the last property: earlier ids unchanged)
    let tag_pid = w.add_property(semantic_tag_property());
    write_semantic_tags(&w.db, tag_pid)?;
    let sources = vec![source_info(source)?];
    {
        let version: String =
            w.db.query_row("SELECT version FROM code_system WHERE served=1", [], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        w.merge_resource(crate::importers::system_resource(SCT, &version))?;
    }
    w.set_rules(catalog_rule);
    crate::importers::write_use_roles(&w.db, SCT)?;
    let finish_info = w.finish("sct-v2-from-cache", &sources, &importer_stats)?;

    let out = json!({
        "path": dest.to_string_lossy(),
        "system": SCT,
        "version": version_uri,
        "edition": edition,
        "cacheVersion": cache_version,
        "concepts": n_c,
        "activeConcepts": active_count,
        "items": n_kept_descs,
        "walk": {
            "reached": walk_reached,
            "seconds": (walk_secs * 1000.0).round() / 1000.0,
        },
        "normalForms": nf_summary,
        "stats": importer_stats,
        "indexes": finish_info["indexes"],
        "fileBytes": finish_info["fileBytes"],
        "seconds": (t_start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
    });
    Ok(out)
}

/// Fuzz entry point for SNOMED CT `.cache` binary decoding, full conversion, and text/RF2 helpers.
pub(crate) fn fuzz_snomed_cache(data: &[u8]) {
    // 1. Exercise text/URI/concrete/date/semantic-tag helpers on UTF-8 slices.
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = edition_name(text);
        let _ = parse_version_uri(text);
        let _ = iso_date(text);
        let _ = resource_fields(text);
        let cv = parse_concrete(text);
        for ty in ["decimal", "integer", "boolean", "string"] {
            let _ = typed_literal_sql(ty, cv.value, "fuzz");
        }
        let _ = catalog_rule(text, "link");
        let _ = catalog_rule(text, "literal");
        let _ = catalog_rule(text, "both");
        let _ = catalog_rule(text, "identifier");

        // Exercise RF2-like TSV rows (tab-separated fields) against concrete/date/tag helpers.
        if text.contains('\t') {
            for line in text.lines().take(64) {
                let mut cols = line.split('\t');
                let id_col = cols.next().unwrap_or("");
                let eff_col = cols.next().unwrap_or("");
                let _ = iso_date(eff_col);
                let _ = edition_name(id_col);
                for field in cols.take(8) {
                    let parsed = parse_concrete(field);
                    let _ = typed_literal_sql(parsed.fhir_type, parsed.value, "rf2");
                }
            }
        }
    }

    // 2. Direct binary `.cache` section parser + low-level decoders.
    let src_virtual = Path::new("fuzz.cache");
    let Ok(d) = parse_cache(data, src_virtual) else {
        return;
    };

    let n_c = d.concept.len() / CONCEPT_SIZE;
    let codes: Vec<String> = (0..n_c)
        .map(|k| u64_le(d.concept, k * CONCEPT_SIZE).to_string())
        .collect();
    let refsets = parse_refset_index(d.ref_set_index, d.has_langs);
    let _ = cache_default_language(&d, &refsets);
    for e in refsets.iter().take(16) {
        let _ = get_string(d.strings, e.name);
        let _ = get_refs(d.refs, e.field_types);
        let _ = get_refs(d.refs, e.field_names);
        let _ = get_member_count(d.ref_set_members, e.members_by_ref);
        if let Ok(members) = get_members(d.ref_set_members, e.members_by_ref) {
            let mut unk = 0usize;
            for m in members.iter().take(16) {
                let _ = decode_field_values(
                    d.refs, d.strings, d.concept, d.desc, &codes, m.values, 16, &mut unk,
                );
            }
        }
    }

    // 3. Full `.cache` -> `tx-terminology/1` conversion when header + version URI parse.
    if parse_version_uri(&d.version_uri).is_err() {
        return;
    }

    thread_local! {
        static FUZZ_SCT: std::cell::RefCell<Option<(PathBuf, PathBuf, PathBuf)>> =
            const { std::cell::RefCell::new(None) };
    }
    let (src_path, dest_path) = FUZZ_SCT.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((_, s, d)) = guard.as_ref() {
            return (s.clone(), d.clone());
        }
        let base = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!(
            "fsn-sct-fuzz-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let s = dir.join("in.cache");
        let d = dir.join("out.db");
        *guard = Some((dir, s.clone(), d.clone()));
        (s, d)
    });

    if std::fs::write(&src_path, data).is_err() {
        return;
    }
    crate::writer::with_overwrite_policy(true, || {
        let _ = convert(
            &src_path,
            &dest_path,
            None,
            &SnomedOptions {
                normal_forms: true,
                force: true,
            },
        );
        let _ = convert(
            &src_path,
            &dest_path,
            None,
            &SnomedOptions {
                normal_forms: false,
                force: false,
            },
        );
    });
}
