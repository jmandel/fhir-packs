//! Pure-Rust FHIRsmith classic LOINC (`Loinc_*.db`) -> `tx-terminology/1` edition importer.
//!
//! Direct Rust port of `import-loinc-v2-classic.module.js` + `import-loinc-v2.module.js`
//! (`loincCatalog`, `loincCodeSystem`, `loincWalk`, `hierarchyCheck`, `writeOrders`) and
//! `sqlite-v2/numbering.js` (`numberConcepts`).

use super::sql_util::{compare_codes, number_concepts, push_property};
use crate::writer::{
    PropertySpec, Result, Writer, check_dest_overwrite, open_readonly, source_info,
};
use fhirsmith_next::edition::reading::FILTER_CODE_NOT_VALID;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

const LOINC: &str = "http://loinc.org";
const PROP: &str = "http://loinc.org/property";
const DISCOURAGED: &str = "DISCOURAGED";
const HIER_CHILD: u32 = 0x8000_0000;

// Sort keys: siblings and roots are ordered by kind first, then code.
const KIND_TERM: u8 = 0;
const KIND_PART: u8 = 1;
const KIND_LIST: u8 = 2;
const KIND_ANSWER: u8 = 3;
const KIND_NODE: u8 = 4;

const ORDER_TYPE_PART: i64 = 2;

const REQUIRED_TABLES: &[&str] = &[
    "Codes",
    "Relationships",
    "RelationshipTypes",
    "Properties",
    "PropertyTypes",
    "PropertyValues",
    "Descriptions",
    "DescriptionTypes",
    "Languages",
    "StatusCodes",
    "Closure",
    "Config",
];

/// Exact property code order from `PART_LINK` values + `CLASS` in `import-loinc-v2.module.js`.
const PART_LINK_PROPS: &[&str] = &[
    "COMPONENT",
    "PROPERTY",
    "TIME_ASPCT",
    "SYSTEM",
    "SCALE_TYP",
    "METHOD_TYP",
    "document-kind",
    "document-role",
    "document-setting",
    "document-subject-matter-domain",
    "document-type-of-service",
    "rad-anatomic-location-imaging-focus",
    "rad-anatomic-location-laterality",
    "rad-anatomic-location-laterality-presence",
    "rad-anatomic-location-region-imaged",
    "rad-guidance-for-action",
    "rad-guidance-for-approach",
    "rad-guidance-for-object",
    "rad-guidance-for-presence",
    "rad-maneuver-maneuver-type",
    "rad-modality-modality-subtype",
    "rad-modality-modality-type",
    "rad-pharmaceutical-route",
    "rad-pharmaceutical-substance-given",
    "rad-reason-for-exam",
    "rad-subject",
    "rad-timing",
    "rad-view-aggregation",
    "rad-view-view-type",
    "CLASS",
];

/// Exact literal property code order from `LITERALS` in `import-loinc-v2.module.js`.
const LITERAL_PROPS: &[&str] = &[
    "CLASSTYPE",
    "ORDER_OBS",
    "EXAMPLE_UNITS",
    "EXAMPLE_UCUM_UNITS",
    "PanelType",
    "AskAtOrderEntry",
    "UNITSREQUIRED",
    "Copyright",
    "ValidHL7AttachmentRequest",
    "STATUS",
];

const CLASSTYPE_LABELS: &[(&str, &str)] = &[
    ("1", "Laboratory class"),
    ("2", "Clinical class"),
    ("3", "Claims attachment"),
    ("4", "Surveys"),
];

fn classtype_code(v: &str) -> &str {
    match v {
        "Laboratory class" => "1",
        "Clinical class" => "2",
        "Claims attachment" => "3",
        "Surveys" => "4",
        other => other,
    }
}

fn is_skip_rel(name: &str) -> bool {
    matches!(name, "child" | "AnswerList" | "N/A")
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
        _ => format!("loinc-{version}.db"),
    };
    dest_dir_or_file.join(filename)
}

/// Whole-system walk matching `import-loinc-v2.module.js` `loincWalk`.
fn loinc_walk(source_order: &[(i64, i64)], child_links: &HashMap<u32, Vec<u32>>) -> Vec<u32> {
    let n = source_order.len();
    let mut roots: Vec<u32> = (0..n as u32).collect();
    roots.sort_by_key(|&i| source_order[i as usize]);

    let mut place = vec![u32::MAX; n];
    let mut placed_count = 0u32;
    let mut stack: Vec<u32> = Vec::new();
    for r in roots {
        if place[r as usize] != u32::MAX {
            continue;
        }
        stack.push(r);
        while let Some(i) = stack.pop() {
            let iu = i as usize;
            if place[iu] != u32::MAX {
                continue;
            }
            place[iu] = placed_count;
            placed_count += 1;
            if source_order[iu].0 == ORDER_TYPE_PART
                && let Some(kids) = child_links.get(&i)
            {
                for &child in kids.iter().rev() {
                    if place[child as usize] == u32::MAX {
                        stack.push(child);
                    }
                }
            }
        }
    }
    place
}

struct HierEntries {
    xs: Vec<u32>,
    others: Vec<u32>,
    child: Vec<u8>,
}

struct HierCheckStats {
    concepts: usize,
    upstream_entries: usize,
    concepts_differing: usize,
    with_extra_links: usize,
    with_missing_links: usize,
}

/// Exact match to `import-loinc-v2.module.js` `hierarchyCheck`.
fn hierarchy_check(
    n: usize,
    hier: &HierEntries,
    parent_links: &[(u32, u32, u32)],
) -> HierCheckStats {
    let mut up: Vec<Vec<(u32, u8)>> = vec![Vec::new(); n];
    for k in 0..hier.xs.len() {
        up[hier.xs[k] as usize].push((hier.others[k], hier.child[k]));
    }
    let mut from_links: Vec<Vec<(u32, u32, u8)>> = vec![Vec::new(); n];
    for &(c, p, seq) in parent_links {
        from_links[c as usize].push((seq, p, 0));
        from_links[p as usize].push((seq, c, 1));
    }
    let mut differ = 0usize;
    let mut extra = 0usize;
    let mut missing = 0usize;
    for x in 0..n {
        let a = &up[x];
        let l = &mut from_links[x];
        l.sort_by_key(|e| e.0);
        let same = a.len() == l.len()
            && a.iter()
                .zip(l.iter())
                .all(|(&(ao, ac), &(_, lo, lc))| ao == lo && ac == lc);
        if !same {
            differ += 1;
            if l.len() > a.len() {
                extra += 1;
            } else if l.len() < a.len() {
                missing += 1;
            }
        }
    }
    HierCheckStats {
        concepts: n,
        upstream_entries: hier.xs.len(),
        concepts_differing: differ,
        with_extra_links: extra,
        with_missing_links: missing,
    }
}

/// Exact match to `sqlite-v2/orders.js` `hierarchyArrays`.
fn hierarchy_arrays(n: usize, hier: &HierEntries, id_of: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let mut start = vec![0u32; n + 2];
    for &x in &hier.xs {
        let cid = id_of[x as usize] as usize;
        start[cid + 1] += 1;
    }
    for i in 1..start.len() {
        start[i] += start[i - 1];
    }
    let mut entries = vec![0u32; hier.xs.len()];
    let mut fill = start.clone();
    for k in 0..hier.xs.len() {
        let cid = id_of[hier.xs[k] as usize] as usize;
        let other = id_of[hier.others[k] as usize];
        let val = other | if hier.child[k] != 0 { HIER_CHILD } else { 0 };
        let pos = fill[cid] as usize;
        entries[pos] = val;
        fill[cid] += 1;
    }
    (start, entries)
}

fn load_i64_str_map(db: &Connection, sql: &str) -> Result<HashMap<i64, String>> {
    let mut stmt = db.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for r in rows {
        let (k, v) = r.map_err(|e| e.to_string())?;
        out.insert(k, v);
    }
    Ok(out)
}

/// meta `ix.ix_word.names`: the names the word index of this system holds.
pub const WORD_NAMES: &str =
    r#"{"display":"en","items":{"designations":true,"excludeUses":["RELATEDNAMES2"]}}"#;

/// Convert a FHIRsmith classic LOINC SQLite database (`Loinc_*.db`) into a `tx-terminology/1` edition.
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    version_override: Option<&str>,
    name_override: Option<&str>,
    force: bool,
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
                "not a classic LOINC db (no {t} table): {}",
                source.display()
            ));
        }
    }

    let conf = load_i64_str_map(&src, "SELECT ConfigKey, Value FROM Config")?;
    let detected_version = conf.get(&2).filter(|v| !v.is_empty()).cloned();
    let version = match (
        version_override.map(str::trim).filter(|v| !v.is_empty()),
        detected_version,
    ) {
        (Some(v), Some(detected)) if v != detected && !force => {
            return Err(format!(
                "LOINC version mismatch: --version '{v}' does not match source Config version '{detected}' in {} (pass --force to override)",
                source.display()
            ));
        }
        (Some(v), _) => v.to_owned(),
        (None, Some(detected)) => detected,
        (None, None) => {
            return Err(format!(
                "no version: pass one (classic Config has no key 2): {}",
                source.display()
            ));
        }
    };

    let dest = resolve_dest(dest_dir_or_file, &version, name_override);
    check_dest_overwrite(&dest)?;
    let src_info = source_info(source)?;

    let status_name = load_i64_str_map(&src, "SELECT StatusKey, Description FROM StatusCodes")?;
    let rel_name = load_i64_str_map(
        &src,
        "SELECT RelationshipTypeKey, Description FROM RelationshipTypes",
    )?;
    let prop_name = load_i64_str_map(
        &src,
        "SELECT PropertyTypeKey, Description FROM PropertyTypes",
    )?;
    let desc_name = load_i64_str_map(
        &src,
        "SELECT DescriptionTypeKey, Description FROM DescriptionTypes",
    )?;
    let lang_code = load_i64_str_map(&src, "SELECT LanguageKey, Code FROM Languages")?;

    // Pass 1: Read Codes in (Type, CodeKey) order.
    let mut codes: Vec<String> = Vec::new();
    let mut active: Vec<bool> = Vec::new();
    let mut display: Vec<String> = Vec::new();
    let mut sort_key: Vec<u8> = Vec::new();
    let mut status_val: Vec<Option<String>> = Vec::new();
    let mut source_order: Vec<(i64, i64)> = Vec::new();
    let mut code_key_to_idx: HashMap<i64, u32> = HashMap::new();
    let mut code_to_idx: HashMap<String, u32> = HashMap::new();

    let mut blank_codes_dropped = 0u64;
    let mut hierarchy_nodes = 0u64;

    {
        let mut stmt = src
            .prepare(
                "SELECT CodeKey, Code, Type, RelationshipKey, StatusKey, Description \
                 FROM Codes ORDER BY Type, CodeKey",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let code_key: i64 = r.get(0).map_err(|e| e.to_string())?;
            let raw_code: Option<String> = r.get(1).map_err(|e| e.to_string())?;
            let code = raw_code.as_deref().unwrap_or("").trim();
            if code.is_empty() {
                blank_codes_dropped += 1;
                continue;
            }
            let r_type: i64 = r.get(2).map_err(|e| e.to_string())?;
            let rel_key: Option<i64> = r.get(3).map_err(|e| e.to_string())?;
            let status_key: i64 = r.get(4).map_err(|e| e.to_string())?;
            let raw_desc: Option<String> = r.get(5).map_err(|e| e.to_string())?;

            let node = r_type == 2 && rel_key == Some(0) && status_key == 0;
            if node {
                hierarchy_nodes += 1;
            }
            let st = if status_key != 0 {
                status_name.get(&status_key).cloned()
            } else {
                None
            };

            let idx = if let Some(&existing) = code_to_idx.get(code) {
                existing
            } else {
                let i = codes.len() as u32;
                let desc_trimmed = raw_desc.as_deref().unwrap_or("").trim();
                let disp = if desc_trimmed.is_empty() {
                    code.to_owned()
                } else {
                    desc_trimmed.to_owned()
                };
                let sk = if node {
                    KIND_NODE
                } else {
                    match r_type {
                        1 => KIND_TERM,
                        2 => KIND_PART,
                        3 => KIND_LIST,
                        4 => KIND_ANSWER,
                        _ => KIND_NODE,
                    }
                };
                let code_owned = code.to_owned();
                code_to_idx.insert(code_owned.clone(), i);
                codes.push(code_owned);
                active.push(st.as_deref() != Some(DISCOURAGED));
                display.push(disp);
                sort_key.push(sk);
                status_val.push(st);
                source_order.push((r_type, code_key));
                i
            };
            code_key_to_idx.insert(code_key, idx);
        }
    }
    drop(code_to_idx);

    let n = codes.len();

    // Pass 2: Collect active `parent` edges for active-first topological concept numbering.
    let parent_rel_keys: Vec<i64> = rel_name
        .iter()
        .filter_map(|(&k, v)| (v == "parent").then_some(k))
        .collect();
    let mut parent_edges_for_num: Vec<(u32, u32)> = Vec::new();
    for pk in parent_rel_keys {
        let mut stmt = src
            .prepare(
                "SELECT SourceKey, TargetKey FROM Relationships WHERE RelationshipTypeKey = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([pk]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let s_key: i64 = r.get(0).map_err(|e| e.to_string())?;
            let t_key: i64 = r.get(1).map_err(|e| e.to_string())?;
            if let (Some(&c), Some(&p)) = (code_key_to_idx.get(&s_key), code_key_to_idx.get(&t_key))
            {
                parent_edges_for_num.push((c, p));
            }
        }
    }

    let (order, id_of, active_count) =
        number_concepts(codes.len(), &active, &parent_edges_for_num, |a, b| {
            let (ai, bi) = (a as usize, b as usize);
            sort_key[ai]
                .cmp(&sort_key[bi])
                .then_with(|| compare_codes(&codes[ai], &codes[bi]))
        });
    drop(parent_edges_for_num);

    // Create output tx-terminology/1 database.
    let mut w = Writer::create(&dest)?;
    w.db.execute_batch("PRAGMA cache_size = -256000;")
        .map_err(|e| e.to_string())?;

    let cs_desc = format!("LOINC {version} (FHIRsmith classic db)");
    w.db.execute(
        "INSERT INTO code_system (cs_id, uri, version, name, title, description, release_date, \
         content, case_sensitive, hierarchy_meaning, default_language, compositional, served, \
         concept_count, active_count, resource) \
         VALUES (1, ?1, ?2, 'LOINC', 'Logical Observation Identifier Names and Codes (LOINC)', \
         ?3, NULL, 'complete', 1, 'is-a', 'en-US', NULL, 1, ?4, ?5, NULL)",
        params![LOINC, &version, &cs_desc, n as i64, active_count as i64],
    )
    .map_err(|e| e.to_string())?;

    for (key, value) in meta() {
        w.set_meta(key, value);
    }

    // Build exact LOINC catalog (matching import-loinc-v2.module.js loincCatalog).
    // Keep `ordered = 1` ONLY on `Answer` (matching JS: `Catalog::load` uses the first
    // `ordered = 1` link property as the answer-list relation `cat.list`).
    let parent_pid = w.add_property(
        PropertySpec::new("parent", "link")
            .uri(format!("{PROP}/parent"))
            .display("parent")
            .subsumption(true)
            .by_target(true),
    );
    let mut part_prop: HashMap<String, i64> = HashMap::new();
    for &c in PART_LINK_PROPS {
        let pid = w.add_property(
            PropertySpec::new(c, "link")
                .uri(format!("{PROP}/{c}"))
                .display(c),
        );
        part_prop.insert(c.to_owned(), pid);
    }
    let mut lit_prop_by_name: HashMap<String, i64> = HashMap::new();
    for &c in LITERAL_PROPS {
        let pid = w.add_property(
            PropertySpec::new(c, "literal")
                .uri(format!("{PROP}/{c}"))
                .display(c)
                .fhir_type("string"),
        );
        lit_prop_by_name.insert(c.to_owned(), pid);
    }
    let answer_pid = w.add_property(
        PropertySpec::new("Answer", "link")
            .uri(format!("{PROP}/Answer"))
            .display("Answer")
            .ordered(true),
    );
    let answers_for_pid = w.add_property(
        PropertySpec::new("answers-for", "link")
            .uri(format!("{PROP}/answers-for"))
            .display("answers-for"),
    );
    let _child_pid = w.add_property(
        PropertySpec::new("child", "link")
            .uri(format!("{PROP}/child"))
            .display("child")
            .inverse_of(parent_pid),
    );
    let list_links_pid = w.add_property(
        PropertySpec::new("Answer|answers-for", "union")
            .display("Answer and answers-for")
            .filterable(false),
    );
    w.db.execute(
        "INSERT OR IGNORE INTO property_member (parent_id, child_id) VALUES (?1, ?2)",
        params![list_links_pid, answer_pid],
    )
    .map_err(|e| e.to_string())?;
    w.db.execute(
        "INSERT OR IGNORE INTO property_member (parent_id, child_id) VALUES (?1, ?2)",
        params![list_links_pid, answers_for_pid],
    )
    .map_err(|e| e.to_string())?;
    let _answer_list_pid = w.add_property(
        PropertySpec::new("AnswerList", "link")
            .uri(format!("{PROP}/AnswerList"))
            .display("AnswerList")
            .inverse_of(list_links_pid),
    );
    let ancestor_pid = w.add_property(
        PropertySpec::new("ancestor", "link")
            .uri(format!("{PROP}/ancestor"))
            .display("ancestor (PATH_TO_ROOT)"),
    );
    w.property_mut(parent_pid).closure_from = Some(ancestor_pid);

    let classtype_pid = lit_prop_by_name["CLASSTYPE"];
    let status_pid = lit_prop_by_name["STATUS"];
    for &(val, label) in CLASSTYPE_LABELS {
        w.db.execute(
            "INSERT OR IGNORE INTO value_label (property_id, value, display) VALUES (?1, ?2, ?3)",
            params![classtype_pid, val, label],
        )
        .map_err(|e| e.to_string())?;
    }

    // Write concepts in 1..=N order, plus STATUS literals.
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
            let cid = (k + 1) as i64;
            let iu = idx as usize;
            ins_concept
                .execute(params![
                    cid,
                    &codes[iu],
                    i64::from(active[iu]),
                    &display[iu]
                ])
                .map_err(|e| e.to_string())?;
            if let Some(ref st) = status_val[iu]
                && !st.is_empty()
            {
                ins_lit
                    .execute(params![cid, status_pid, st])
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    drop(codes);
    drop(active);
    drop(display);
    drop(sort_key);
    drop(status_val);
    drop(order);

    let mut links_to_dropped = 0u64;

    // Stream Properties -> literal.
    {
        let mut lit_by_type_key: HashMap<i64, i64> = HashMap::new();
        let mut ins_lit =
            w.db.prepare(
                "INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) \
                 VALUES (?1, ?2, 0, ?3, 1)",
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = src
            .prepare(
                "SELECT p.CodeKey, p.PropertyTypeKey, v.Value \
                 FROM Properties p JOIN PropertyValues v ON v.PropertyValueKey = p.PropertyValueKey \
                 ORDER BY p.PropertyKey",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let ck: i64 = r.get(0).map_err(|e| e.to_string())?;
            let tk: i64 = r.get(1).map_err(|e| e.to_string())?;
            let raw_val: Option<String> = r.get(2).map_err(|e| e.to_string())?;
            let Some(&idx) = code_key_to_idx.get(&ck) else {
                links_to_dropped += 1;
                continue;
            };
            let trimmed = raw_val.as_deref().unwrap_or("").trim();
            if trimmed.is_empty() {
                continue;
            }
            let pname = prop_name.get(&tk).map(String::as_str);
            let pid = if let Some(&p) = lit_by_type_key.get(&tk) {
                p
            } else {
                let code = pname
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("property-{tk}"));
                let p = if let Some(&existing) = lit_prop_by_name.get(&code) {
                    existing
                } else {
                    let new_p = push_property(
                        &mut w.properties,
                        PropertySpec::new(&code, "literal")
                            .uri(format!("{PROP}/{code}"))
                            .display(&code)
                            .fhir_type("string"),
                    );
                    lit_prop_by_name.insert(code, new_p);
                    new_p
                };
                lit_by_type_key.insert(tk, p);
                p
            };
            let val = if pname == Some("CLASSTYPE") {
                classtype_code(trimmed)
            } else {
                trimmed
            };
            ins_lit
                .execute(params![id_of[idx as usize] as i64, pid, val])
                .map_err(|e| e.to_string())?;
        }
    }

    // Stream Relationships -> link (preserving exact RelationshipKey row order as seq,
    // and 1-based per-list seq for Answer).
    let mut child_links: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut child_seen: HashSet<(u32, u32)> = HashSet::new();
    let mut hier = HierEntries {
        xs: Vec::new(),
        others: Vec::new(),
        child: Vec::new(),
    };
    let mut hier_seen: HashSet<(u8, i64, i64)> = HashSet::new();
    let mut parent_links: Vec<(u32, u32, u32)> = Vec::new();
    let mut parent_link_seen: HashSet<(u32, u32)> = HashSet::new();
    let mut unknown_rel_types: BTreeMap<String, u64> = BTreeMap::new();

    {
        let mut rel_prop_by_key: HashMap<i64, Option<i64>> = HashMap::new();
        let mut answer_seq: HashMap<u32, i64> = HashMap::new();
        let mut ins_link = w
            .db
            .prepare(
                "INSERT OR IGNORE INTO link (subject_id, property_id, group_id, target_id, active, seq) \
                 VALUES (?1, ?2, 0, ?3, 1, ?4)",
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = src
            .prepare(
                "SELECT RelationshipTypeKey, SourceKey, TargetKey \
                 FROM Relationships ORDER BY RelationshipKey",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        let mut row: u32 = 0;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            row += 1;
            let tk: i64 = r.get(0).map_err(|e| e.to_string())?;
            let s_key: i64 = r.get(1).map_err(|e| e.to_string())?;
            let g_key: i64 = r.get(2).map_err(|e| e.to_string())?;
            let rname = rel_name.get(&tk).map(String::as_str);

            let s_opt = code_key_to_idx.get(&s_key).copied();
            let g_opt = code_key_to_idx.get(&g_key).copied();

            if let (Some(s), Some(g)) = (s_opt, g_opt) {
                if rname == Some("child") && child_seen.insert((s, g)) {
                    child_links.entry(s).or_default().push(g);
                }
                if matches!(rname, Some("parent" | "child")) {
                    let is_child = u8::from(rname == Some("child"));
                    if hier_seen.insert((is_child, s_key, g_key)) {
                        hier.xs.push(s);
                        hier.others.push(g);
                        hier.child.push(is_child);
                    }
                }
            }

            let pid_opt = if let Some(&cached) = rel_prop_by_key.get(&tk) {
                cached
            } else {
                let resolved = match rname {
                    None => None,
                    Some(name) if is_skip_rel(name) => None,
                    Some("parent") => Some(parent_pid),
                    Some("Answer") => Some(answer_pid),
                    Some("answers-for") => Some(answers_for_pid),
                    Some(name) => {
                        if let Some(&p) = part_prop.get(name) {
                            Some(p)
                        } else {
                            let new_p = push_property(
                                &mut w.properties,
                                PropertySpec::new(name, "link")
                                    .uri(format!("{PROP}/{name}"))
                                    .display(name),
                            );
                            part_prop.insert(name.to_owned(), new_p);
                            Some(new_p)
                        }
                    }
                };
                rel_prop_by_key.insert(tk, resolved);
                resolved
            };

            let Some(pid) = pid_opt else {
                if rname.is_none() {
                    *unknown_rel_types.entry(tk.to_string()).or_insert(0) += 1;
                }
                continue;
            };

            let (Some(s), Some(t)) = (s_opt, g_opt) else {
                links_to_dropped += 1;
                continue;
            };

            let s_cid = id_of[s as usize] as i64;
            let t_cid = id_of[t as usize] as i64;
            if pid == answer_pid {
                let k = answer_seq.entry(s).or_insert(0);
                *k += 1;
                ins_link
                    .execute(params![s_cid, pid, t_cid, *k])
                    .map_err(|e| e.to_string())?;
            } else {
                ins_link
                    .execute(params![s_cid, pid, t_cid, row as i64])
                    .map_err(|e| e.to_string())?;
                if pid == parent_pid && parent_link_seen.insert((s, t)) {
                    parent_links.push((s, t, row));
                }
            }
        }
    }
    drop(child_seen);
    drop(hier_seen);
    drop(parent_link_seen);

    // Stream Closure -> ancestor links.
    let mut ancestor_pairs = 0u64;
    {
        let mut ins_link = w
            .db
            .prepare(
                "INSERT OR IGNORE INTO link (subject_id, property_id, group_id, target_id, active, seq) \
                 VALUES (?1, ?2, 0, ?3, 1, NULL)",
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = src
            .prepare(
                "SELECT AncestorKey, DescendentKey FROM Closure ORDER BY DescendentKey, AncestorKey",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let a_key: i64 = r.get(0).map_err(|e| e.to_string())?;
            let d_key: i64 = r.get(1).map_err(|e| e.to_string())?;
            let (Some(&a), Some(&d)) = (code_key_to_idx.get(&a_key), code_key_to_idx.get(&d_key))
            else {
                continue;
            };
            if a == d {
                continue;
            }
            ins_link
                .execute(params![
                    id_of[d as usize] as i64,
                    ancestor_pid,
                    id_of[a as usize] as i64
                ])
                .map_err(|e| e.to_string())?;
            ancestor_pairs += 1;
        }
    }

    // Stream Descriptions -> item + item_use (item IDs strictly > N).
    let mut item_count = 0u64;
    {
        let mut use_ids: HashMap<String, i64> = HashMap::new();
        let mut ins_use = w
            .db
            .prepare("INSERT INTO item_use (use_id, system, code, display) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        let mut ins_item =
            w.db.prepare(
                "INSERT INTO item (id, concept_id, kind, external_id, cs_id, language, use_id, \
                 text, active, preferred, rank) \
                 VALUES (?1, ?2, 0, NULL, 1, ?3, ?4, ?5, 1, ?6, NULL)",
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = src
            .prepare(
                "SELECT CodeKey, LanguageKey, DescriptionTypeKey, Value \
                 FROM Descriptions ORDER BY DescriptionKey",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        let mut next_item_id = (n as i64) + 1;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let ck: i64 = r.get(0).map_err(|e| e.to_string())?;
            let lk: i64 = r.get(1).map_err(|e| e.to_string())?;
            let tk: i64 = r.get(2).map_err(|e| e.to_string())?;
            let raw_val: Option<String> = r.get(3).map_err(|e| e.to_string())?;
            let term = raw_val.as_deref().unwrap_or("").trim();
            let Some(&idx) = code_key_to_idx.get(&ck) else {
                continue;
            };
            if term.is_empty() {
                continue;
            }
            let language = lang_code
                .get(&lk)
                .map(String::as_str)
                .filter(|s| !s.is_empty());
            let use_code = desc_name
                .get(&tk)
                .map(String::as_str)
                .filter(|s| !s.is_empty());
            let use_id = if let Some(u) = use_code {
                if let Some(&id) = use_ids.get(u) {
                    Some(id)
                } else {
                    let id = (use_ids.len() + 1) as i64;
                    ins_use
                        .execute(params![id, LOINC, u, u])
                        .map_err(|e| e.to_string())?;
                    use_ids.insert(u.to_owned(), id);
                    Some(id)
                }
            } else {
                None
            };
            let preferred =
                i64::from(use_code == Some("LONG_COMMON_NAME") && language == Some("en-US"));
            ins_item
                .execute(params![
                    next_item_id,
                    id_of[idx as usize] as i64,
                    language,
                    use_id,
                    term,
                    preferred
                ])
                .map_err(|e| e.to_string())?;
            next_item_id += 1;
            item_count += 1;
        }
    }

    // Optional ExternalMappings + ExternalCodes.
    let mut mapping_count = 0u64;
    if tables.contains("ExternalMappings") && tables.contains("ExternalCodes") {
        let mut ins_map =
            w.db.prepare(
                "INSERT OR IGNORE INTO mapping (concept_id, property_id, system, version, code, \
                 display, relationship) VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = src
            .prepare(
                "SELECT m.CodeKey, e.System, e.Version, e.Code, e.Display, m.Equivalence \
                 FROM ExternalMappings m JOIN ExternalCodes e ON e.ExternalCodeKey = m.ExternalCodeKey \
                 ORDER BY m.ExternalMappingKey",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let ck: i64 = r.get(0).map_err(|e| e.to_string())?;
            let system: Option<String> = r.get(1).map_err(|e| e.to_string())?;
            let ver: Option<String> = r.get(2).map_err(|e| e.to_string())?;
            let code: Option<String> = r.get(3).map_err(|e| e.to_string())?;
            let disp: Option<String> = r.get(4).map_err(|e| e.to_string())?;
            let equiv: Option<String> = r.get(5).map_err(|e| e.to_string())?;
            let Some(&idx) = code_key_to_idx.get(&ck) else {
                continue;
            };
            let Some(sys) = system.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(cd) = code.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let ver_opt = ver.as_deref().filter(|s| !s.is_empty());
            let disp_opt = disp.as_deref().filter(|s| !s.is_empty());
            let rel = equiv
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("equivalent");
            ins_map
                .execute(params![
                    id_of[idx as usize] as i64,
                    sys,
                    ver_opt,
                    cd,
                    disp_opt,
                    rel
                ])
                .map_err(|e| e.to_string())?;
            mapping_count += 1;
        }
    }
    drop(src);

    // Derived-by-importer ix_order arrays: rank, ids, walk, and optional hier_start / hier.
    let walk_place = loinc_walk(&source_order, &child_links);
    drop(child_links);

    let mut order_rows: Vec<(u32, i64, u32)> = (0..n)
        .map(|i| (id_of[i], source_order[i].1, walk_place[i]))
        .collect();
    // rank and ids ordered by CodeKey (matching writeOrders in import-loinc-v2.module.js).
    order_rows.sort_by_key(|r| r.1);
    let mut rank = vec![0u32; n + 1];
    let mut ids = vec![0u32; n + 1];
    for (k, &(cid, _, _)) in order_rows.iter().enumerate() {
        rank[cid as usize] = k as u32;
        ids[k] = cid;
    }
    // walk ordered by walk_place.
    order_rows.sort_by_key(|r| r.2);
    let walk: Vec<u32> = order_rows.iter().map(|r| r.0).collect();

    w.write_order("rank", &rank, None)?;
    w.write_order("ids", &ids, None)?;
    w.write_order("walk", &walk, Some(walk.len()))?;

    let hcheck = hierarchy_check(n, &hier, &parent_links);
    let store_hier = hcheck.concepts_differing > 0;
    if store_hier {
        let (hier_start, hier_entries) = hierarchy_arrays(n, &hier, &id_of);
        w.write_order("hier_start", &hier_start, None)?;
        w.write_order("hier", &hier_entries, None)?;
    }

    let importer_stats = json!({
        "blankCodesDropped": blank_codes_dropped,
        "linksToDropped": links_to_dropped,
        "unknownRelationshipTypes": unknown_rel_types,
        "hierarchyNodes": hierarchy_nodes,
        "ancestorPairs": ancestor_pairs,
        "mappings": mapping_count,
        "hierarchyOrder": {
            "concepts": hcheck.concepts,
            "upstreamEntries": hcheck.upstream_entries,
            "conceptsDiffering": hcheck.concepts_differing,
            "withExtraLinks": hcheck.with_extra_links,
            "withMissingLinks": hcheck.with_missing_links,
        },
        "hierarchyArraysStored": store_hier,
    });

    {
        let version: String =
            w.db.query_row("SELECT version FROM code_system WHERE served=1", [], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        w.merge_resource(super::system_resource("http://loinc.org", &version))?;
    }
    write_designation_ranks(&w.db)?;
    // the relationship types the release has no rows of, and copyright as LOINC / 3rdParty
    {
        let present: HashSet<String> = w.properties.iter().map(|p| p.code.clone()).collect();
        for code in KNOWN_RELATIONSHIPS {
            if !present.contains(*code) {
                w.add_property(relationship_property(code));
            }
        }
        let source = lit_prop_by_name.get("Copyright").copied();
        let pid = w.add_property(copyright_property());
        write_copyright_values(&w.db, pid, source)?;
    }
    w.set_rules(catalog_rule);
    for (code, property) in ITEM_USES {
        w.db.execute(
            "UPDATE item_use SET reported_as = ?2 WHERE code = ?1",
            params![code, property],
        )
        .map_err(|e| e.to_string())?;
    }
    super::write_use_roles(&w.db, "http://loinc.org")?;
    let done = w.finish("tx-import/loinc-v2-classic", &[src_info], &importer_stats)?;
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    Ok(json!({
        "path": dest.display().to_string(),
        "version": version,
        "concepts": n,
        "activeConcepts": active_count,
        "items": item_count,
        "importerStats": importer_stats,
        "indexes": done["indexes"],
        "fileBytes": done["fileBytes"],
        "seconds": elapsed,
    }))
}

/// The meta keys every LOINC file gets.
/// The item uses whose items LOINC reports as a property, not as designations
/// (`item_use.reported_as`).
pub const ITEM_USES: &[(&str, &str)] = &[("RELATEDNAMES2", "RELATEDNAMES2")];
/// The uses whose text is accepted as a display (`item_use.role` `name`).
pub const USE_ROLES: &[(&str, &str)] = &[
    ("LONG_COMMON_NAME", "name"),
    ("SHORTNAME", "name"),
    ("LinguisticVariantDisplayName", "name"),
];

/// cs-loinc.js LOINC_MAPS: target system, key.
pub const IMPLICIT_MAPS: &[(&str, &str)] = &[
    ("http://loinc.org", "loinc"),
    ("http://pubchem.ncbi.nlm.nih.gov", "ncbi"),
    ("http://snomed.info/sct", "sct"),
    (
        "http://www.cms.gov/Medicare/Coding/HCPCSReleaseCodeSets",
        "hcpcs",
    ),
    ("http://www.genenames.org", "gene-names"),
    ("http://www.nlm.nih.gov/research/umls/rxnorm", "rxnorm"),
    ("https://www.ebi.ac.uk/chebi", "chebi"),
    ("https://www.ncbi.nlm.nih.gov/clinvar", "ncbi-clinvar"),
    ("https://www.ncbi.nlm.nih.gov/gene", "ncbi-gene"),
    ("https://www.ncbi.nlm.nih.gov/taxonomy", "ncbi-taxo"),
    ("urn:iso:std:iso:11073:10101", "mdc"),
    ("urn:oid:2.16.840.1.113883.6.238", "race"),
];

/// The order LOINC lists a concept's designations in (cs-loinc.js), as `item.rank`: by use
/// (LONG_COMMON_NAME, SHORTNAME, ConsumerName, RELATEDNAMES2, DisplayName,
/// LinguisticVariantDisplayName, PartName, then any other), `en-US` before other languages.
pub fn write_designation_ranks(db: &rusqlite::Connection) -> Result<usize> {
    db.execute(
        "UPDATE item SET rank = 2 * COALESCE((SELECT CASE u.code \
           WHEN 'LONG_COMMON_NAME' THEN 0 WHEN 'SHORTNAME' THEN 1 WHEN 'ConsumerName' THEN 2 \
           WHEN 'RELATEDNAMES2' THEN 3 WHEN 'DisplayName' THEN 4 \
           WHEN 'LinguisticVariantDisplayName' THEN 5 WHEN 'PartName' THEN 6 END \
           FROM item_use u WHERE u.use_id = item.use_id), 99) \
           + (language IS NOT 'en-US') \
         WHERE kind = 0 AND cs_id = (SELECT cs_id FROM code_system WHERE served = 1)",
        [],
    )
    .map_err(|e| e.to_string())
}

/// The relationship types FHIRsmith's LOINC provider knows (cs-loinc.js): each is a catalog
/// row, with or without rows in the release (a type without rows selects nothing).
pub const KNOWN_RELATIONSHIPS: &[&str] = &[
    "N/A",
    "adjustment",
    "challenge",
    "CLASS",
    "COMPONENT",
    "count",
    "analyte-divisor",
    "document-kind",
    "document-role",
    "document-setting",
    "document-subject-matter-domain",
    "document-type-of-service",
    "analyte-gene",
    "METHOD_TYP",
    "PROPERTY",
    "rad-anatomic-location-imaging-focus",
    "rad-guidance-for-action",
    "rad-guidance-for-approach",
    "rad-guidance-for-object",
    "rad-guidance-for-presence",
    "rad-maneuver-maneuver-type",
    "rad-modality-modality-subtype",
    "rad-modality-modality-type",
    "rad-pharmaceutical-route",
    "rad-pharmaceutical-substance-given",
    "rad-reason-for-exam",
    "rad-subject",
    "rad-timing",
    "rad-view-aggregation",
    "rad-view-view-type",
    "SCALE_TYP",
    "analyte-suffix",
    "super-system",
    "SYSTEM",
    "TIME_ASPCT",
    "time-modifier",
    "rad-anatomic-location-laterality",
    "rad-anatomic-location-laterality-presence",
    "rad-anatomic-location-region-imaged",
];

/// The catalog row of a relationship type the release has no rows of.
pub fn relationship_property(code: &str) -> PropertySpec {
    PropertySpec::new(code, "link")
        .uri(format!("{PROP}/{code}"))
        .display(code)
}

/// The catalog row of `copyright`: `LOINC`, or `3rdParty` for a code with an external
/// copyright notice (the `Copyright` literal); filtered with `=`, never reported.
pub fn copyright_property() -> PropertySpec {
    PropertySpec::new("copyright", "literal")
        .uri(format!("{PROP}/copyright"))
        .display("copyright")
        .fhir_type("code")
        .filterable(true)
        .filter_ops(&["="])
        .report("never")
}

/// Write each concept's `copyright` value (`copyright_property`) from the `Copyright` literal
/// (property `source`; None: every concept `LOINC`).
pub fn write_copyright_values(db: &Connection, pid: i64, source: Option<i64>) -> Result<usize> {
    db.execute(
        "INSERT INTO literal (subject_id, property_id, group_id, value, active) SELECT c.id, ?1, 0, \
           CASE WHEN EXISTS (SELECT 1 FROM literal l WHERE l.subject_id = c.id AND l.property_id = ?2) \
           THEN '3rdParty' ELSE 'LOINC' END, 1 \
         FROM concept c WHERE c.cs_id = (SELECT cs_id FROM code_system WHERE served = 1)",
        params![pid, source.unwrap_or(-1)],
    )
    .map_err(|e| e.to_string())
}

/// LOINC's FHIR reading (docs/format-round4-spec.md 7.2): the same catalog in every release.
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::{
        Filters, NewProperty, Row, Sel, Step, SystemReading, UseRow, filter, never, ranked,
    };
    const LITERALS: &[&str] = &[
        "CLASSTYPE",
        "ORDER_OBS",
        "EXAMPLE_UNITS",
        "EXAMPLE_UCUM_UNITS",
        "PanelType",
        "AskAtOrderEntry",
        "UNITSREQUIRED",
        "Copyright",
        "ValidHL7AttachmentRequest",
    ];
    const FILTER_OPS: &[&str] = &["=", "in", "regex", "exists"];
    let mut new_properties = vec![NewProperty {
        code: "RELATEDNAMES2".into(),
        shape: "item-use",
        fhir_type: "string",
        presentation: None,
    }];
    // (cs-loinc.js $lookup: each map row with its relationship as the subproperty equivalence,
    // and its version in the Coding)
    new_properties.extend(IMPLICIT_MAPS.iter().map(|(_, key)| NewProperty {
        code: (*key).into(),
        shape: "mapping",
        fhir_type: "Coding",
        presentation: Some(r#"{"parts":["equivalence","version"]}"#),
    }));
    let mut filters = vec![Filters::EachProperty {
        sel: Sel::Shapes(&["link", "literal"]),
        except: &["STATUS", "copyright", "ancestor", "answers-for"],
        operators: FILTER_OPS,
        code_any_case: false,
        value_prefix: None,
        reads_prefix: None,
        links_as_display: true,
        labels_as_display: true,
    }];
    filters.extend(
        [
            filter("answers-for", &["=", "in"], "")
                .reads_many(&["concept", "answers-for"])
                .then_link("Answer"),
            filter("answers-for", &["regex", "exists"], "answers-for").as_display(),
            filter("STATUS", &["="], "STATUS").allowed(&[
                "NotStated",
                "ACTIVE",
                "DEPRECATED",
                "TRIAL",
                "DISCOURAGED",
                "EXAMPLE",
                "PREFERRED",
                "Primary",
                "DocumentOntology",
                "Radiology",
                "NORMATIVE",
            ]),
            filter("copyright", &["="], "copyright").allowed(&["LOINC", "3rdParty"]),
            filter("ancestor", &["=", "in"], "ancestor"),
            filter("concept", &["is-a", "descendent-of", "=", "in"], "concept"),
            filter("code", &["is-a", "descendent-of", "="], "concept"),
            filter("LIST", &["="], "concept")
                .then_link("Answer")
                .allowed_codes(),
            filter("answer-list", &["="], "Answer").as_display(),
        ]
        .into_iter()
        .map(Filters::Row),
    );
    SystemReading {
        rows: vec![
            ranked(Sel::Code("CLASS"), 0),
            ranked(Sel::Code("COMPONENT"), 10),
            ranked(Sel::Code("PROPERTY"), 20),
            ranked(Sel::Code("TIME_ASPCT"), 30),
            ranked(Sel::Code("SYSTEM"), 40),
            ranked(Sel::Code("SCALE_TYP"), 50),
            ranked(Sel::Code("METHOD_TYP"), 60),
            ranked(Sel::Code("answers-for"), 85),
            ranked(Sel::Codes(&["parent", "child"]), 90),
            never(Sel::Code("ancestor")),
            never(Sel::Code("copyright")),
            Row {
                internal: true,
                ..never(Sel::Code("Answer|answers-for"))
            },
            ranked(Sel::Code("STATUS"), 110),
            ranked(Sel::Codes(LITERALS), 100),
            ranked(Sel::Code("RELATEDNAMES2"), 120),
            ranked(Sel::Shape("mapping"), 130),
            // every other link row (Answer, AnswerList, document-*, rad-*, ...)
            ranked(Sel::Shape("link"), 80),
        ],
        new_properties,
        uses: vec![
            UseRow {
                code: "LONG_COMMON_NAME",
                role: Some("display"),
                language_display_rank: Some(1),
                ..Default::default()
            },
            UseRow {
                code: "SHORTNAME",
                role: Some("display"),
                language_display_rank: Some(2),
                ..Default::default()
            },
            UseRow {
                code: "DisplayName",
                language_display_rank: Some(3),
                ..Default::default()
            },
            UseRow {
                code: "LinguisticVariantDisplayName",
                role: Some("display"),
                ..Default::default()
            },
            UseRow {
                code: "RELATEDNAMES2",
                as_property: Some("RELATEDNAMES2"),
                ..Default::default()
            },
        ],
        steps: vec![Step::MappingsByImplicitMaps],
        filters,
        meta: vec![
            (
                "conceptStatus",
                json!([{"property": "STATUS", "values": {"DISCOURAGED": ["inactive"], "DEPRECATED": ["inactive", "deprecated"]}}]),
            ),
            (
                "order",
                json!({"expansion": ["stored"], "searchTies": ["display", "stored"],
                    "links": ["stored", "property-id", "group", "code"]}),
            ),
            (
                "search",
                json!({"names": {"display": "en", "items": {"designations": true, "excludeUses": ["RELATEDNAMES2"]}}}),
            ),
            ("version", json!({"match": "prefix"})),
            ("codeLink", json!("https://loinc.org/{code}/")),
            (
                "implicitValueSets",
                // (the names and descriptions cs-loinc.js gives them)
                json!([
                    {"url": "http://loinc.org/vs", "include": {},
                     "name": "LOINC Value Set - all LOINC codes", "description": "All LOINC codes"},
                    {"url": "http://loinc.org/vs/{v}", "v": "^LP", "mustBeCode": true,
                     "include": {"filter": [{"property": "ancestor", "op": "=", "value": "{v}"}]},
                     "name": "LOINCValueSetFor{v_}",
                     "description": "LOINC value set for code {v}: {display}"},
                    {"url": "http://loinc.org/vs/{v}", "v": "^LL", "mustBeCode": true,
                     "enumerate": {"property": "LIST", "op": "=", "value": "{v}"},
                     "name": "LOINCAnswerList{v_}",
                     "description": "LOINC Answer list for code {v}: {display}"}
                ]),
            ),
            (
                "implicitMaps",
                json!({"base": "http://loinc.org/cm/", "maps": IMPLICIT_MAPS}),
            ),
            (
                "compatibility",
                json!({"statusReadingsIgnored": [{"property": "STATUS", "values": {"DEPRECATED": ["inactive"]}}],
                    "displayDesignation": "always", "lookupNameIsTitle": true,
                    "expansionDeclaresProperties": false, "expansionNeverNests": true,
                    "filterUnknownCodeMessageId": {"id": FILTER_CODE_NOT_VALID, "params": ["code"]},
                    "missingValueFiltersAs": {"STATUS": "NotStated"}}),
            ),
        ],
        ..Default::default()
    }
}

pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        ("behaviour.declaresProperties", "false".to_owned()),
        ("behaviour.implicitValueSets", json!("loinc").to_string()),
        (
            "behaviour.filterLocateMessage",
            json!("Not a valid code: {code}").to_string(),
        ),
        (
            "behaviour.displayDesignation",
            json!("distinct").to_string(),
        ),
        // the order $lookup lists properties in (the order the reader applied before the key)
        // (the implicit-map properties last, at 13)
        ("behaviour.lookupOrder", {
            let mut ranks = json!({"CLASS": 0, "COMPONENT": 1, "PROPERTY": 2, "TIME_ASPCT": 3,
                "SYSTEM": 4, "SCALE_TYP": 5, "METHOD_TYP": 6, "AnswerList": 8, "parent": 9,
                "child": 9, "STATUS": 11, "RELATEDNAMES2": 12});
            for (_, key) in IMPLICIT_MAPS {
                ranks[*key] = json!(13);
            }
            json!({"ranks": ranks, "concept": 8, "other": 10}).to_string()
        }),
        // the implicit concept maps (cs-loinc.js LOINC_MAPS), rows or not
        (
            "behaviour.implicitMaps",
            json!({"base": "http://loinc.org/cm/", "maps": IMPLICIT_MAPS}).to_string(),
        ),
        ("behaviour.textSearch", json!("loinc").to_string()),
        // ties by display (root collation), then the stored rank
        ("searchTieBreak", "display".to_owned()),
        ("behaviour.expansionOrder", json!("stored").to_string()),
        ("behaviour.lookupName", json!("title").to_string()),
        ("behaviour.versionAlgorithm", json!("natural").to_string()),
        ("linkOrder", "seq".to_owned()),
        // the word index: the display (English) and every item but the related names
        ("ix.ix_word.names", WORD_NAMES.to_owned()),
    ]
}

/// The catalog rule for a LOINC property: `STATUS` is the
/// concept's status literal (role `status`).
pub fn catalog_rule(code: &str, shape: &str) -> crate::writer::CatalogRule {
    crate::writer::CatalogRule {
        role: (code == "STATUS" && shape == "literal").then_some("status"),
        // literal values match in any case (ORDER_OBS among them); a concept without a
        // STATUS is NotStated
        value_any_case: shape == "literal",
        default_value: (code == "STATUS" && shape == "literal").then_some("NotStated"),
        // a link filter value may be the target part's display
        match_display: matches!(shape, "link" | "both"),
        // answers-for selects the members of the lists
        selects_members: code == "answers-for" && shape == "link",
        // CLASS as its display with the part code; other links with the target's display as
        // description; literals as strings (CLASSTYPE with its label as description)
        presentation: match (shape, code) {
            ("link", "CLASS") => Some(r#"{"value":"display","parts":["partCode"]}"#),
            ("link", "ancestor") => None,
            ("link", _) => Some(r#"{"parts":["description"]}"#),
            ("literal", "CLASSTYPE") => Some(r#"{"value":"string","parts":["description"]}"#),
            ("literal", "copyright") => None,
            ("literal", _) => Some(r#"{"value":"string"}"#),
            _ => None,
        },
        // (a filter or a request may name Answer `answer-list`: cs-loinc.js)
        also_asked_as: if code == "Answer" && shape == "link" {
            &["answer-list"]
        } else {
            &[]
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_mini_classic_loinc(path: &Path, version: &str) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE Codes(CodeKey INTEGER PRIMARY KEY, Code TEXT, Type INTEGER, RelationshipKey INTEGER, StatusKey INTEGER, Description TEXT);
             CREATE TABLE Relationships(RelationshipKey INTEGER PRIMARY KEY, RelationshipTypeKey INTEGER, SourceKey INTEGER, TargetKey INTEGER);
             CREATE TABLE RelationshipTypes(RelationshipTypeKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE Properties(PropertyKey INTEGER PRIMARY KEY, CodeKey INTEGER, PropertyTypeKey INTEGER, PropertyValueKey INTEGER);
             CREATE TABLE PropertyTypes(PropertyTypeKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE PropertyValues(PropertyValueKey INTEGER PRIMARY KEY, Value TEXT);
             CREATE TABLE Descriptions(DescriptionKey INTEGER PRIMARY KEY, CodeKey INTEGER, LanguageKey INTEGER, DescriptionTypeKey INTEGER, Value TEXT);
             CREATE TABLE DescriptionTypes(DescriptionTypeKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE Languages(LanguageKey INTEGER PRIMARY KEY, Code TEXT);
             CREATE TABLE StatusCodes(StatusKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE Closure(AncestorKey INTEGER, DescendentKey INTEGER);
             CREATE TABLE Config(ConfigKey INTEGER PRIMARY KEY, Value TEXT);",
        )
        .unwrap();
        db.execute("INSERT INTO Config VALUES (2, ?1)", [version])
            .unwrap();
        db.execute("INSERT INTO StatusCodes VALUES (1, 'ACTIVE')", [])
            .unwrap();
        db.execute(
            "INSERT INTO Codes VALUES (1, '1000-1', 1, 0, 1, 'Demo LOINC Term')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn version_override_requires_force_on_mismatch_and_only_answer_is_ordered() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Loinc_2.83.db");
        make_mini_classic_loinc(&src, "2.83");
        let out_dir = dir.path().join("out");

        let err = convert(&src, &out_dir, Some("2.84"), None, false).unwrap_err();
        assert!(
            err.contains("version mismatch") && err.contains("--force"),
            "{err}"
        );

        // Matching version succeeds without force
        let ok = convert(&src, &out_dir, Some("2.83"), None, false).unwrap();
        let db_path = PathBuf::from(ok["path"].as_str().unwrap());
        let db = open_readonly(&db_path).unwrap();
        // (the fhir-reading revision: links in stored order, `order.links`)
        let order: String = db
            .query_row("SELECT value FROM meta WHERE key='order'", [], |r| r.get(0))
            .unwrap();
        assert!(
            order.contains(r#""links":["stored","property-id","group","code"]"#),
            "{order}"
        );
        let ordered_codes: Vec<String> = {
            let mut s = db
                .prepare("SELECT code FROM property WHERE ordered = 1 ORDER BY code")
                .unwrap();
            s.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        assert_eq!(ordered_codes, vec!["Answer"]);
        drop(db);

        // Overwrite policy refuses replacing existing DB in directory DEST without -y
        let err = crate::writer::with_overwrite_policy(false, || {
            convert(&src, &out_dir, None, None, false)
        })
        .unwrap_err();
        assert!(err.contains("already exists"), "{err}");

        // Mismatched version with --force succeeds
        let forced = convert(&src, &out_dir, Some("2.84"), None, true).unwrap();
        assert_eq!(forced["version"], "2.84");
    }
}
