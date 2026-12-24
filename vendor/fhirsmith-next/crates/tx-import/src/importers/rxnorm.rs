//! Pure-Rust FHIRsmith RxNorm (`rxnorm_*.db`) -> `tx-terminology/1` edition importer,
//! including atom-level `AUI:` relationships (`include_atoms = true`).
//!
//! Direct Rust port of `import-rxnorm-v2.module.js`, adapted to read FHIRsmith's
//! `rxnorm_*.db` SQLite tables (`RXNCONSO`, `RXNREL`, `RXNSTY`, `RXNATOMARCHIVE`, `RXNSAB`).

use super::sql_util::{compare_codes, is_all_digits, number_concepts, push_property};
use crate::writer::{
    PropertySpec, Result, Writer, check_dest_overwrite, id_value, open_readonly, source_info,
};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
const EQ_IN: &[&str] = &["=", "in"];

const REQUIRED_TABLES: &[&str] = &["RXNCONSO", "RXNREL", "RXNSTY"];

const TTY_RANK: &[&str] = &[
    "IN", "PIN", "MIN", "BN", "DF", "DFG", "SCDC", "SCDF", "SCDFP", "SCDG", "SCDGP", "SCD", "SBDC",
    "SBDF", "SBDFP", "SBDG", "SBD", "GPCK", "BPCK", "PSN", "SY", "TMSY", "ET",
];

fn tty_rank_of(tty: &str) -> u8 {
    TTY_RANK
        .iter()
        .position(|&t| t == tty)
        .unwrap_or(TTY_RANK.len()) as u8
}

fn display_rank(tty: &str) -> u8 {
    match tty {
        "PSN" => 1,
        "ET" => 2,
        "TMSY" => 3,
        "SY" => 4,
        _ => 0,
    }
}

fn is_towards_ingredient(rela: &str) -> bool {
    matches!(
        rela,
        "has_ingredient"
            | "has_precise_ingredient"
            | "has_ingredients"
            | "tradename_of"
            | "consists_of"
            | "isa"
            | "has_part"
            | "contains"
            | "form_of"
            | "quantified_form_of"
    )
}

fn resolve_dest(dest_dir_or_file: &Path, version: &str, name_override: Option<&str>) -> PathBuf {
    let looks_like_db = dest_dir_or_file.extension().and_then(|e| e.to_str()) == Some("db")
        && !dest_dir_or_file.is_dir();
    if looks_like_db {
        return dest_dir_or_file.to_path_buf();
    }
    let filename = match name_override {
        Some(n) if !n.is_empty() => {
            if n.ends_with(".db") {
                n.to_owned()
            } else {
                format!("{n}.db")
            }
        }
        _ => format!("rxnorm-{version}.db"),
    };
    dest_dir_or_file.join(filename)
}

/// Derive the RxNorm version (`MMDDYYYY`, e.g. `03022026`):
/// 1. `version_override` if provided
/// 2. `RXNVer.version` if `RXNVer` table exists (matching `cs-rxnorm.js`)
/// 3. `RXNSAB` (`RSAB = 'RXNORM'`): `SVER` (e.g. `20AA_260302F` -> `03022026`) or `SCIT` (`2026_03_02` -> `03022026`)
/// 4. Filename fallback matching `cs-rxnorm.js` (`rxnorm_03022026.db` -> `03022026`).
fn derive_version(
    src: &Connection,
    tables: &HashSet<String>,
    source: &Path,
    version_override: Option<&str>,
) -> Result<String> {
    if let Some(v) = version_override.map(str::trim).filter(|v| !v.is_empty()) {
        return Ok(v.to_owned());
    }

    if tables.contains("RXNVer")
        && let Some(v) = src
            .query_row("SELECT version FROM RXNVer LIMIT 1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|e| e.to_string())?
    {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }

    if tables.contains("RXNSAB")
        && let Some((sver, scit)) = src
            .query_row(
                "SELECT SVER, SCIT FROM RXNSAB WHERE RSAB = 'RXNORM' LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?
    {
        if let Some(sv) = sver.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            // e.g. 20AA_260302F -> MMDD20YY = 03022026
            let re_yymmdd = Regex::new(r"_(\d{2})(\d{2})(\d{2})[A-Za-z]?$").unwrap();
            if let Some(caps) = re_yymmdd.captures(sv) {
                let yy = &caps[1];
                let mm: u32 = caps[2].parse().unwrap_or(0);
                let dd: u32 = caps[3].parse().unwrap_or(0);
                if (1..=12).contains(&mm) && (1..=31).contains(&dd) {
                    return Ok(format!("{mm:02}{dd:02}20{yy}"));
                }
            }
            if sv.len() == 8 && is_all_digits(sv) {
                return Ok(sv.to_owned());
            }
        }
        if let Some(sc) = scit.as_deref() {
            let re_ymd = Regex::new(r"(\d{4})_(\d{2})_(\d{2})").unwrap();
            if let Some(caps) = re_ymd.captures(sc) {
                let yyyy = &caps[1];
                let mm: u32 = caps[2].parse().unwrap_or(0);
                let dd: u32 = caps[3].parse().unwrap_or(0);
                if (1..=12).contains(&mm) && (1..=31).contains(&dd) {
                    return Ok(format!("{mm:02}{dd:02}{yyyy}"));
                }
            }
        }
    }

    // Fallback: extract trailing numeric segment before `.db` (matching cs-rxnorm.js #readVersion).
    if let Some(path_str) = source.to_str()
        && let Some(before_db) = path_str.split(".db").next()
    {
        let mut d = before_db;
        if let Some(pos) = d.rfind('_') {
            d = &d[pos + 1..];
        }
        if let Some(pos) = d.rfind('-') {
            d = &d[..pos];
        }
        if is_all_digits(d) {
            return Ok(d.to_owned());
        }
    }

    Err(format!(
        "cannot determine RxNorm version from RXNVer/RXNSAB/filename; pass version override: {}",
        source.display()
    ))
}

/// Compact `RXAUI -> concept_id` lookup map (zero per-entry heap allocation for numeric RXAUIs).
struct AtomMap {
    numeric: HashMap<u64, u32>,
    text: HashMap<String, u32>,
}

impl AtomMap {
    fn new() -> Self {
        Self {
            numeric: HashMap::new(),
            text: HashMap::new(),
        }
    }

    fn insert(&mut self, aui: &str, cid: u32) {
        if let Ok(n) = aui.parse::<u64>()
            && (!aui.starts_with('0') || aui == "0")
        {
            self.numeric.insert(n, cid);
        } else {
            self.text.insert(aui.to_owned(), cid);
        }
    }

    fn remove(&mut self, aui: &str) {
        if let Ok(n) = aui.parse::<u64>()
            && (!aui.starts_with('0') || aui == "0")
        {
            self.numeric.remove(&n);
        } else {
            self.text.remove(aui);
        }
    }

    fn get(&self, aui: &str) -> Option<u32> {
        if let Ok(n) = aui.parse::<u64>()
            && (!aui.starts_with('0') || aui == "0")
        {
            self.numeric.get(&n).copied()
        } else {
            self.text.get(aui).copied()
        }
    }
}

/// meta `ix.ix_word.names`: the names the word index of this system holds.
pub const WORD_NAMES: &str =
    r#"{"items":{"designations":true,"conceptsWith":"SUPPRESS","language":"en"}}"#;

/// Convert a FHIRsmith RxNorm SQLite database (`rxnorm_*.db`) into a `tx-terminology/1` edition.
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    version_override: Option<&str>,
    name_override: Option<&str>,
    include_atoms: bool,
) -> Result<Value> {
    let t0 = Instant::now();
    let src = open_readonly(source)?;

    let tables: HashSet<String> = {
        let mut stmt = src
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(|e| e.to_string())?
    };
    for &t in REQUIRED_TABLES {
        if !tables.contains(t) {
            return Err(format!(
                "not a FHIRsmith RxNorm db (no {t} table): {}",
                source.display()
            ));
        }
    }

    let version = derive_version(&src, &tables, source, version_override)?;
    let release_date: Option<String> = if version.len() == 8 && is_all_digits(&version) {
        Some(format!(
            "{}-{}-{}",
            &version[4..8],
            &version[0..2],
            &version[2..4]
        ))
    } else {
        None
    };

    let dest = resolve_dest(dest_dir_or_file, &version, name_override);
    check_dest_overwrite(&dest)?;
    let src_info = source_info(source)?;

    // Pass 1: Discover all served concepts (live RXNCONSO SAB='RXNORM', then archived-only
    // RXNATOMARCHIVE SAB='RXNORM'), compute display, active flag, TTY rank, and ordering keys.
    let mut codes: Vec<String> = Vec::new();
    let mut active: Vec<bool> = Vec::new();
    let mut display: Vec<Option<String>> = Vec::new();
    let mut tty_rank: Vec<u8> = Vec::new();
    let mut cui_to_idx: HashMap<String, u32> = HashMap::new();

    // Live concepts from RXNCONSO WHERE SAB = 'RXNORM'.
    let mut obsolete_concepts = 0u64;
    {
        let mut shown: Vec<Option<(u8, String)>> = Vec::new();
        let mut stmt = src
            .prepare("SELECT RXCUI, TTY, STR, SUPPRESS FROM RXNCONSO WHERE SAB = 'RXNORM'")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let cui: String = r.get(0).map_err(|e| e.to_string())?;
            let tty: String = r.get(1).map_err(|e| e.to_string())?;
            let raw_str: String = r.get(2).map_err(|e| e.to_string())?;
            let sup: Option<String> = r.get(3).map_err(|e| e.to_string())?;
            let str_trimmed = raw_str.trim();

            let idx = if let Some(&i) = cui_to_idx.get(&cui) {
                i as usize
            } else {
                let i = codes.len();
                cui_to_idx.insert(cui.clone(), i as u32);
                codes.push(cui);
                active.push(true);
                display.push(None);
                tty_rank.push(TTY_RANK.len() as u8);
                shown.push(None);
                i
            };

            if tty != "SY" {
                let dr = display_rank(&tty);
                let replace = match &shown[idx] {
                    None => true,
                    Some((cur_dr, _)) => dr < *cur_dr,
                };
                if replace {
                    display[idx] = Some(str_trimmed.to_owned());
                    shown[idx] = Some((dr, sup.unwrap_or_default()));
                }
            }
            let rr = tty_rank_of(&tty);
            if rr < tty_rank[idx] {
                tty_rank[idx] = rr;
            }
        }

        for (idx, sh) in shown.into_iter().enumerate() {
            if let Some((_, sup)) = sh
                && sup == "O"
            {
                active[idx] = false;
                obsolete_concepts += 1;
            }
            if display[idx].is_none() {
                display[idx] = Some(codes[idx].clone());
            }
        }
    }

    let live_count = codes.len();

    // Archived-only concepts from RXNATOMARCHIVE WHERE SAB = 'RXNORM'.
    let mut archived_concepts = 0u64;
    if tables.contains("RXNATOMARCHIVE") {
        let mut arch_shown: HashMap<usize, u8> = HashMap::new();
        let mut stmt = src
            .prepare(
                "SELECT RXCUI, TTY, STR FROM RXNATOMARCHIVE \
                 WHERE SAB = 'RXNORM' AND RXCUI IS NOT NULL AND RXCUI <> ''",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let cui: String = r.get(0).map_err(|e| e.to_string())?;
            let tty: Option<String> = r.get(1).map_err(|e| e.to_string())?;
            let raw_str: String = r.get(2).map_err(|e| e.to_string())?;
            let tty_s = tty.as_deref().unwrap_or("");
            let str_trimmed = raw_str.trim();

            if let Some(&known) = cui_to_idx.get(&cui)
                && (known as usize) < live_count
            {
                continue; // still live: archive atoms are history
            }

            let idx = if let Some(&i) = cui_to_idx.get(&cui) {
                i as usize
            } else {
                let i = codes.len();
                cui_to_idx.insert(cui.clone(), i as u32);
                codes.push(cui);
                active.push(false);
                display.push(None);
                tty_rank.push(TTY_RANK.len() as u8);
                i
            };

            if tty_s != "SY" {
                let dr = display_rank(tty_s);
                let replace = arch_shown.get(&idx).is_none_or(|&cur| dr < cur);
                if replace {
                    arch_shown.insert(idx, dr);
                    display[idx] = Some(str_trimmed.to_owned());
                }
            }
        }
        for idx in live_count..codes.len() {
            if display[idx].is_none() {
                display[idx] = Some(codes[idx].clone());
            }
        }
        archived_concepts = (codes.len() - live_count) as u64;
    }

    let n = codes.len();

    // Pre-scan concept-level RXNREL (SAB = 'RXNORM', excluding atom rows with RXAUI1/RXAUI2)
    // to collect:
    // 1. `towards` edges for ingredient-group ordering keys
    // 2. `rels_of` (RELA -> first-seen list of RELs) to identify RELAs needing `RELA@REL` split
    let mut towards: Vec<(u32, u32)> = Vec::new();
    let mut rels_of: HashMap<String, Vec<String>> = HashMap::new();
    let mut rels_of_order: Vec<String> = Vec::new();
    {
        let mut stmt = src
            .prepare(
                "SELECT RXCUI1, REL, RXCUI2, RELA FROM RXNREL \
                 WHERE SAB = 'RXNORM' AND RXCUI1 IS NOT NULL AND RXCUI1 <> '' \
                 AND RXCUI2 IS NOT NULL AND RXCUI2 <> '' \
                 AND (RXAUI1 IS NULL OR RXAUI1 = '') \
                 AND (RXAUI2 IS NULL OR RXAUI2 = '')",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let cui1: String = r.get(0).map_err(|e| e.to_string())?;
            let rel: Option<String> = r.get(1).map_err(|e| e.to_string())?;
            let cui2: String = r.get(2).map_err(|e| e.to_string())?;
            let rela: Option<String> = r.get(3).map_err(|e| e.to_string())?;
            let (Some(&t), Some(&s)) = (cui_to_idx.get(&cui1), cui_to_idx.get(&cui2)) else {
                continue;
            };
            let rel_s = rel.as_deref().unwrap_or("");
            let rela_s = rela.as_deref().unwrap_or("");
            if !rela_s.is_empty() && !rel_s.is_empty() {
                if let Some(list) = rels_of.get_mut(rela_s) {
                    if !list.iter().any(|x| x == rel_s) {
                        list.push(rel_s.to_owned());
                    }
                } else {
                    rels_of_order.push(rela_s.to_owned());
                    rels_of.insert(rela_s.to_owned(), vec![rel_s.to_owned()]);
                }
            }
            if is_towards_ingredient(rela_s) {
                towards.push((s, t));
            }
        }
    }

    // Compute ordering keys (matching import-rxnorm-v2.module.js lines 261-281).
    let sort_key: Vec<u64> = {
        const NONE_GROUP: u32 = 1_000_000;
        let mut group = vec![NONE_GROUP; n];
        let mut ings: Vec<usize> = (0..n).filter(|&i| tty_rank[i] <= 2).collect();
        ings.sort_by(|&a, &b| {
            codes[a]
                .len()
                .cmp(&codes[b].len())
                .then_with(|| codes[a].cmp(&codes[b]))
        });
        for (k, i) in ings.into_iter().enumerate() {
            group[i] = k as u32;
        }
        for _ in 0..20 {
            let mut changed = 0usize;
            for &(s, t) in &towards {
                let su = s as usize;
                let tu = t as usize;
                if tty_rank[su] <= 2 {
                    continue;
                }
                if group[tu] < group[su] {
                    group[su] = group[tu];
                    changed += 1;
                }
            }
            if changed == 0 {
                break;
            }
        }
        (0..n)
            .map(|i| (tty_rank[i] as u64) * 2_000_000 + (group[i] as u64))
            .collect()
    };
    drop(towards);
    drop(tty_rank);
    drop(cui_to_idx);

    // Active-first dense numbering (no subsumption hierarchy in RxNorm).
    let (order, _id_of, active_count) = number_concepts(n, &active, &[], |a, b| {
        let (ai, bi) = (a as usize, b as usize);
        sort_key[ai]
            .cmp(&sort_key[bi])
            .then_with(|| compare_codes(&codes[ai], &codes[bi]))
    });
    drop(sort_key);

    // Map RXCUI -> (1-based concept_id, is_live).
    let mut cui_to_cid: HashMap<String, (u32, bool)> = HashMap::with_capacity(n);
    for (k, &idx) in order.iter().enumerate() {
        let idx = idx as usize;
        cui_to_cid.insert(codes[idx].clone(), ((k + 1) as u32, idx < live_count));
    }

    // Create output tx-terminology/1 database.
    let mut w = Writer::create(&dest)?;
    w.db.execute_batch("PRAGMA cache_size = -256000;")
        .map_err(|e| e.to_string())?;

    w.db.execute(
        "INSERT INTO code_system (cs_id, uri, version, name, title, description, release_date, \
         content, case_sensitive, hierarchy_meaning, default_language, compositional, served, \
         concept_count, active_count, resource) \
         VALUES (1, ?1, ?2, 'RxNorm', 'RxNorm', \
         'RxNorm normalized drug nomenclature (U.S. National Library of Medicine)', \
         ?3, 'complete', 1, NULL, 'en-US', NULL, 1, ?4, ?5, NULL)",
        params![
            RXNORM,
            &version,
            release_date.as_deref(),
            n as i64,
            active_count as i64
        ],
    )
    .map_err(|e| e.to_string())?;

    for (key, value) in meta() {
        w.set_meta(key, value);
    }

    // Core literal properties (IDs 1..4).
    let tty_pid = w.add_property(
        PropertySpec::new("TTY", "literal")
            .uri(format!("{RXNORM}/TTY"))
            .display("Term Type")
            .fhir_type("code")
            .filter_ops(EQ_IN),
    );
    let sab_pid = w.add_property(
        PropertySpec::new("SAB", "literal")
            .uri(format!("{RXNORM}/SAB"))
            .display("Source")
            .fhir_type("code")
            .filter_ops(EQ_IN),
    );
    let suppress_pid = w.add_property(
        PropertySpec::new("SUPPRESS", "literal")
            .uri(format!("{RXNORM}/SUPPRESS"))
            .display("Suppress flag")
            .fhir_type("code")
            .filterable(false),
    );
    let sty_pid = w.add_property(
        PropertySpec::new("STY", "literal")
            .uri(format!("{RXNORM}/STY"))
            .display("Semantic Type (TUI)")
            .fhir_type("code")
            .filter_ops(EQ_IN),
    );

    // Write concepts in 1..=N order, plus SAB='RXNORM' on every live concept.
    {
        let mut ins_concept =
            w.db.prepare(
                "INSERT INTO concept (id, cs_id, code, active, display) VALUES (?1, 1, ?2, ?3, ?4)",
            )
            .map_err(|e| e.to_string())?;
        let mut ins_lit =
            w.db.prepare(
                "INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) \
                 VALUES (?1, ?2, 0, ?3, 1)",
            )
            .map_err(|e| e.to_string())?;
        for (k, &idx) in order.iter().enumerate() {
            let idx = idx as usize;
            let cid = (k + 1) as i64;
            let disp = display[idx].as_deref().unwrap_or(&codes[idx]);
            ins_concept
                .execute(params![cid, &codes[idx], i64::from(active[idx]), disp])
                .map_err(|e| e.to_string())?;
            if idx < live_count {
                ins_lit
                    .execute(params![cid, sab_pid, "RXNORM"])
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    drop(codes);
    drop(active);
    drop(display);
    drop(order);

    // Item use registry (TTY -> use_id).
    let mut use_ids: HashMap<String, i64> = HashMap::new();
    let mut next_item_id = (n as i64) + 1;
    let mut item_count = 0u64;

    // Pass 2: Stream RXNCONSO -> items (SAB='RXNORM'), TTY/SUPPRESS/SAB literals (live concepts),
    // and atom_cui map (RXAUI -> cid across ALL SABs when include_atoms is true).
    let mut atom_cui = include_atoms.then(AtomMap::new);
    {
        let mut ins_use = w
            .db
            .prepare("INSERT INTO item_use (use_id, system, code, display) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        let mut ins_item =
            w.db.prepare(
                "INSERT INTO item (id, concept_id, kind, external_id, cs_id, language, use_id, \
                 text, active, preferred, rank) \
                 VALUES (?1, ?2, 0, ?3, 1, 'en-US', ?4, ?5, ?6, 0, NULL)",
            )
            .map_err(|e| e.to_string())?;
        let mut ins_lit =
            w.db.prepare(
                "INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) \
                 VALUES (?1, ?2, 0, ?3, 1)",
            )
            .map_err(|e| e.to_string())?;

        let mut stmt = src
            .prepare("SELECT RXCUI, RXAUI, SAB, TTY, STR, SUPPRESS FROM RXNCONSO")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let cui: String = r.get(0).map_err(|e| e.to_string())?;
            let aui: String = r.get(1).map_err(|e| e.to_string())?;
            let sab: String = r.get(2).map_err(|e| e.to_string())?;
            let tty: String = r.get(3).map_err(|e| e.to_string())?;
            let raw_str: String = r.get(4).map_err(|e| e.to_string())?;
            let sup: Option<String> = r.get(5).map_err(|e| e.to_string())?;

            let found = cui_to_cid.get(&cui).copied();
            if let Some(ref mut amap) = atom_cui {
                if let Some((cid, _)) = found {
                    amap.insert(&aui, cid);
                } else {
                    amap.remove(&aui);
                }
            }

            if sab != "RXNORM" {
                if let Some((cid, true)) = found
                    && !sab.is_empty()
                {
                    ins_lit
                        .execute(params![cid as i64, sab_pid, &sab])
                        .map_err(|e| e.to_string())?;
                }
                continue;
            }

            let Some((cid, _)) = found else {
                continue;
            };
            let text = raw_str.trim();
            if !text.is_empty() {
                let use_key = if tty.is_empty() {
                    "unknown"
                } else {
                    tty.as_str()
                };
                let use_id = if let Some(&u) = use_ids.get(use_key) {
                    u
                } else {
                    let u = (use_ids.len() + 1) as i64;
                    let disp = (!tty.is_empty()).then_some(tty.as_str());
                    ins_use
                        .execute(params![u, RXNORM, use_key, disp])
                        .map_err(|e| e.to_string())?;
                    use_ids.insert(use_key.to_owned(), u);
                    u
                };
                let ext = (!aui.is_empty()).then(|| id_value(&aui));
                ins_item
                    .execute(params![next_item_id, cid as i64, ext, use_id, text, 1i64])
                    .map_err(|e| e.to_string())?;
                next_item_id += 1;
                item_count += 1;
            }
            if !tty.is_empty() {
                ins_lit
                    .execute(params![cid as i64, tty_pid, &tty])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(s) = sup.as_deref().filter(|s| !s.is_empty()) {
                ins_lit
                    .execute(params![cid as i64, suppress_pid, s])
                    .map_err(|e| e.to_string())?;
            }
        }

        // Stream RXNATOMARCHIVE -> inactive items for archived-only concepts.
        if tables.contains("RXNATOMARCHIVE") {
            let mut stmt = src
                .prepare(
                    "SELECT RXAUI, STR, RXCUI, TTY FROM RXNATOMARCHIVE \
                     WHERE SAB = 'RXNORM' AND RXCUI IS NOT NULL AND RXCUI <> ''",
                )
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                let aui: String = r.get(0).map_err(|e| e.to_string())?;
                let raw_str: String = r.get(1).map_err(|e| e.to_string())?;
                let cui: String = r.get(2).map_err(|e| e.to_string())?;
                let tty: Option<String> = r.get(3).map_err(|e| e.to_string())?;
                let Some((cid, false)) = cui_to_cid.get(&cui).copied() else {
                    continue;
                };
                let text = raw_str.trim();
                if text.is_empty() {
                    continue;
                }
                let tty_s = tty.as_deref().unwrap_or("");
                let use_key = if tty_s.is_empty() { "unknown" } else { tty_s };
                let use_id = if let Some(&u) = use_ids.get(use_key) {
                    u
                } else {
                    let u = (use_ids.len() + 1) as i64;
                    let disp = (!tty_s.is_empty()).then_some(tty_s);
                    ins_use
                        .execute(params![u, RXNORM, use_key, disp])
                        .map_err(|e| e.to_string())?;
                    use_ids.insert(use_key.to_owned(), u);
                    u
                };
                let ext = (!aui.is_empty()).then(|| id_value(&aui));
                ins_item
                    .execute(params![next_item_id, cid as i64, ext, use_id, text, 0i64])
                    .map_err(|e| e.to_string())?;
                next_item_id += 1;
                item_count += 1;
            }
        }

        // Stream RXNSTY -> STY literals (all served concepts: live + archived).
        {
            let mut stmt = src
                .prepare("SELECT RXCUI, TUI FROM RXNSTY")
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                let cui: String = r.get(0).map_err(|e| e.to_string())?;
                let tui: Option<String> = r.get(1).map_err(|e| e.to_string())?;
                if let (Some((cid, _)), Some(t)) = (
                    cui_to_cid.get(&cui).copied(),
                    tui.as_deref().filter(|s| !s.is_empty()),
                ) {
                    ins_lit
                        .execute(params![cid as i64, sty_pid, t])
                        .map_err(|e| e.to_string())?;
                }
            }
        }
    }

    // Stream RXNREL once -> concept-level links (`link`) and atom-level identifiers (`identifier`).
    let mut prop_by_code: HashMap<String, i64> = HashMap::new();
    let mut members: Vec<(i64, i64)> = Vec::new();
    let mut union_parents: HashSet<i64> = HashSet::new();
    let mut names_rel: Vec<String> = Vec::new();
    let mut names_rel_seen: HashSet<String> = HashSet::new();
    let mut names_rela: Vec<String> = Vec::new();
    let mut names_rela_seen: HashSet<String> = HashSet::new();
    let mut qualified_props: Vec<String> = Vec::new();

    let mut rel_skipped = 0u64;
    let mut rel_qualified_links = 0u64;
    let mut atom_statements = 0u64;
    let mut atom_rows_skipped = 0u64;

    let get_or_add_rel =
        |props: &mut Vec<PropertySpec>, map: &mut HashMap<String, i64>, rel: &str| -> i64 {
            if let Some(&id) = map.get(rel) {
                return id;
            }
            let id = push_property(
                props,
                PropertySpec::new(rel, "link")
                    .uri(format!("{RXNORM}/{rel}"))
                    .display(rel)
                    .wildcard(false)
                    .filter_ops(EQ_IN),
            );
            map.insert(rel.to_owned(), id);
            id
        };

    let get_or_add_rela =
        |props: &mut Vec<PropertySpec>, map: &mut HashMap<String, i64>, rela: &str| -> i64 {
            if let Some(&id) = map.get(rela) {
                return id;
            }
            let id = push_property(
                props,
                PropertySpec::new(rela, "link")
                    .uri(format!("{RXNORM}/{rela}"))
                    .display(rela)
                    .wildcard(true)
                    .filter_ops(EQ_IN),
            );
            map.insert(rela.to_owned(), id);
            id
        };

    let get_or_add_atom_union =
        |props: &mut Vec<PropertySpec>, map: &mut HashMap<String, i64>, name: &str| -> i64 {
            let code = format!("AUI:{name}");
            if let Some(&id) = map.get(&code) {
                return id;
            }
            let id = push_property(
                props,
                PropertySpec::new(&code, "union")
                    .uri(format!("{RXNORM}/{name}"))
                    .display(format!("{name}, atom-level rows"))
                    .filterable(false),
            );
            map.insert(code, id);
            id
        };

    {
        let mut ins_link = w
            .db
            .prepare(
                "INSERT OR IGNORE INTO link (subject_id, property_id, group_id, target_id, active, seq) \
                 VALUES (?1, ?2, 0, ?3, 1, NULL)",
            )
            .map_err(|e| e.to_string())?;
        let mut ins_ident =
            w.db.prepare(
                "INSERT OR IGNORE INTO identifier (property_id, value, subject_id, resolves) \
                 VALUES (?1, ?2, ?3, 0)",
            )
            .map_err(|e| e.to_string())?;

        let mut stmt = src
            .prepare("SELECT RXCUI1, RXAUI1, REL, RXCUI2, RXAUI2, RELA, SAB FROM RXNREL")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let cui1: Option<String> = r.get(0).map_err(|e| e.to_string())?;
            let aui1: Option<String> = r.get(1).map_err(|e| e.to_string())?;
            let rel: Option<String> = r.get(2).map_err(|e| e.to_string())?;
            let cui2: Option<String> = r.get(3).map_err(|e| e.to_string())?;
            let aui2: Option<String> = r.get(4).map_err(|e| e.to_string())?;
            let rela: Option<String> = r.get(5).map_err(|e| e.to_string())?;
            let sab: String = r.get(6).map_err(|e| e.to_string())?;

            let rel_s = rel.as_deref().unwrap_or("");
            let rela_s = rela.as_deref().unwrap_or("");
            if !rel_s.is_empty() && names_rel_seen.insert(rel_s.to_owned()) {
                names_rel.push(rel_s.to_owned());
            }
            if !rela_s.is_empty() && names_rela_seen.insert(rela_s.to_owned()) {
                names_rela.push(rela_s.to_owned());
            }

            let aui1_s = aui1.as_deref().unwrap_or("");
            let aui2_s = aui2.as_deref().unwrap_or("");
            if !aui1_s.is_empty() || !aui2_s.is_empty() {
                // Atom-level row (any source): RXAUI1 -> concept owning RXAUI2.
                let Some(ref amap) = atom_cui else {
                    continue;
                };
                if aui1_s.is_empty() || aui2_s.is_empty() {
                    continue;
                }
                let Some(subject) = amap.get(aui2_s) else {
                    atom_rows_skipped += 1;
                    continue;
                };
                let pair_code = format!("AUI:{rel_s}:{rela_s}");
                let pid = if let Some(&id) = prop_by_code.get(&pair_code) {
                    id
                } else {
                    let uri_name = if !rela_s.is_empty() { rela_s } else { rel_s };
                    let id = push_property(
                        &mut w.properties,
                        PropertySpec::new(&pair_code, "identifier")
                            .uri(format!("{RXNORM}/{uri_name}"))
                            .display(format!(
                                "{rel_s} {rela_s}, atom-level rows (RXAUI1 -> the concept of RXAUI2)"
                            ))
                            .by_subject(false)
                            .filterable(false),
                    );
                    prop_by_code.insert(pair_code, id);
                    if !rel_s.is_empty() {
                        let u = get_or_add_atom_union(&mut w.properties, &mut prop_by_code, rel_s);
                        members.push((u, id));
                    }
                    if !rela_s.is_empty() {
                        let u = get_or_add_atom_union(&mut w.properties, &mut prop_by_code, rela_s);
                        members.push((u, id));
                    }
                    id
                };
                ins_ident
                    .execute(params![pid, id_value(aui1_s), subject as i64])
                    .map_err(|e| e.to_string())?;
                atom_statements += 1;
                continue;
            }

            // Concept-level row: SAB='RXNORM' and non-empty RXCUI1, RXCUI2.
            let cui1_s = cui1.as_deref().unwrap_or("");
            let cui2_s = cui2.as_deref().unwrap_or("");
            if sab != "RXNORM" || cui1_s.is_empty() || cui2_s.is_empty() {
                continue;
            }
            let (Some((t, _)), Some((s, _))) = (
                cui_to_cid.get(cui1_s).copied(),
                cui_to_cid.get(cui2_s).copied(),
            ) else {
                rel_skipped += 1;
                continue;
            };

            if !rela_s.is_empty() {
                let pid = get_or_add_rela(&mut w.properties, &mut prop_by_code, rela_s);
                ins_link
                    .execute(params![s as i64, pid, t as i64])
                    .map_err(|e| e.to_string())?;
                if !rel_s.is_empty() && rels_of.get(rela_s).is_some_and(|set| set.len() > 1) {
                    let qcode = format!("{rela_s}@{rel_s}");
                    let qid = if let Some(&id) = prop_by_code.get(&qcode) {
                        id
                    } else {
                        let id = push_property(
                            &mut w.properties,
                            PropertySpec::new(&qcode, "link")
                                .uri(format!("{RXNORM}/{rela_s}"))
                                .display(format!("{rela_s} (REL {rel_s})"))
                                .wildcard(false)
                                .filterable(false),
                        );
                        prop_by_code.insert(qcode.clone(), id);
                        qualified_props.push(qcode);
                        id
                    };
                    ins_link
                        .execute(params![s as i64, qid, t as i64])
                        .map_err(|e| e.to_string())?;
                    rel_qualified_links += 1;
                }
            } else if !rel_s.is_empty() {
                let ncode = format!("@{rel_s}");
                let nid = if let Some(&id) = prop_by_code.get(&ncode) {
                    id
                } else {
                    let id = push_property(
                        &mut w.properties,
                        PropertySpec::new(&ncode, "link")
                            .uri(format!("{RXNORM}/{rel_s}"))
                            .display(format!("{rel_s} (no RELA)"))
                            .wildcard(false)
                            .filterable(false),
                    );
                    prop_by_code.insert(ncode, id);
                    let r_pid = get_or_add_rel(&mut w.properties, &mut prop_by_code, rel_s);
                    members.push((r_pid, id));
                    union_parents.insert(r_pid);
                    id
                };
                ins_link
                    .execute(params![s as i64, nid, t as i64])
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    drop(atom_cui);
    drop(cui_to_cid);
    drop(src);

    // Register REL union memberships for every concept-level RELA -> REL pair in first-seen order
    // (matching JS Map/Set insertion order).
    for rela in &rels_of_order {
        let rels = &rels_of[rela];
        let split = rels.len() > 1;
        for rel in rels {
            let parent_pid = get_or_add_rel(&mut w.properties, &mut prop_by_code, rel);
            let child_pid = if split {
                let qcode = format!("{rela}@{rel}");
                *prop_by_code
                    .get(&qcode)
                    .ok_or_else(|| format!("missing qualified property {qcode}"))?
            } else {
                get_or_add_rela(&mut w.properties, &mut prop_by_code, rela)
            };
            members.push((parent_pid, child_pid));
            union_parents.insert(parent_pid);
        }
    }

    // Any REL property with property_member rows becomes shape = 'union'
    // (matching builder.js lines 484-487).
    for pid in union_parents {
        w.property_mut(pid).shape = "union".to_owned();
    }

    // Register catalog rows (n_rows = 0) for any RELA / REL seen in RXNREL without concept-level RXNORM rows.
    for rela in &names_rela {
        get_or_add_rela(&mut w.properties, &mut prop_by_code, rela);
    }
    for rel in &names_rel {
        get_or_add_rel(&mut w.properties, &mut prop_by_code, rel);
    }
    // With atom-level relationships, an `AUI:` value on any relationship is understood: a name
    // with no atom-level rows gets an empty `AUI:<name>` identifier scheme so the `AUI:` filter
    // row resolves to a catalog property (matching import-rxnorm-v2.module.js).
    if include_atoms {
        for name in names_rel.iter().chain(names_rela.iter()) {
            let code = format!("AUI:{name}");
            if let std::collections::hash_map::Entry::Vacant(e) = prop_by_code.entry(code) {
                let id = push_property(
                    &mut w.properties,
                    PropertySpec::new(e.key(), "identifier")
                        .uri(format!("{RXNORM}/{name}"))
                        .display(format!("{name}, atom-level rows (none)"))
                        .by_subject(false)
                        .filterable(false),
                );
                e.insert(id);
            }
        }
    }

    // Write property_member rows.
    {
        let mut ins_member = w
            .db
            .prepare("INSERT OR IGNORE INTO property_member (parent_id, child_id) VALUES (?1, ?2)")
            .map_err(|e| e.to_string())?;
        for (p, c) in members {
            ins_member
                .execute(params![p, c])
                .map_err(|e| e.to_string())?;
        }
    }

    let importer_stats = json!({
        "archivedConcepts": archived_concepts,
        "obsoleteConcepts": obsolete_concepts,
        "relSkipped": rel_skipped,
        "relQualifiedLinks": rel_qualified_links,
        "relQualifiedProperties": qualified_props,
        "atomStatements": atom_statements,
        "atomRowsSkipped": atom_rows_skipped,
        "includeAtoms": include_atoms,
    });

    {
        let version: String =
            w.db.query_row("SELECT version FROM code_system WHERE served=1", [], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        w.merge_resource(super::system_resource(
            "http://www.nlm.nih.gov/research/umls/rxnorm",
            &version,
        ))?;
    }
    {
        let pid = w.add_property(status_property());
        write_status_values(&w.db, pid, suppress_pid)?;
    }
    w.set_rules(catalog_rule);
    let done = w.finish("tx-import/rxnorm-v2", &[src_info], &importer_stats)?;
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    Ok(json!({
        "path": dest.display().to_string(),
        "version": version,
        "concepts": n,
        "activeConcepts": active_count,
        "items": item_count,
        "includeAtoms": include_atoms,
        "importerStats": importer_stats,
        "indexes": done["indexes"],
        "fileBytes": done["fileBytes"],
        "seconds": elapsed,
    }))
}

/// The meta keys every RxNorm file gets.
/// The catalog row of an inactive concept's status (`role = 'status'`, never reported):
/// `obsolete` (still in RXNCONSO: a SUPPRESS literal) or `archived` (RXNATOMARCHIVE only).
pub fn status_property() -> PropertySpec {
    PropertySpec::new("status", "literal")
        .uri(format!("{RXNORM}/status"))
        .display("Status")
        .fhir_type("code")
        .role("status")
        .filterable(false)
        .report("never")
}

/// Write the status of each inactive concept (`status_property`; `suppress`: the SUPPRESS
/// property).
pub fn write_status_values(db: &rusqlite::Connection, pid: i64, suppress: i64) -> Result<usize> {
    db.execute(
        "INSERT INTO literal (subject_id, property_id, group_id, value, active) SELECT c.id, ?1, 0, \
           CASE WHEN EXISTS (SELECT 1 FROM literal l WHERE l.subject_id = c.id AND l.property_id = ?2 AND l.active = 1) \
           THEN 'obsolete' ELSE 'archived' END, 1 \
         FROM concept c WHERE c.active = 0 AND c.cs_id = (SELECT cs_id FROM code_system WHERE served = 1)",
        rusqlite::params![pid, suppress],
    )
    .map_err(|e| e.to_string())
}

/// RxNorm's FHIR reading (docs/format-round4-spec.md 7.3): a `status` on every concept
/// (`active`, `obsolete`, `archived`), archived concepts unlisted, archive atoms stored active.
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::{Filters, Row, Sel, Step, SystemReading, filter, never, ranked, row};
    SystemReading {
        rows: vec![
            // the qualified (`@`) storage rows: union members only
            Row {
                internal: true,
                ..never(Sel::CodeContains("@"))
            },
            // the atom-level rows (default; omitted with --no-atoms): never reported;
            // the `AUI:` filter rows read them (matching import-rxnorm-v2.module.js).
            Row {
                internal: true,
                ..never(Sel::CodeContains("AUI:"))
            },
            ranked(Sel::Code("TTY"), 0),
            ranked(Sel::Code("STY"), 1),
            ranked(Sel::Code("SAB"), 2),
            never(Sel::Shape("union")),
            never(Sel::Code("SUPPRESS")),
            never(Sel::Code("status")),
            Row {
                lookup: Some("named"),
                ..row(Sel::Shape("link"))
            },
        ],
        steps: vec![
            Step::LiteralOnEveryConcept {
                property: "status",
                value: "active",
            },
            Step::AllItemsActive,
        ],
        filters: vec![
            Filters::EachProperty {
                sel: Sel::Codes(&["TTY", "STY", "SAB"]),
                except: &[],
                operators: EQ_IN,
                code_any_case: true,
                value_prefix: None,
                reads_prefix: None,
                links_as_display: false,
                labels_as_display: false,
            },
            Filters::EachProperty {
                sel: Sel::Shapes(&["link", "union"]),
                except: &[],
                operators: EQ_IN,
                code_any_case: false,
                value_prefix: Some("CUI:"),
                reads_prefix: None,
                links_as_display: false,
                labels_as_display: false,
            },
            // REL / RELA = AUI:<rxaui>: concepts owning RXAUI2 of the name's atom-level rows
            // whose RXAUI1 is the value (emitted only when the DB contains `AUI:<name>` rows).
            Filters::EachProperty {
                sel: Sel::Shapes(&["link", "union"]),
                except: &[],
                operators: EQ_IN,
                code_any_case: false,
                value_prefix: Some("AUI:"),
                reads_prefix: Some("AUI:"),
                links_as_display: false,
                labels_as_display: false,
            },
            Filters::Row(filter("concept", EQ_IN, "concept")),
            Filters::Row(filter("code", EQ_IN, "concept")),
        ],
        meta: vec![
            (
                "conceptStatus",
                json!([{"property": "status", "values": {"obsolete": ["inactive"], "archived": ["inactive", "deprecated", "unlisted"]}}]),
            ),
            (
                "order",
                json!({"expansion": ["stored"], "searchTies": ["code"], "links": ["property", "code"]}),
            ),
            (
                "search",
                json!({"names": {"items": {"designations": true, "language": "en"}},
                    "candidates": {"hasLiteral": {"property": "TTY", "except": ["SY"]}}}),
            ),
            (
                "version",
                json!({"match": "prefix", "describe": "release-date"}),
            ),
            (
                "codeLink",
                json!("https://mor.nlm.nih.gov/RxNav/search?searchBy=RXCUI&searchTerm={code}"),
            ),
            (
                "compatibility",
                json!({"displayDesignation": "once", "designationUse": "none",
                    "expansionDeclaresProperties": false}),
            ),
        ],
        ..Default::default()
    }
}

pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        ("behaviour.declaresProperties", "false".to_owned()),
        (
            "behaviour.deprecatedStatus",
            json!(["archived"]).to_string(),
        ),
        ("behaviour.versionFormat", json!("MMDDYYYY").to_string()),
        ("behaviour.inactiveDesignations", json!("plain").to_string()),
        ("behaviour.displayDesignation", json!("first").to_string()),
        // the order $lookup lists properties in (cs-rxnorm.js): then by name and value code
        (
            "behaviour.lookupOrder",
            json!({"ranks": {"TTY": 0, "STY": 1, "SAB": 2}, "other": 3, "byCode": true})
                .to_string(),
        ),
        // answers select the concepts in RXNCONSO (a SUPPRESS literal), never the
        // RXNATOMARCHIVE-only ones
        ("behaviour.domain", json!("SUPPRESS").to_string()),
        ("behaviour.textSearch", json!("rxnorm").to_string()),
        ("searchTieBreak", "code".to_owned()),
        ("behaviour.expansionOrder", json!("stored").to_string()),
        (
            "behaviour.distinctDesignationTexts",
            json!(true).to_string(),
        ),
        ("behaviour.designationUses", json!("drop").to_string()),
        ("behaviour.versionAlgorithm", json!("date").to_string()),
        // the word index: every atom of a concept in RXNCONSO (one with SUPPRESS), as English
        ("ix.ix_word.names", WORD_NAMES.to_owned()),
    ]
}

/// The catalog `report` of an RxNorm property: `SUPPRESS` and the
/// qualified (`@`) links are never reported (cs-rxnorm.js lists neither); every other link
/// only when named.
fn report_of(code: &str, shape: &str) -> Option<&'static str> {
    match shape {
        "literal" if code == "SUPPRESS" => Some("never"),
        "link" | "both" if code.contains('@') => Some("never"),
        "link" | "both" => Some("named"),
        _ => None,
    }
}

/// The importer's catalog rule for a property (`report_of`).
pub fn catalog_rule(code: &str, shape: &str) -> crate::writer::CatalogRule {
    crate::writer::CatalogRule {
        report: report_of(code, shape),
        // TTY, SAB and STY may be named in any case (cs-rxnorm.js); literal values match in
        // any case
        name_any_case: matches!(code, "TTY" | "SAB" | "STY"),
        value_any_case: shape == "literal",
        ..Default::default()
    }
}
