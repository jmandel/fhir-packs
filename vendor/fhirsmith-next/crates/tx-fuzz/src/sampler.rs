//! Read-only SQLite edition and FHIR package sampler to fuel generative differential fuzzing.

use crate::server_pair::fhir_packages;
use crate::types::{EditionSample, FuzzCorpus, MatchedEdition, PackageSample, Rng};
use rusqlite::{Connection, OpenFlags, params, params_from_iter, types::Value as SqlValue};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

const SNOMED_HIST_REFSETS: &[&str] = &[
    "900000000000527005", // SAME AS
    "900000000000526001", // REPLACED BY
    "900000000000523009", // POSSIBLY EQUIVALENT TO
    "900000000000528000", // WAS A
    "900000000000524003", // MOVED TO
    "900000000000530003", // ALTERNATIVE
    "900000000000531004", // REFERS TO
];

fn sql_value_to_string(v: SqlValue) -> Option<String> {
    match v {
        SqlValue::Null => None,
        SqlValue::Integer(i) => Some(i.to_string()),
        SqlValue::Real(f) => Some(f.to_string()),
        SqlValue::Text(s) => Some(s),
        SqlValue::Blob(b) => Some(String::from_utf8_lossy(&b).into_owned()),
    }
}

fn placeholders(n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    let mut s = String::with_capacity(n * 2 - 1);
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push('?');
    }
    s
}

fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

fn is_alnum_hyphen(s: &str) -> bool {
    if !s.contains('-') {
        return false;
    }
    let mut count = 0usize;
    for part in s.split('-') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        count += 1;
    }
    count >= 2
}

fn extract_words(displays: &[String], rng: &mut Rng) -> Vec<String> {
    let mut clean_words: BTreeSet<String> = BTreeSet::new();
    let mut clinical_tokens: BTreeSet<String> = BTreeSet::new();
    let mut two_word_phrases: BTreeSet<String> = BTreeSet::new();

    for d in displays {
        let normalized = d.replace(['(', ')', ',', '/'], " ");
        let mut alpha_seq: Vec<String> = Vec::new();
        for tok in normalized.split_whitespace() {
            let stripped =
                tok.trim_matches(|c| matches!(c, '.' | ':' | ';' | '[' | ']' | '"' | '\''));
            let clean = stripped.trim_matches('-');
            let clean_len = clean.chars().count();
            let stripped_len = stripped.chars().count();
            if (3..=14).contains(&clean_len) && clean.chars().all(char::is_alphabetic) {
                let low = clean.to_lowercase();
                clean_words.insert(low.clone());
                alpha_seq.push(low);
            } else if (2..=16).contains(&stripped_len)
                && (is_alnum_hyphen(stripped)
                    || (stripped.chars().any(char::is_alphabetic)
                        && stripped.chars().any(|c| c.is_ascii_digit())
                        && stripped.chars().all(char::is_alphanumeric)))
            {
                clinical_tokens.insert(stripped.to_string());
                alpha_seq.push(stripped.to_string());
            }
        }
        for pair in alpha_seq.windows(2) {
            let phrase = format!("{} {}", pair[0], pair[1]);
            if phrase.chars().count() <= 26 {
                two_word_phrases.insert(phrase);
            }
        }
    }

    let mut wlist: Vec<String> = clean_words.into_iter().collect();
    let mut tlist: Vec<String> = clinical_tokens.into_iter().collect();
    let mut plist: Vec<String> = two_word_phrases.into_iter().collect();
    rng.shuffle(&mut wlist);
    rng.shuffle(&mut tlist);
    rng.shuffle(&mut plist);

    let mut out: Vec<String> = Vec::with_capacity(66);
    out.extend(wlist.into_iter().take(42));
    out.extend(tlist.into_iter().take(12));
    out.extend(plist.into_iter().take(12));
    rng.shuffle(&mut out);
    out.truncate(65);
    out
}

fn sample_cpt(
    db: &Connection,
    mut sample: EditionSample,
    tables: &HashSet<String>,
    rng: &mut Rng,
) -> EditionSample {
    if sample.version.is_none() {
        sample.version = Some("2023".to_string());
    }

    let mut disp_map: HashMap<String, String> = HashMap::new();
    if tables.contains("Designations")
        && let Ok(mut stmt) = db.prepare(
            "SELECT code, value FROM Designations WHERE type='display' AND value IS NOT NULL AND value != ''",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            let c: SqlValue = row.get(0)?;
            let v: SqlValue = row.get(1)?;
            Ok((sql_value_to_string(c), sql_value_to_string(v)))
        })
    {
        for (c, v) in rows.flatten() {
            if let (Some(code), Some(val)) = (c, v) {
                disp_map.entry(code).or_insert(val);
            }
        }
    }

    let mut has_modifier = false;
    if let Ok(mut stmt) = db.prepare("PRAGMA table_info(Concepts)")
        && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1))
    {
        for col in rows.flatten() {
            if col == "modifier" {
                has_modifier = true;
                break;
            }
        }
    }

    let mut non_mod: Vec<String> = Vec::new();
    let mut mods: Vec<String> = Vec::new();
    if has_modifier {
        if let Ok(mut stmt) = db.prepare("SELECT code FROM Concepts WHERE modifier=0")
            && let Ok(rows) = stmt.query_map([], |row| row.get::<_, SqlValue>(0))
        {
            non_mod = rows.flatten().filter_map(sql_value_to_string).collect();
        }
        if let Ok(mut stmt) = db.prepare("SELECT code FROM Concepts WHERE modifier=1")
            && let Ok(rows) = stmt.query_map([], |row| row.get::<_, SqlValue>(0))
        {
            mods = rows.flatten().filter_map(sql_value_to_string).collect();
        }
    } else if let Ok(mut stmt) = db.prepare("SELECT code FROM Concepts")
        && let Ok(rows) = stmt.query_map([], |row| row.get::<_, SqlValue>(0))
    {
        non_mod = rows.flatten().filter_map(sql_value_to_string).collect();
    }

    rng.shuffle(&mut non_mod);
    rng.shuffle(&mut mods);

    sample.active_codes = non_mod
        .iter()
        .take(120)
        .map(|c| (c.clone(), disp_map.get(c).cloned().unwrap_or_default()))
        .collect();
    sample.cpt_modifiers = mods.into_iter().take(40).collect();
    sample.null_display_codes = non_mod
        .iter()
        .take(500)
        .filter(|c| disp_map.get(*c).is_none_or(String::is_empty))
        .take(30)
        .cloned()
        .collect();
    sample.special_char_codes = non_mod
        .iter()
        .filter(|c| {
            c.chars()
                .any(|ch| matches!(ch, ' ' | '/' | ':' | '|' | '.' | '-' | '\'' | '"'))
        })
        .take(30)
        .cloned()
        .collect();

    if tables.contains("Properties") {
        if let Ok(mut stmt) = db.prepare(
            "SELECT DISTINCT code FROM Properties \
             WHERE (lower(name) IN ('status','inactive','retired') \
             AND lower(value) IN ('inactive','retired','deprecated','true','1')) LIMIT 100",
        ) && let Ok(rows) = stmt.query_map([], |row| row.get::<_, SqlValue>(0))
        {
            sample.cpt_inactive = rows
                .flatten()
                .filter_map(sql_value_to_string)
                .take(30)
                .collect();
            sample.inactive_codes = sample
                .cpt_inactive
                .iter()
                .map(|c| (c.clone(), disp_map.get(c).cloned().unwrap_or_default()))
                .collect();
        }
        if let Ok(mut stmt) = db.prepare("SELECT DISTINCT name FROM Properties LIMIT 30")
            && let Ok(rows) = stmt.query_map([], |row| row.get::<_, SqlValue>(0))
        {
            sample.properties = rows.flatten().filter_map(sql_value_to_string).collect();
        }
        for pn in sample.properties.iter().take(10) {
            if let Ok(mut stmt) = db.prepare(
                "SELECT DISTINCT value FROM Properties WHERE name=?1 AND value IS NOT NULL LIMIT 20",
            ) && let Ok(rows) = stmt.query_map([pn.as_str()], |row| row.get::<_, SqlValue>(0))
            {
                let vals: Vec<String> = rows
                    .flatten()
                    .filter_map(sql_value_to_string)
                    .collect();
                if !vals.is_empty() {
                    sample.literal_values.insert(pn.clone(), vals);
                }
            }
        }
    }

    let displays: Vec<String> = sample
        .active_codes
        .iter()
        .filter(|(_, d)| !d.is_empty())
        .map(|(_, d)| d.clone())
        .collect();
    sample.words = extract_words(&displays, rng);
    sample
}

struct PropRow {
    id: i64,
    code: String,
    shape: String,
    subsumption: i64,
    refinable: i64,
}

/// Extract stratified cohorts from one edition SQLite DB (read-only).
pub fn sample_edition(ed: &MatchedEdition, rng: &mut Rng) -> EditionSample {
    let mut sample = EditionSample {
        name: ed.name.clone(),
        system: ed.system.clone(),
        version: ed.version.clone(),
        ..Default::default()
    };

    if !ed.rust_path.is_file() {
        return sample;
    }

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(db) = Connection::open_with_flags(&ed.rust_path, flags) else {
        return sample;
    };

    let mut tables: HashSet<String> = HashSet::new();
    if let Ok(mut stmt) = db.prepare("SELECT name FROM sqlite_master WHERE type='table'")
        && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0))
    {
        for name in rows.flatten() {
            tables.insert(name);
        }
    }

    if tables.contains("Concepts") && !tables.contains("code_system") {
        return sample_cpt(&db, sample, &tables, rng);
    }

    let cs_row: Option<(i64, String, Option<String>)> = db
        .query_row(
            "SELECT cs_id, uri, version FROM code_system WHERE served=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .ok();
    let Some((cs_id, uri, ver)) = cs_row else {
        return sample;
    };
    sample.system = uri.clone();
    sample.version = ver;

    let max_id: i64 = db
        .query_row(
            "SELECT COALESCE(MAX(id), 1) FROM concept WHERE cs_id=?1",
            [cs_id],
            |row| row.get(0),
        )
        .unwrap_or(1)
        .max(1);

    // 1. Active codes (stratified across 10 ID slices)
    let mut active_rows: Vec<(i64, String, String)> = Vec::new();
    if let Ok(mut stmt) = db.prepare(
        "SELECT id, code, COALESCE(display, '') FROM concept WHERE cs_id=?1 AND active=1 AND id >= ?2 LIMIT 200",
    ) {
        for slice_idx in 0..10_i64 {
            let start = (max_id * slice_idx) / 10;
            if let Ok(rows) = stmt.query_map(params![cs_id, start], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            }) {
                active_rows.extend(rows.flatten());
            }
        }
    }
    rng.shuffle(&mut active_rows);
    let mut id_to_code: HashMap<i64, String> = HashMap::with_capacity(active_rows.len() + 256);
    for (cid, c, _) in &active_rows {
        id_to_code.insert(*cid, c.clone());
    }
    sample.active_codes = active_rows
        .iter()
        .take(120)
        .map(|(_, c, d)| (c.clone(), d.clone()))
        .collect();

    // 2. Stratified inactive codes across full ID range
    let mut inact_rows: Vec<(i64, String, String)> = Vec::new();
    if let Ok(mut stmt) = db.prepare(
        "SELECT id, code, COALESCE(display, '') FROM concept \
         WHERE cs_id=?1 AND active=0 AND id >= ?2 AND id < ?3 LIMIT 50",
    ) {
        for slice_idx in 0..10_i64 {
            let start = (max_id * slice_idx) / 10;
            let end = (max_id * (slice_idx + 1)) / 10 + 1;
            if let Ok(rows) = stmt.query_map(params![cs_id, start, end], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            }) {
                inact_rows.extend(rows.flatten());
            }
        }
    }
    rng.shuffle(&mut inact_rows);
    let chosen_inact: Vec<(i64, String, String)> = inact_rows.into_iter().take(50).collect();
    sample.inactive_codes = chosen_inact
        .iter()
        .map(|(_, c, d)| (c.clone(), d.clone()))
        .collect();
    for (cid, c, _) in &chosen_inact {
        id_to_code.insert(*cid, c.clone());
    }

    // 3. Adversarial cohorts: NULL / empty display & special-character codes
    let mut null_codes: Vec<String> = Vec::new();
    let mut spec_codes: Vec<String> = Vec::new();
    let mut null_stmt = db
        .prepare(
            "SELECT code FROM concept WHERE cs_id=?1 AND id >= ?2 AND id < ?3 \
             AND (display IS NULL OR display = '') LIMIT 30",
        )
        .ok();
    let mut spec_stmt = db
        .prepare(
            "SELECT code FROM concept WHERE cs_id=?1 AND id >= ?2 AND id < ?3 \
             AND (code GLOB '*[ /:|.''\"-]*' OR code GLOB '*[^ -~]*') LIMIT 30",
        )
        .ok();
    for slice_idx in 0..5_i64 {
        let start = (max_id * slice_idx) / 5;
        let end = start.saturating_add(8000);
        if let Some(ref mut stmt) = null_stmt
            && let Ok(rows) = stmt.query_map(params![cs_id, start, end], |r| r.get::<_, String>(0))
        {
            null_codes.extend(rows.flatten());
        }
        if let Some(ref mut stmt) = spec_stmt
            && let Ok(rows) = stmt.query_map(params![cs_id, start, end], |r| r.get::<_, String>(0))
        {
            spec_codes.extend(rows.flatten());
        }
    }
    let mut null_codes = dedup_preserve_order(null_codes);
    rng.shuffle(&mut null_codes);
    sample.null_display_codes = null_codes.into_iter().take(30).collect();

    let mut spec_codes = dedup_preserve_order(spec_codes);
    rng.shuffle(&mut spec_codes);
    sample.special_char_codes = spec_codes.into_iter().take(30).collect();

    // 4. Properties (handle both legacy `n_rows > 0` and Round-4 schema without `n_rows`)
    let mut prop_has_n_rows = false;
    if let Ok(mut stmt) = db.prepare("PRAGMA table_info(property)")
        && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1))
    {
        for col in rows.flatten() {
            if col == "n_rows" {
                prop_has_n_rows = true;
                break;
            }
        }
    }
    let prop_sql = if prop_has_n_rows {
        "SELECT id, code, shape, subsumption, refinable FROM property WHERE cs_id=?1 AND n_rows > 0"
    } else {
        "SELECT id, code, shape, subsumption, refinable FROM property WHERE cs_id=?1"
    };
    let mut props: Vec<PropRow> = Vec::new();
    if let Ok(mut stmt) = db.prepare(prop_sql)
        && let Ok(rows) = stmt.query_map([cs_id], |row| {
            Ok(PropRow {
                id: row.get(0)?,
                code: row.get(1)?,
                shape: row.get(2)?,
                subsumption: row.get(3)?,
                refinable: row.get(4)?,
            })
        })
    {
        props = rows.flatten().collect();
    }
    sample.properties = props
        .iter()
        .filter(|p| !p.code.starts_with("AUI:"))
        .map(|p| p.code.clone())
        .take(60)
        .collect();

    // 5. Inactive status values when a status-like literal property exists
    if !chosen_inact.is_empty() && tables.contains("literal") {
        let status_pid = props
            .iter()
            .find(|p| {
                matches!(p.shape.as_str(), "literal" | "both")
                    && matches!(
                        p.code.to_lowercase().as_str(),
                        "status" | "invalid-reason" | "suppress"
                    )
            })
            .map(|p| p.id);
        if let Some(pid) = status_pid {
            let ph = placeholders(chosen_inact.len());
            let sql = format!(
                "SELECT subject_id, value FROM literal WHERE property_id=? AND subject_id IN ({ph}) AND value IS NOT NULL"
            );
            let mut bind_vals: Vec<i64> = Vec::with_capacity(chosen_inact.len() + 1);
            bind_vals.push(pid);
            bind_vals.extend(chosen_inact.iter().map(|(cid, _, _)| *cid));
            if let Ok(mut stmt) = db.prepare(&sql)
                && let Ok(rows) = stmt.query_map(params_from_iter(bind_vals), |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, SqlValue>(1)?))
                })
            {
                for (subj_id, val) in rows.flatten() {
                    if let (Some(code), Some(vstr)) =
                        (id_to_code.get(&subj_id), sql_value_to_string(val))
                    {
                        sample.inactive_statuses.entry(code.clone()).or_insert(vstr);
                    }
                }
            }
        }
    }

    // 6. notSelectable / abstract concepts if present
    if tables.contains("literal") {
        let ns_pid = props
            .iter()
            .find(|p| {
                matches!(p.shape.as_str(), "literal" | "both")
                    && matches!(p.code.to_lowercase().as_str(), "notselectable" | "abstract")
            })
            .map(|p| p.id);
        if let Some(pid) = ns_pid {
            let mut ns_ids: Vec<i64> = Vec::new();
            if let Ok(mut stmt) = db.prepare(
                "SELECT DISTINCT subject_id FROM literal WHERE property_id=?1 \
                 AND lower(CAST(value AS TEXT)) IN ('true', '1') LIMIT 100",
            ) && let Ok(rows) = stmt.query_map([pid], |r| r.get::<_, i64>(0))
            {
                ns_ids = rows.flatten().collect();
            }
            if !ns_ids.is_empty() {
                let ph = placeholders(ns_ids.len());
                let sql = format!("SELECT code FROM concept WHERE id IN ({ph})");
                if let Ok(mut stmt) = db.prepare(&sql)
                    && let Ok(rows) =
                        stmt.query_map(params_from_iter(ns_ids), |r| r.get::<_, String>(0))
                {
                    let mut ns_codes: Vec<String> = rows.flatten().collect();
                    rng.shuffle(&mut ns_codes);
                    sample.not_selectable_codes = ns_codes.into_iter().take(30).collect();
                }
            }
        }
    }

    // 7. Parent-child, multi-hop (2-hop & 3-hop), and multi-parent DAG sampling
    let sub_pid = props
        .iter()
        .find(|p| p.subsumption == 1 && matches!(p.shape.as_str(), "link" | "both"))
        .map(|p| p.id);
    if let Some(sub_pid) = sub_pid
        && tables.contains("link")
    {
        let mut links: Vec<(i64, i64)> = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT subject_id, target_id FROM link WHERE property_id=?1 AND active=1 LIMIT 5000",
        ) && let Ok(rows) = stmt.query_map([sub_pid], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        }) {
            links = rows.flatten().collect();
        }
        rng.shuffle(&mut links);
        let chosen: Vec<(i64, i64)> = links.into_iter().take(150).collect();
        let mut need_ids: HashSet<i64> = HashSet::new();
        for &(s, t) in &chosen {
            need_ids.insert(s);
            need_ids.insert(t);
        }

        // 2-hop & 3-hop (ancestor, descendant) pairs
        let mut two_hop_rows: Vec<(i64, i64)> = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT l2.target_id, l1.subject_id \
             FROM (SELECT subject_id, target_id FROM link WHERE property_id=?1 AND active=1 LIMIT 3000) l1 \
             JOIN link l2 ON l2.subject_id = l1.target_id AND l2.property_id=?2 AND l2.active=1 \
             WHERE l2.target_id != l1.subject_id \
             LIMIT 400",
        ) && let Ok(rows) =
            stmt.query_map(params![sub_pid, sub_pid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        {
            two_hop_rows = rows.flatten().collect();
        }
        let mut hop_pairs_raw: Vec<(i64, i64)> = Vec::new();
        if !two_hop_rows.is_empty() {
            rng.shuffle(&mut two_hop_rows);
            let hop2_sample: Vec<(i64, i64)> = two_hop_rows.into_iter().take(80).collect();
            let anc2_ids: Vec<i64> = {
                let set: HashSet<i64> = hop2_sample.iter().map(|(a, _)| *a).collect();
                set.into_iter().collect()
            };
            let mut three_hop_rows: Vec<(i64, i64)> = Vec::new();
            if !anc2_ids.is_empty() {
                let ph2 = placeholders(anc2_ids.len());
                let sql = format!(
                    "SELECT subject_id, target_id FROM link WHERE property_id=? AND active=1 AND subject_id IN ({ph2})"
                );
                let mut bind_vals: Vec<i64> = Vec::with_capacity(anc2_ids.len() + 1);
                bind_vals.push(sub_pid);
                bind_vals.extend(&anc2_ids);
                let mut anc_parents: HashMap<i64, Vec<i64>> = HashMap::new();
                if let Ok(mut stmt) = db.prepare(&sql)
                    && let Ok(rows) = stmt.query_map(params_from_iter(bind_vals), |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                    })
                {
                    for (subj, tgt) in rows.flatten() {
                        if subj != tgt {
                            anc_parents.entry(subj).or_default().push(tgt);
                        }
                    }
                }
                for &(anc2, desc) in &hop2_sample {
                    if let Some(parents) = anc_parents.get(&anc2)
                        && let Some(&anc3) = parents.first()
                        && anc3 != desc
                    {
                        three_hop_rows.push((anc3, desc));
                    }
                }
            }
            hop_pairs_raw.extend(hop2_sample.into_iter().take(30));
            hop_pairs_raw.extend(three_hop_rows.into_iter().take(20));
            for &(anc, desc) in &hop_pairs_raw {
                need_ids.insert(anc);
                need_ids.insert(desc);
            }
        }

        // Multi-parent DAG nodes
        let mut mp_ids: Vec<i64> = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT subject_id FROM ( \
               SELECT subject_id, target_id FROM link WHERE property_id=?1 AND active=1 LIMIT 40000 \
             ) GROUP BY subject_id HAVING COUNT(DISTINCT target_id) > 1 LIMIT 80",
        ) && let Ok(rows) = stmt.query_map([sub_pid], |r| r.get::<_, i64>(0))
        {
            mp_ids = rows.flatten().collect();
        }
        need_ids.extend(&mp_ids);

        // Batch resolve all needed concept IDs in chunks of 500
        if !need_ids.is_empty() {
            let need_list: Vec<i64> = need_ids.into_iter().collect();
            for chunk in need_list.chunks(500) {
                let ph = placeholders(chunk.len());
                let sql = format!("SELECT id, code FROM concept WHERE id IN ({ph})");
                if let Ok(mut stmt) = db.prepare(&sql)
                    && let Ok(rows) = stmt.query_map(params_from_iter(chunk.iter().copied()), |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })
                {
                    for (cid, code) in rows.flatten() {
                        id_to_code.insert(cid, code);
                    }
                }
            }
        }

        for (s, t) in chosen {
            if s != t
                && let (Some(sc), Some(tc)) = (id_to_code.get(&s), id_to_code.get(&t))
            {
                sample.parent_child.push((sc.clone(), tc.clone()));
                if sample.parent_child.len() >= 40 {
                    break;
                }
            }
        }

        let mut seen_hops: HashSet<(String, String)> = HashSet::new();
        for (anc, desc) in hop_pairs_raw {
            if anc != desc
                && let (Some(ac), Some(dc)) = (id_to_code.get(&anc), id_to_code.get(&desc))
            {
                let pair = (ac.clone(), dc.clone());
                if seen_hops.insert(pair.clone()) {
                    sample.multi_hop_pairs.push(pair);
                    if sample.multi_hop_pairs.len() >= 40 {
                        break;
                    }
                }
            }
        }

        let mut mp_codes: Vec<String> = mp_ids
            .iter()
            .filter_map(|cid| id_to_code.get(cid).cloned())
            .collect();
        rng.shuffle(&mut mp_codes);
        sample.multi_parent_codes = mp_codes.into_iter().take(35).collect();
    }

    // 8. Sample literal property values (prioritizing SNOMED concrete refinable props)
    if tables.contains("literal") {
        let mut picked_lits: Vec<(i64, String)> = Vec::new();
        let mut seen_lp: HashSet<i64> = HashSet::new();
        for p in props
            .iter()
            .filter(|p| p.refinable == 1 && matches!(p.shape.as_str(), "literal" | "both"))
        {
            if seen_lp.insert(p.id) {
                picked_lits.push((p.id, p.code.clone()));
            }
        }
        for p in props
            .iter()
            .filter(|p| matches!(p.shape.as_str(), "literal" | "both"))
            .take(25)
        {
            if seen_lp.insert(p.id) {
                picked_lits.push((p.id, p.code.clone()));
            }
        }
        if let Ok(mut stmt) = db.prepare(
            "SELECT DISTINCT value FROM literal WHERE property_id=?1 AND value IS NOT NULL LIMIT 30",
        ) {
            for (pid, pcode) in picked_lits {
                if let Ok(rows) = stmt.query_map([pid], |r| r.get::<_, SqlValue>(0)) {
                    let mut vals: Vec<String> = rows
                        .flatten()
                        .filter_map(sql_value_to_string)
                        .filter(|s| !s.trim().is_empty())
                        .collect();
                    if !vals.is_empty() {
                        rng.shuffle(&mut vals);
                        vals.truncate(15);
                        sample.literal_values.insert(pcode, vals);
                    }
                }
            }
        }
    }

    // 9. SNOMED-specific cohorts
    if uri == "http://snomed.info/sct" {
        let refset_sql = if prop_has_n_rows {
            "SELECT code FROM property WHERE cs_id=?1 AND n_rows > 0 AND n_rows < 50000 \
             AND concept_id IS NOT NULL AND refinable=0 AND subsumption=0 LIMIT 100"
        } else {
            "SELECT code FROM property WHERE cs_id=?1 AND shape='record' \
             AND concept_id IS NOT NULL AND refinable=0 AND subsumption=0 \
             AND (role IS NULL OR role != 'language') \
             AND (subject_kind IS NULL OR subject_kind != 'item') LIMIT 100"
        };
        if let Ok(mut stmt) = db.prepare(refset_sql)
            && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            let mut refsets: Vec<String> = rows
                .flatten()
                .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
                .collect();
            rng.shuffle(&mut refsets);
            sample.refsets = refsets.into_iter().take(25).collect();
        }

        if prop_has_n_rows
            && let Ok(mut stmt) = db.prepare(
                "SELECT code FROM property WHERE cs_id=?1 AND n_rows >= 50000 \
                 AND concept_id IS NOT NULL AND refinable=0 AND subsumption=0 LIMIT 40",
            )
            && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            sample.large_refsets = rows
                .flatten()
                .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
                .collect();
        }

        sample.concrete_props = props
            .iter()
            .filter(|p| p.refinable == 1 && matches!(p.shape.as_str(), "literal" | "both"))
            .map(|p| p.code.clone())
            .collect();

        let rec_refset_sql = if prop_has_n_rows {
            "SELECT code, fields FROM property WHERE cs_id=?1 AND shape='record' AND n_rows > 0 \
             AND (role IS NULL OR role != 'language') AND (subject_kind IS NULL OR subject_kind != 'item') \
             AND fields IS NOT NULL LIMIT 40"
        } else {
            "SELECT code, fields FROM property WHERE cs_id=?1 AND shape='record' \
             AND (role IS NULL OR role != 'language') AND (subject_kind IS NULL OR subject_kind != 'item') \
             AND fields IS NOT NULL LIMIT 40"
        };
        if let Ok(mut stmt) = db.prepare(rec_refset_sql)
            && let Ok(rows) = stmt.query_map([cs_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
        {
            for (rcode, fjson) in rows.flatten() {
                if rcode.is_empty() || !rcode.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                if let Ok(Value::Array(fdefs)) = serde_json::from_str::<Value>(&fjson) {
                    let fnames: Vec<String> = fdefs
                        .into_iter()
                        .filter_map(|f| {
                            f.get("name")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        })
                        .collect();
                    if !fnames.is_empty() {
                        sample.record_refsets.push((rcode, fnames));
                    }
                }
            }
        }

        // Language refsets (dialects)
        if let Ok(mut stmt) =
            db.prepare("SELECT code FROM property WHERE cs_id=?1 AND role='language' LIMIT 20")
            && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            sample.language_refsets = rows
                .flatten()
                .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
                .collect();
        }

        // Distinct modules & effectiveTime values
        if let Some(mod_pid) = props.iter().find(|p| p.code == "moduleId").map(|p| p.id)
            && tables.contains("link")
            && let Ok(mut stmt) = db.prepare(
                "SELECT DISTINCT c.code FROM link l JOIN concept c ON c.id = l.target_id \
                 WHERE l.property_id=?1 AND l.active=1 LIMIT 20",
            )
            && let Ok(rows) = stmt.query_map([mod_pid], |r| r.get::<_, String>(0))
        {
            sample.modules = rows.flatten().collect();
        }
        if let Some(et_pid) = props
            .iter()
            .find(|p| p.code == "effectiveTime")
            .map(|p| p.id)
            && tables.contains("literal")
            && let Ok(mut stmt) = db.prepare(
                "SELECT DISTINCT value FROM literal WHERE property_id=?1 AND active=1 LIMIT 20",
            )
            && let Ok(rows) = stmt.query_map([et_pid], |r| r.get::<_, SqlValue>(0))
        {
            sample.effective_times = rows.flatten().filter_map(sql_value_to_string).collect();
        }

        // Primitive concepts with defining attributes & sufficiently defined concepts
        let sd_pid: Option<i64> = db
            .query_row(
                "SELECT id FROM property WHERE cs_id=?1 AND (code='definitionStatusId' OR fhir_code='sufficientlyDefined') LIMIT 1",
                [cs_id],
                |r| r.get(0),
            )
            .ok();
        let prim_cid: Option<i64> = db
            .query_row(
                "SELECT id FROM concept WHERE cs_id=?1 AND code='900000000000074008' LIMIT 1",
                [cs_id],
                |r| r.get(0),
            )
            .ok();
        let def_cid: Option<i64> = db
            .query_row(
                "SELECT id FROM concept WHERE cs_id=?1 AND code='900000000000073002' LIMIT 1",
                [cs_id],
                |r| r.get(0),
            )
            .ok();
        if let (Some(sd_pid), Some(prim_cid), Some(isa_pid)) = (sd_pid, prim_cid, sub_pid)
            && tables.contains("link")
            && let Ok(mut stmt) = db.prepare(
                "SELECT DISTINCT c.code FROM link l1 \
                 JOIN link l2 ON l2.subject_id = l1.subject_id AND l2.property_id != ?1 AND l2.active=1 \
                 JOIN property p ON p.id = l2.property_id AND p.refinable=1 \
                 JOIN concept c ON c.id = l1.subject_id AND c.active=1 \
                 WHERE l1.property_id=?2 AND l1.target_id=?3 AND l1.active=1 \
                 LIMIT 40",
            )
            && let Ok(rows) = stmt.query_map(params![isa_pid, sd_pid, prim_cid], |r| r.get::<_, String>(0))
        {
            let mut pdef: Vec<String> = rows.flatten().collect();
            rng.shuffle(&mut pdef);
            sample.primitive_with_defining_attrs = pdef.into_iter().take(25).collect();
        }
        if let (Some(sd_pid), Some(def_cid)) = (sd_pid, def_cid)
            && tables.contains("link")
            && let Ok(mut stmt) = db.prepare(
                "SELECT c.code FROM link l JOIN concept c ON c.id = l.subject_id AND c.active=1 \
                 WHERE l.property_id=?1 AND l.target_id=?2 AND l.active=1 LIMIT 40",
            )
            && let Ok(rows) = stmt.query_map(params![sd_pid, def_cid], |r| r.get::<_, String>(0))
        {
            let mut sdef: Vec<String> = rows.flatten().collect();
            rng.shuffle(&mut sdef);
            sample.sufficiently_defined_codes = sdef.into_iter().take(25).collect();
        }

        // Concrete-domain concepts (with attr code, fhir_type, sample value)
        if tables.contains("literal")
            && let Ok(mut stmt) = db.prepare(
                "SELECT id, code, COALESCE(fhir_type, 'decimal') FROM property \
                 WHERE cs_id=?1 AND refinable=1 AND shape IN ('literal', 'both') LIMIT 12",
            )
            && let Ok(cprops) = stmt.query_map([cs_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
        {
            let cprop_list: Vec<(i64, String, String)> = cprops.flatten().collect();
            if let Ok(mut cstmt) = db.prepare(
                "SELECT c.code, l.value FROM literal l \
                 JOIN concept c ON c.id = l.subject_id AND c.active=1 \
                 WHERE l.property_id=?1 AND l.active=1 LIMIT 8",
            ) {
                for (pid, pcode, ftype) in cprop_list {
                    if let Ok(rows) = cstmt.query_map([pid], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, SqlValue>(1)?))
                    }) {
                        for (ccode, v) in rows.flatten() {
                            if let Some(vstr) = sql_value_to_string(v) {
                                sample.concrete_domain_codes.push((
                                    ccode,
                                    pcode.clone(),
                                    ftype.clone(),
                                    vstr,
                                ));
                            }
                        }
                    }
                }
            }
            rng.shuffle(&mut sample.concrete_domain_codes);
            sample.concrete_domain_codes.truncate(35);
        }

        // Non-English concept designations (active concepts with non-en item text)
        if tables.contains("item")
            && let Ok(mut stmt) = db.prepare(
                "SELECT c.code, i.language, i.text FROM item i \
                 JOIN concept c ON c.id = i.concept_id AND c.active=1 \
                 WHERE i.language IS NOT NULL AND i.language != '' AND i.language != 'en' \
                 AND i.active=1 AND i.kind=0 LIMIT 60",
            )
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
        {
            let mut nec: Vec<(String, String, String)> = rows.flatten().collect();
            rng.shuffle(&mut nec);
            sample.non_english_concepts = nec.into_iter().take(30).collect();
        }

        // Refinable link attributes + sample target codes
        let refinables: Vec<(i64, String)> = props
            .iter()
            .filter(|p| p.refinable == 1 && matches!(p.shape.as_str(), "link" | "both"))
            .take(12)
            .map(|p| (p.id, p.code.clone()))
            .collect();
        if !refinables.is_empty() && tables.contains("link") {
            for (pid, acode) in refinables {
                let mut tids: Vec<i64> = Vec::new();
                if let Ok(mut stmt) = db.prepare(
                    "SELECT DISTINCT target_id FROM link WHERE property_id=?1 AND active=1 LIMIT 10",
                ) && let Ok(rows) = stmt.query_map([pid], |r| r.get::<_, i64>(0))
                {
                    tids = rows.flatten().collect();
                }
                if !tids.is_empty() {
                    let ph = placeholders(tids.len());
                    let sql = format!("SELECT code FROM concept WHERE id IN ({ph})");
                    if let Ok(mut stmt) = db.prepare(&sql)
                        && let Ok(rows) =
                            stmt.query_map(params_from_iter(tids), |r| r.get::<_, String>(0))
                    {
                        for tc in rows.flatten().take(3) {
                            sample.attributes.push((acode.clone(), tc));
                        }
                    }
                }
            }
        }

        // Inactive concepts with historical association links
        if tables.contains("record") {
            let ph_h = placeholders(SNOMED_HIST_REFSETS.len());
            let sql_pids = format!("SELECT id FROM property WHERE cs_id=? AND code IN ({ph_h})");
            let mut bind_h: Vec<SqlValue> = Vec::with_capacity(SNOMED_HIST_REFSETS.len() + 1);
            bind_h.push(SqlValue::Integer(cs_id));
            bind_h.extend(
                SNOMED_HIST_REFSETS
                    .iter()
                    .map(|c| SqlValue::Text((*c).to_string())),
            );
            let mut hist_pids: Vec<i64> = Vec::new();
            if let Ok(mut stmt) = db.prepare(&sql_pids)
                && let Ok(rows) = stmt.query_map(params_from_iter(bind_h), |r| r.get::<_, i64>(0))
            {
                hist_pids = rows.flatten().collect();
            }
            if !hist_pids.is_empty() {
                let ph_p = placeholders(hist_pids.len());
                let sql_h = format!(
                    "SELECT DISTINCT c.code FROM record r JOIN concept c ON c.id = r.subject_id \
                     WHERE r.relation_id IN ({ph_p}) AND r.active=1 AND c.active=0 LIMIT 120"
                );
                if let Ok(mut stmt) = db.prepare(&sql_h)
                    && let Ok(rows) =
                        stmt.query_map(params_from_iter(hist_pids), |r| r.get::<_, String>(0))
                {
                    let mut hcodes: Vec<String> = rows.flatten().collect();
                    rng.shuffle(&mut hcodes);
                    sample.inactive_with_hist = hcodes.into_iter().take(30).collect();
                }
            }
        }
    }

    // 10. LOINC-specific cohorts: LL answer lists, LP parts, LA answers, LG / refsets
    if uri == "http://loinc.org" {
        if let Ok(mut stmt) = db.prepare(
            "SELECT code FROM concept WHERE cs_id=?1 AND code LIKE 'LL%' AND active=1 LIMIT 200",
        ) && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            let mut lls: Vec<String> = rows.flatten().collect();
            rng.shuffle(&mut lls);
            sample.answer_lists = lls.into_iter().take(30).collect();
        }
        if let Ok(mut stmt) = db.prepare(
            "SELECT code FROM concept WHERE cs_id=?1 AND code LIKE 'LP%' AND active=1 LIMIT 300",
        ) && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            let mut lps: Vec<String> = rows.flatten().collect();
            rng.shuffle(&mut lps);
            sample.loinc_parts = lps.into_iter().take(40).collect();
        }
        if let Ok(mut stmt) = db.prepare(
            "SELECT code FROM concept WHERE cs_id=?1 AND code LIKE 'LA%' AND active=1 LIMIT 300",
        ) && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            let mut las: Vec<String> = rows.flatten().collect();
            rng.shuffle(&mut las);
            sample.loinc_answers = las.into_iter().take(40).collect();
        }
        if let Ok(mut stmt) = db.prepare(
            "SELECT code FROM concept WHERE cs_id=?1 AND code LIKE 'LG%' AND active=1 LIMIT 100",
        ) && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            sample.loinc_refsets = rows.flatten().take(30).collect();
        }
        if sample.loinc_refsets.is_empty()
            && tables.contains("resource")
            && let Ok(mut stmt) = db.prepare(
                "SELECT url FROM resource WHERE type='ValueSet' AND url IS NOT NULL LIMIT 30",
            )
            && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0))
        {
            sample.loinc_refsets = rows.flatten().collect();
        }
    }

    // 11. RxNorm-specific: real (prop_code, rxa_value) pairs from `identifier` where `property.code LIKE 'AUI:%'`
    if uri == "http://www.nlm.nih.gov/research/umls/rxnorm" && tables.contains("identifier") {
        let mut rel_props: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT code FROM property WHERE cs_id=?1 AND code NOT LIKE 'AUI:%' AND shape IN ('link', 'union')",
        ) && let Ok(rows) = stmt.query_map([cs_id], |r| r.get::<_, String>(0))
        {
            rel_props.extend(rows.flatten());
        }

        let mut aui_props: Vec<(i64, String)> = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT id, code FROM property WHERE cs_id=?1 AND code LIKE 'AUI:%' \
             AND shape='identifier' AND n_rows > 0 ORDER BY n_rows DESC LIMIT 30",
        ) && let Ok(rows) = stmt.query_map([cs_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        }) {
            aui_props = rows.flatten().collect();
        }

        let mut seen_auis: HashSet<(String, String)> = HashSet::new();
        let mut aui_pairs: Vec<(String, String)> = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT DISTINCT CAST(value AS TEXT) FROM identifier WHERE property_id=?1 AND value IS NOT NULL LIMIT 8",
        ) {
            for (pid, pcode) in aui_props {
                let stripped = pcode.strip_prefix("AUI:").unwrap_or(&pcode);
                let mut parts = stripped.splitn(2, ':');
                let rel = parts.next().unwrap_or("");
                let rela = parts.next().unwrap_or("");
                let filter_prop = if !rela.is_empty() && rel_props.contains(rela) {
                    rela
                } else if !rel.is_empty() && rel_props.contains(rel) {
                    rel
                } else if !rela.is_empty() {
                    rela
                } else if !rel.is_empty() {
                    rel
                } else {
                    continue;
                };

                if let Ok(rows) = stmt.query_map([pid], |r| r.get::<_, SqlValue>(0)) {
                    for val in rows.flatten().filter_map(sql_value_to_string) {
                        if val.is_empty() {
                            continue;
                        }
                        let pair = (filter_prop.to_string(), val);
                        if seen_auis.insert(pair.clone()) {
                            aui_pairs.push(pair);
                        }
                    }
                }
            }
        }
        rng.shuffle(&mut aui_pairs);
        sample.rxnorm_auis = aui_pairs.into_iter().take(60).collect();
    }

    // 12. OMOP-specific: real (omop_code, target_code) mappings by target system
    if uri == "https://fhir-terminology.ohdsi.org"
        && tables.contains("mapping")
        && let Ok(mut stmt) = db.prepare(
            "SELECT m.system, c.code, m.code FROM mapping m JOIN concept c ON c.id = m.concept_id LIMIT 500",
        )
        && let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, SqlValue>(0)?,
                r.get::<_, SqlValue>(1)?,
                r.get::<_, SqlValue>(2)?,
            ))
        })
    {
        for (tsys_v, ocode_v, tcode_v) in rows.flatten() {
            if let (Some(tsys), Some(ocode), Some(tcode)) = (
                sql_value_to_string(tsys_v),
                sql_value_to_string(ocode_v),
                sql_value_to_string(tcode_v),
            ) && !tsys.is_empty()
                && !ocode.is_empty()
                && !tcode.is_empty()
            {
                sample
                    .omop_mapped
                    .entry(tsys)
                    .or_default()
                    .push((ocode, tcode));
            }
        }
        for pairs in sample.omop_mapped.values_mut() {
            rng.shuffle(pairs);
            pairs.truncate(30);
        }
    }

    // 13. Languages present in meta.languages (fast) or item table
    if tables.contains("meta")
        && let Ok(val) = db.query_row(
            "SELECT value FROM meta WHERE key='languages' LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&val)
    {
        sample.languages = arr
            .into_iter()
            .filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string))
            .collect();
    }
    if sample.languages.is_empty()
        && tables.contains("item")
        && let Ok(mut stmt) = db.prepare(
            "SELECT DISTINCT language FROM item WHERE language IS NOT NULL AND language != '' LIMIT 30",
        )
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0))
    {
        sample.languages = rows.flatten().collect();
    }

    let displays: Vec<String> = sample.active_codes.iter().map(|(_, d)| d.clone()).collect();
    sample.words = extract_words(&displays, rng);
    sample
}

fn collect_concepts(concepts: &[Value], out: &mut Vec<(String, String)>) -> bool {
    let mut has_hier = false;
    for c in concepts {
        if let Some(code) = c
            .get("code")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let disp = c
                .get("display")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            out.push((code.to_string(), disp));
        }
        if let Some(children) = c.get("concept").and_then(Value::as_array)
            && !children.is_empty()
        {
            has_hier = true;
            collect_concepts(children, out);
        }
    }
    has_hier
}

fn collect_expansion_contains(contains: &[Value], out: &mut Vec<(String, String, String)>) {
    for item in contains {
        let sys_u = item.get("system").and_then(Value::as_str).unwrap_or("");
        let code = item.get("code").and_then(Value::as_str).unwrap_or("");
        let disp = item.get("display").and_then(Value::as_str).unwrap_or("");
        let is_abstract = item
            .get("abstract")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !sys_u.is_empty() && !code.is_empty() && !is_abstract {
            out.push((sys_u.to_string(), code.to_string(), disp.to_string()));
        }
        if out.len() < 40
            && let Some(sub) = item.get("contains").and_then(Value::as_array)
            && !sub.is_empty()
        {
            collect_expansion_contains(sub, out);
        }
    }
}

/// Sample FHIR CodeSystems, ValueSets, and ConceptMaps from installed Core + THO packages.
pub fn sample_packages(release: &str, rng: &mut Rng) -> PackageSample {
    let mut ps = PackageSample {
        release: release.to_string(),
        ..Default::default()
    };

    let mut cs_files: Vec<(String, PathBuf)> = Vec::new();
    let mut vs_files: Vec<(String, PathBuf)> = Vec::new();
    let mut cm_files: Vec<(String, PathBuf)> = Vec::new();

    for (space, pkg_root) in fhir_packages(release) {
        let pdir = pkg_root.join("package");
        let Ok(entries) = fs::read_dir(&pdir) else {
            continue;
        };
        let mut json_files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        json_files.sort();

        for f in json_files {
            let Some(name) = f.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("CodeSystem-") {
                cs_files.push((space.clone(), f));
            } else if name.starts_with("ValueSet-") {
                vs_files.push((space.clone(), f));
            } else if name.starts_with("ConceptMap-") {
                cm_files.push((space.clone(), f));
            }
        }
    }

    rng.shuffle(&mut cs_files);
    rng.shuffle(&mut vs_files);
    rng.shuffle(&mut cm_files);

    // Scan all CodeSystem files so rare supplements/examples/not-present are always captured
    // and cs_codes_by_url covers whole-system ValueSets for positive validation sampling.
    let mut cs_codes_by_url: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();

    for (space, f) in cs_files {
        let Ok(text) = fs::read_to_string(&f) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if doc.get("resourceType").and_then(Value::as_str) != Some("CodeSystem") {
            continue;
        }
        let Some(url) = doc
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let content = doc.get("content").and_then(Value::as_str).unwrap_or("");
        let mut concepts: Vec<(String, String)> = Vec::new();
        let has_hier = doc
            .get("concept")
            .and_then(Value::as_array)
            .is_some_and(|arr| collect_concepts(arr, &mut concepts));
        let prop_codes: Vec<String> = doc
            .get("property")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| p.get("code").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        let make_entry = |concepts_slice: &[(String, String)]| {
            json!({
                "id": doc.get("id").cloned().unwrap_or(Value::Null),
                "space": space,
                "url": url,
                "version": doc.get("version").cloned().unwrap_or(Value::Null),
                "codes": concepts_slice,
                "has_hierarchy": has_hier,
                "content": content,
                "caseSensitive": doc.get("caseSensitive").cloned().unwrap_or(Value::Null),
                "supplements": doc.get("supplements").cloned().unwrap_or(Value::Null),
                "properties": prop_codes,
            })
        };

        if matches!(content, "complete" | "fragment") {
            if concepts.is_empty() {
                continue;
            }
            let take20 = concepts.len().min(20);
            cs_codes_by_url
                .entry(url.to_string())
                .or_insert_with(|| concepts[..take20].to_vec());
            if ps.code_systems.len() < 140 {
                let take30 = concepts.len().min(30);
                ps.code_systems.push(make_entry(&concepts[..take30]));
            }
        } else if matches!(content, "supplement" | "example" | "not-present") {
            let take30 = concepts.len().min(30);
            let entry = make_entry(&concepts[..take30]);
            if content == "supplement" && ps.package_supplements.len() < 40 {
                ps.package_supplements.push(entry);
            } else if content == "example" && ps.package_examples.len() < 40 {
                ps.package_examples.push(entry);
            } else if content == "not-present" && ps.package_not_present.len() < 40 {
                ps.package_not_present.push(entry);
            }
        }
    }

    for (space, f) in vs_files.into_iter().take(220) {
        let Ok(text) = fs::read_to_string(&f) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if doc.get("resourceType").and_then(Value::as_str) != Some("ValueSet") {
            continue;
        }
        let Some(url) = doc
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let compose = doc.get("compose");
        let expansion = doc.get("expansion");
        let includes = compose
            .and_then(|c| c.get("include"))
            .and_then(Value::as_array);
        let has_compose = includes.is_some_and(|a| !a.is_empty());
        let exp_contains = expansion
            .and_then(|e| e.get("contains"))
            .and_then(Value::as_array);
        let has_expansion = exp_contains.is_some_and(|a| !a.is_empty());

        let mut members: Vec<(String, String, String)> = Vec::new();
        if let Some(arr) = exp_contains
            && !arr.is_empty()
        {
            collect_expansion_contains(arr, &mut members);
        }

        if let Some(inc_arr) = includes
            && !inc_arr.is_empty()
            && members.len() < 20
        {
            let has_exclude = compose
                .and_then(|c| c.get("exclude"))
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            for inc in inc_arr {
                let Some(sys_u) = inc
                    .get("system")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let inc_concepts = inc.get("concept").and_then(Value::as_array);
                let has_filter = inc
                    .get("filter")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());
                if let Some(carr) = inc_concepts
                    && !carr.is_empty()
                {
                    for c in carr.iter().take(15) {
                        if let Some(code) = c
                            .get("code")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            let disp = c
                                .get("display")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            members.push((sys_u.to_string(), code.to_string(), disp));
                        }
                    }
                } else if !has_filter
                    && !has_exclude
                    && let Some(cs_codes) = cs_codes_by_url.get(sys_u)
                {
                    for (code, disp) in cs_codes.iter().take(10) {
                        members.push((sys_u.to_string(), code.clone(), disp.clone()));
                    }
                }
            }
        }

        let mut seen_m: HashSet<(String, String)> = HashSet::new();
        let mut dedup_members: Vec<(String, String, String)> = Vec::new();
        for (s_u, code, disp) in members {
            if seen_m.insert((s_u.clone(), code.clone())) {
                dedup_members.push((s_u, code, disp));
                if dedup_members.len() >= 20 {
                    break;
                }
            }
        }

        ps.value_sets.push(json!({
            "id": doc.get("id").cloned().unwrap_or(Value::Null),
            "space": space,
            "url": url,
            "version": doc.get("version").cloned().unwrap_or(Value::Null),
            "members": dedup_members,
            "has_compose": has_compose,
            "has_expansion": has_expansion,
        }));
    }

    for (space, f) in cm_files.into_iter().take(80) {
        let Ok(text) = fs::read_to_string(&f) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if doc.get("resourceType").and_then(Value::as_str) != Some("ConceptMap") {
            continue;
        }
        let Some(url) = doc
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let mut pairs: Vec<(String, String, String)> = Vec::new();
        let mut source_codes: Vec<(String, String)> = Vec::new();
        let mut target_codes: Vec<(String, String, String)> = Vec::new();
        let mut has_unmapped = false;
        let mut has_depends_on = false;
        let mut has_product = false;

        if let Some(groups) = doc.get("group").and_then(Value::as_array) {
            for grp in groups {
                let src = grp.get("source").and_then(Value::as_str).unwrap_or("");
                let tgt = grp.get("target").and_then(Value::as_str).unwrap_or("");
                if grp.get("unmapped").is_some_and(|v| !v.is_null()) {
                    has_unmapped = true;
                }
                if let Some(elements) = grp.get("element").and_then(Value::as_array) {
                    for el in elements.iter().take(8) {
                        if let Some(code) = el
                            .get("code")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            && !src.is_empty()
                        {
                            pairs.push((src.to_string(), code.to_string(), tgt.to_string()));
                            source_codes.push((src.to_string(), code.to_string()));
                        }
                        if let Some(targets) = el.get("target").and_then(Value::as_array) {
                            for t in targets {
                                if t.get("dependsOn")
                                    .and_then(Value::as_array)
                                    .is_some_and(|a| !a.is_empty())
                                {
                                    has_depends_on = true;
                                }
                                if t.get("product")
                                    .and_then(Value::as_array)
                                    .is_some_and(|a| !a.is_empty())
                                {
                                    has_product = true;
                                }
                                if let Some(tcode) = t
                                    .get("code")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    && !tgt.is_empty()
                                {
                                    target_codes.push((
                                        tgt.to_string(),
                                        tcode.to_string(),
                                        src.to_string(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        let source_scope = doc
            .get("sourceUri")
            .or_else(|| doc.get("sourceCanonical"))
            .or_else(|| doc.get("sourceScopeUri"))
            .or_else(|| doc.get("sourceScopeCanonical"))
            .cloned()
            .unwrap_or(Value::Null);
        let target_scope = doc
            .get("targetUri")
            .or_else(|| doc.get("targetCanonical"))
            .or_else(|| doc.get("targetScopeUri"))
            .or_else(|| doc.get("targetScopeCanonical"))
            .cloned()
            .unwrap_or(Value::Null);

        if !pairs.is_empty() || !target_codes.is_empty() {
            pairs.truncate(10);
            source_codes.truncate(12);
            target_codes.truncate(12);
            ps.concept_maps.push(json!({
                "id": doc.get("id").cloned().unwrap_or(Value::Null),
                "space": space,
                "url": url,
                "version": doc.get("version").cloned().unwrap_or(Value::Null),
                "pairs": pairs,
                "source_codes": source_codes,
                "target_codes": target_codes,
                "has_unmapped": has_unmapped,
                "has_depends_on": has_depends_on,
                "has_product": has_product,
                "source_scope": source_scope,
                "target_scope": target_scope,
            }));
        }
    }

    ps
}

/// Sample all matched editions and FHIR packages into a deterministic [`FuzzCorpus`].
pub fn sample_corpus(editions: &[MatchedEdition], seed: u64, releases: &[String]) -> FuzzCorpus {
    let mut rng = Rng::seed(seed);
    let mut corpus = FuzzCorpus::default();
    for ed in editions {
        let s = sample_edition(ed, &mut rng);
        corpus
            .by_system
            .entry(s.system.clone())
            .or_default()
            .push(s.clone());
        corpus.editions.insert(ed.name.clone(), s);
    }
    for rel in releases {
        let ps = sample_packages(rel, &mut rng);
        corpus.packages.insert(rel.clone(), ps);
    }
    corpus
}
