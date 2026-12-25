//! Pure-Rust WHO ICD-11 -> `tx-terminology/1` edition importer.
//!
//! Direct port of `tools/convert_icd11_editions.py`, converting MMS, ICF, and
//! Foundation from FHIRsmith's WHO ICD-11 SQLite database into standalone
//! `tx-terminology/1` edition files.

use super::sql_util::{cmp_sql_value, sql_to_json, sql_to_opt_string};
use crate::writer::{
    PropertySpec, Result, Writer, check_dest_overwrite, id_value, open_readonly, source_info,
};
use rusqlite::{Connection, OptionalExtension, params, types::Value as SqlValue};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

const SCHEMA: &str = "http://id.who.int/icd/schema";
pub const FOUNDATION: &str = "http://id.who.int/icd/entity";
const CONCEPT_PROPERTIES: &str = "http://hl7.org/fhir/concept-properties";
const DEFAULT_SYSTEMS: &[&str] = &["mms", "icf", "foundation"];

/// Literal properties: `(code, uri, fhir_type)`.
const LITERALS: &[(&str, &str, &str)] = &[
    ("code", "http://id.who.int/icd/schema/entityId", "code"),
    (
        "classificationCode",
        "http://id.who.int/icd/schema/code",
        "code",
    ),
    (
        "classKind",
        "http://id.who.int/icd/schema/classKind",
        "code",
    ),
    (
        "notSelectable",
        "http://hl7.org/fhir/concept-properties#notSelectable",
        "boolean",
    ),
    ("residual", "http://id.who.int/icd/schema/residual", "code"),
    ("blockId", "http://id.who.int/icd/schema/blockId", "string"),
    (
        "codeRange",
        "http://id.who.int/icd/schema/codeRange",
        "string",
    ),
    (
        "browserUrl",
        "http://id.who.int/icd/schema/browserUrl",
        "string",
    ),
];

/// Properties `$lookup` returns only when explicitly named.
const NAMED: &[&str] = &["child", "browserUrl"];

fn system_code_name(system_code: &str) -> Result<&'static str> {
    match system_code {
        "mms" => Ok("ICD11MMS"),
        "icf" => Ok("ICD11ICF"),
        "foundation" => Ok("ICD11FOUNDATION"),
        other => Err(format!("unknown ICD-11 system: {other}")),
    }
}

fn resource_name(system_code: &str) -> Result<&'static str> {
    match system_code {
        "mms" => Ok("ICD-11 MMS"),
        "icf" => Ok("ICD-11 ICF"),
        "foundation" => Ok("ICD-11 Foundation"),
        other => Err(format!("unknown ICD-11 system: {other}")),
    }
}

struct SourceConcept {
    entity_id: Option<String>,
    uri: Option<String>,
    code: Option<String>,
    class_kind: Option<String>,
    selectable: bool,
    residual: Option<String>,
    block_id: Option<String>,
    code_range: Option<String>,
    source_uri: Option<String>,
    browser_url: Option<String>,
    lft: Option<i64>,
}

struct DesignationRow {
    lang: String,
    kind: String,
    value: String,
    seq: i64,
    rowid: i64,
}

/// Topological depth-first numbering (sqlite-v2 `numbering.js`): a concept is numbered when the
/// last of its parents is, children in WHO order, roots in source id order.
fn number_dag(rows: &[i64], parents: &[(i64, i64, i64)]) -> (Vec<i64>, usize) {
    let mut children: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let mut remaining: HashMap<i64, usize> = rows.iter().map(|&r| (r, 0usize)).collect();
    for &(child, parent, seq) in parents {
        children.entry(parent).or_default().push((seq, child));
        *remaining.entry(child).or_insert(0) += 1;
    }
    for kids in children.values_mut() {
        kids.sort_unstable();
    }

    let mut roots: Vec<i64> = remaining
        .iter()
        .filter_map(|(&r, &cnt)| (cnt == 0).then_some(r))
        .collect();
    roots.sort_unstable();

    let mut order = Vec::with_capacity(rows.len());
    let mut placed: HashSet<i64> = HashSet::with_capacity(rows.len());

    for root in roots {
        order.push(root);
        placed.insert(root);
        let mut stack: Vec<(i64, usize)> = vec![(root, 0)];
        while let Some((node, idx)) = stack.last_mut() {
            let next_child = children
                .get(node)
                .and_then(|kids| kids.get(*idx).map(|&(_, child)| child));
            match next_child {
                None => {
                    stack.pop();
                }
                Some(child) => {
                    *idx += 1;
                    let rem = remaining.get_mut(&child).expect("child in remaining");
                    *rem -= 1;
                    if *rem != 0 {
                        continue;
                    }
                    order.push(child);
                    placed.insert(child);
                    stack.push((child, 0));
                }
            }
        }
    }

    let reached = order.len();
    let mut unplaced: Vec<i64> = rows
        .iter()
        .copied()
        .filter(|r| !placed.contains(r))
        .collect();
    unplaced.sort_unstable();
    order.extend(unplaced);
    (order, reached)
}

/// The whole system of a polyhierarchy in the order cs-icd11.js expands it (expand.js
/// `includeCodeAndDescendants` over its iterator): the roots (no parent) in source id order, each
/// concept followed depth first by its children in (`concept_parent.seq`, child id) order, a
/// concept where it is first reached; then any concept no root reaches, in id order. Returns the
/// source ids and how many were reached.
fn classic_walk(ids: &[i64], parents: &[(i64, i64, i64)]) -> (Vec<i64>, usize) {
    let mut children: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let mut has_parent: HashSet<i64> = HashSet::new();
    for &(child, parent, seq) in parents {
        children.entry(parent).or_default().push((seq, child));
        has_parent.insert(child);
    }
    for kids in children.values_mut() {
        kids.sort_unstable();
    }
    let mut out = Vec::with_capacity(ids.len());
    let mut seen: HashSet<i64> = HashSet::with_capacity(ids.len());
    for &root in ids.iter().filter(|id| !has_parent.contains(id)) {
        let mut stack = vec![root];
        while let Some(c) = stack.pop() {
            if !seen.insert(c) {
                continue;
            }
            out.push(c);
            if let Some(kids) = children.get(&c) {
                stack.extend(
                    kids.iter()
                        .rev()
                        .map(|&(_, k)| k)
                        .filter(|k| !seen.contains(k)),
                );
            }
        }
    }
    let reached = out.len();
    out.extend(ids.iter().copied().filter(|id| !seen.contains(id)));
    (out, reached)
}

fn convert_system_conn(
    src: &Connection,
    system_code: &str,
    dest: &Path,
    src_info: &Value,
    upstream_order: bool,
) -> Result<Value> {
    let t0 = Instant::now();
    let cs_name = system_code_name(system_code)?;
    let res_name = resource_name(system_code)?;

    let (sid, url, version, title, is_tree): (i64, String, String, Option<String>, bool) = src
        .query_row(
            "SELECT id, url, version, title, is_tree FROM system WHERE code = ?1",
            [system_code],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)? != 0,
                ))
            },
        )
        .map_err(|e| format!("query system '{system_code}': {e}"))?;

    let titles: BTreeMap<String, String> = {
        let mut stmt = src
            .prepare("SELECT lang, title FROM system_title WHERE system = ?1")
            .map_err(|e| e.to_string())?;
        let mut map = BTreeMap::new();
        let mut rows = stmt.query([sid]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let lang: String = r.get(0).map_err(|e| e.to_string())?;
            let t: String = r.get(1).map_err(|e| e.to_string())?;
            map.insert(lang, t);
        }
        map
    };

    let bare = system_code != "foundation";

    let mut row_ids: Vec<i64> = Vec::new();
    let mut rows: HashMap<i64, SourceConcept> = HashMap::new();
    {
        let mut stmt = src
            .prepare(
                "SELECT id, entity_id, uri, code, class_kind, selectable, residual, block_id, \
                 code_range, source_uri, browser_url, lft FROM concept WHERE system = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([sid]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let id: i64 = r.get(0).map_err(|e| e.to_string())?;
            let selectable: i64 = r
                .get::<_, Option<i64>>(5)
                .map_err(|e| e.to_string())?
                .unwrap_or(0);
            row_ids.push(id);
            rows.insert(
                id,
                SourceConcept {
                    entity_id: sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)?,
                    uri: sql_to_opt_string(r.get_ref(2).map_err(|e| e.to_string())?)?,
                    code: sql_to_opt_string(r.get_ref(3).map_err(|e| e.to_string())?)?,
                    class_kind: sql_to_opt_string(r.get_ref(4).map_err(|e| e.to_string())?)?,
                    selectable: selectable != 0,
                    residual: sql_to_opt_string(r.get_ref(6).map_err(|e| e.to_string())?)?,
                    block_id: sql_to_opt_string(r.get_ref(7).map_err(|e| e.to_string())?)?,
                    code_range: sql_to_opt_string(r.get_ref(8).map_err(|e| e.to_string())?)?,
                    source_uri: sql_to_opt_string(r.get_ref(9).map_err(|e| e.to_string())?)?,
                    browser_url: sql_to_opt_string(r.get_ref(10).map_err(|e| e.to_string())?)?,
                    lft: r.get(11).map_err(|e| e.to_string())?,
                },
            );
        }
    }

    let parents: Vec<(i64, i64, i64)> = {
        let mut stmt = src
            .prepare(
                "SELECT p.child, p.parent, p.seq FROM concept_parent p \
                 JOIN concept c ON c.id = p.child WHERE c.system = ?1",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_map([sid], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?
    };

    let (order, reached) = if is_tree {
        row_ids.sort_by_key(|id| rows[id].lft);
        let r = row_ids.len();
        (row_ids, r)
    } else {
        number_dag(&row_ids, &parents)
    };

    let n = order.len();
    let new_id: HashMap<i64, u32> = order
        .iter()
        .enumerate()
        .map(|(k, &old)| (old, (k + 1) as u32))
        .collect();

    let mut w = Writer::create(dest)?;
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": format!("x-icd11-{system_code}"),
        "url": url,
        "version": version,
        "name": res_name,
        "title": title,
        "status": "active",
        "content": "complete",
    });
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,title,description,content,case_sensitive,\
         hierarchy_meaning,default_language,compositional,served,concept_count,active_count,resource) \
         VALUES (1,?1,?2,?3,?4,?5,'complete',1,'is-a','en',?6,1,?7,?8,?9)",
        params![
            &url,
            &version,
            cs_name,
            &title,
            &title,
            i64::from(bare),
            n as i64,
            n as i64,
            resource.to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;

    w.set_meta(
        "titles",
        serde_json::to_string(&titles).map_err(|e| e.to_string())?,
    );
    for (key, value) in meta() {
        w.set_meta(key, value);
    }
    if upstream_order {
        // Match upstream JS cs-icd11.js iteration and search tie-break order (COALESCE(c.lft, c.id))
        // when the server enables fhirsmith_expansion_order, while keeping tree/DAG concept.id numbering.
        w.behaviour("expansionOrder", &json!("stored"));
    }
    // identifier-aliased codes: the extension that restates the alias form (all three), and
    // the output parameter of the alias (MMS, ICF)
    let extension = format!("{SCHEMA}/extension/classificationCode");
    if bare {
        w.behaviour("grammar", &json!("icd11"));
        w.behaviour(
            "aliases",
            &json!({"parameter": "classificationCode", "extension": extension}),
        );
    } else {
        w.behaviour("aliases", &json!({ "extension": extension }));
    }

    let parent_pid = w.add_property(
        PropertySpec::new("parent", "link")
            .uri(format!("{CONCEPT_PROPERTIES}#parent"))
            .display("Parent")
            .subsumption(true)
            .by_target(true),
    );
    w.add_property(
        PropertySpec::new("child", "link")
            .uri(format!("{CONCEPT_PROPERTIES}#child"))
            .display("Child")
            .inverse_of(parent_pid)
            .filterable(false)
            .report("named"),
    );

    let mut pid: HashMap<&'static str, i64> = HashMap::new();
    for &(code, uri, ty) in LITERALS {
        let mut spec = PropertySpec::new(code, "literal").uri(uri).fhir_type(ty);
        if NAMED.contains(&code) {
            spec = spec.report("named");
        } else if bare && code == "classificationCode" {
            spec = spec.report("always");
        }
        pid.insert(code, w.add_property(spec));
    }

    let short_pid = w.add_property(
        PropertySpec::new("shortCode", "identifier")
            .uri(format!("{SCHEMA}/code"))
            .filterable(false),
    );
    let source_pid = w.add_property(
        PropertySpec::new("source", "literal")
            .uri(format!("{SCHEMA}/source"))
            .fhir_type("Coding")
            .filterable(false),
    );
    let axis_fields = json!([
        {"name": "axis", "type": "s"},
        {"name": "axisCode", "type": "s"},
        {"name": "required", "type": "i"},
        {"name": "allowMultiple", "type": "s"},
        {"name": "valueSet", "type": "s"},
    ]);
    let root_fields = json!([
        {"name": "root", "type": "c", "target": true},
        {"name": "axisSeq", "type": "i"},
    ]);
    let axis_rel = w.add_property(
        PropertySpec::new("postcoordinationAxis", "record")
            .fields(&axis_fields)
            .filterable(false),
    );
    let root_rel = w.add_property(
        PropertySpec::new("postcoordinationRoot", "record")
            .fields(&root_fields)
            .filterable(false),
    );

    let mut designations: HashMap<i64, Vec<DesignationRow>> = HashMap::new();
    {
        let mut stmt = src
            .prepare(
                "SELECT d.concept, d.lang, d.kind, d.value, d.seq, d.rowid \
                 FROM designation d JOIN concept c ON c.id = d.concept WHERE c.system = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([sid]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let concept: i64 = r.get(0).map_err(|e| e.to_string())?;
            let lang: String = r.get(1).map_err(|e| e.to_string())?;
            let kind: String = r.get(2).map_err(|e| e.to_string())?;
            let val: String = r
                .get::<_, Option<String>>(3)
                .map_err(|e| e.to_string())?
                .unwrap_or_default()
                .trim()
                .to_owned();
            let seq: i64 = r
                .get::<_, Option<i64>>(4)
                .map_err(|e| e.to_string())?
                .unwrap_or(0);
            let rowid: i64 = r.get(5).map_err(|e| e.to_string())?;
            designations
                .entry(concept)
                .or_default()
                .push(DesignationRow {
                    lang,
                    kind,
                    value: val,
                    seq,
                    rowid,
                });
        }
    }

    let mut foundation_titles: HashMap<String, String> = HashMap::new();
    if bare {
        let mut stmt = src
            .prepare(
                "SELECT c.uri, d.value FROM concept c JOIN system s ON s.id = c.system \
                 JOIN designation d ON d.concept = c.id \
                 WHERE s.code = 'foundation' AND d.kind = 'title' AND d.lang = 'en' \
                 AND c.uri IN (SELECT source_uri FROM concept WHERE system = ?1 AND source_uri IS NOT NULL) \
                 ORDER BY d.seq DESC",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([sid]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let f_uri: String = r.get(0).map_err(|e| e.to_string())?;
            let f_val: String = r.get(1).map_err(|e| e.to_string())?;
            foundation_titles.insert(f_uri, f_val);
        }
    }

    let mut uses_map: HashMap<String, i64> = HashMap::new();
    let mut uses_order: Vec<(i64, String)> = Vec::new();
    let mut codes: HashMap<u32, String> = HashMap::with_capacity(n);

    let mut item_rows: Vec<(u32, i64, String, Option<i64>, String, i64)> = Vec::new();
    let mut literal_rows: Vec<(u32, i64, i64, SqlValue, i64)> = Vec::new();
    let mut identifier_rows: Vec<(i64, SqlValue, u32, i64)> = Vec::new();
    let mut map_count = 0usize;

    {
        let mut ins_concept =
            w.db.prepare("INSERT INTO concept VALUES (?1, 1, ?2, 1, ?3)")
                .map_err(|e| e.to_string())?;
        let mut ins_mapping =
            w.db.prepare("INSERT OR IGNORE INTO mapping VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
                .map_err(|e| e.to_string())?;

        for &old in &order {
            let r = &rows[&old];
            let cid = new_id[&old];
            let code = if bare {
                r.entity_id.clone().unwrap_or_default()
            } else {
                r.uri.clone().unwrap_or_default()
            };
            codes.insert(cid, code.clone());

            let mut ds = designations.get_mut(&old);
            if let Some(list) = ds.as_deref_mut() {
                list.sort_by(|a, b| {
                    a.lang
                        .cmp(&b.lang)
                        .then_with(|| a.seq.cmp(&b.seq))
                        .then_with(|| a.rowid.cmp(&b.rowid))
                });
            }

            let display: Option<String> = ds.as_deref().and_then(|list| {
                list.iter()
                    .find(|d| d.lang == "en" && d.kind == "title" && !d.value.is_empty())
                    .map(|d| d.value.clone())
            });

            ins_concept
                .execute(params![cid as i64, &code, &display])
                .map_err(|e| e.to_string())?;

            for (prop, val) in [
                ("code", Some(code.as_str())),
                ("classificationCode", r.code.as_deref()),
                ("classKind", r.class_kind.as_deref()),
                ("residual", r.residual.as_deref()),
                ("blockId", r.block_id.as_deref()),
                ("codeRange", r.code_range.as_deref()),
                ("browserUrl", r.browser_url.as_deref()),
            ] {
                if let Some(s) = val
                    && !s.is_empty()
                {
                    literal_rows.push((cid, pid[prop], 0, SqlValue::Text(s.to_owned()), 1));
                }
            }
            if bare && !r.selectable {
                literal_rows.push((cid, pid["notSelectable"], 0, SqlValue::Integer(1), 1));
            }

            if let Some(ref short_code) = r.code
                && !short_code.is_empty()
            {
                identifier_rows.push((short_pid, id_value(short_code), cid, 1));
            }

            if let Some(ref src_uri) = r.source_uri
                && !src_uri.is_empty()
            {
                let f_title = foundation_titles.get(src_uri).map(String::as_str);
                ins_mapping
                    .execute(params![
                        cid as i64,
                        source_pid,
                        FOUNDATION,
                        &version,
                        src_uri,
                        f_title,
                        "relatedto",
                    ])
                    .map_err(|e| e.to_string())?;
                map_count += 1;
            }

            if let Some(list) = ds.as_deref() {
                let mut seen_def: HashSet<&str> = HashSet::new();
                let mut definitions: Vec<(u32, i64, String, Option<i64>, String, i64)> = Vec::new();
                for d in list {
                    if d.value.is_empty() {
                        continue;
                    }
                    if d.kind == "definition" {
                        if seen_def.insert(d.lang.as_str()) {
                            definitions.push((cid, 1, d.lang.clone(), None, d.value.clone(), 1));
                        }
                        continue;
                    }
                    let use_id = if d.kind == "title" {
                        None
                    } else {
                        let next_id = (uses_map.len() + 1) as i64;
                        let id = *uses_map.entry(d.kind.clone()).or_insert_with(|| {
                            uses_order.push((next_id, d.kind.clone()));
                            next_id
                        });
                        Some(id)
                    };
                    let preferred = i64::from(d.kind == "title");
                    item_rows.push((cid, 0, d.lang.clone(), use_id, d.value.clone(), preferred));
                }
                item_rows.extend(definitions);
            }
        }
    }

    {
        let mut ins_use =
            w.db.prepare(
                "INSERT INTO item_use (use_id, system, code, display) VALUES (?1, ?2, ?3, NULL)",
            )
            .map_err(|e| e.to_string())?;
        for (u, kind) in &uses_order {
            ins_use
                .execute(params![u, SCHEMA, kind])
                .map_err(|e| e.to_string())?;
        }
    }

    let item_count = item_rows.len();
    {
        let mut ins_item = w
            .db
            .prepare(
                "INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) \
                 VALUES (?1,?2,?3,NULL,1,?4,?5,?6,1,?7,NULL)",
            )
            .map_err(|e| e.to_string())?;
        let mut item_id = n as i64;
        for (cid, kind, lang, use_id, text, preferred) in item_rows {
            item_id += 1;
            ins_item
                .execute(params![
                    item_id, cid as i64, kind, &lang, use_id, &text, preferred,
                ])
                .map_err(|e| e.to_string())?;
        }
    }

    // For non-tree systems (Foundation), `concept_parent.seq` is typically 0 for all children of a
    // parent, so classic `cs-icd11.js` `ORDER BY cp.seq` breaks ties by source `cp.child` id.
    // Encoding `seq = cp.seq * stride + source_rank[child]` preserves exact `cp.seq` order for
    // `parent` lookups (where `child` is fixed) AND exact `(cp.seq, cp.child)` order for `child`
    // lookups via `ix_in`.
    let source_child_rank: HashMap<i64, i64> = if !is_tree {
        let mut old_ids: Vec<i64> = rows.keys().copied().collect();
        old_ids.sort_unstable();
        old_ids
            .into_iter()
            .enumerate()
            .map(|(idx, old)| (old, idx as i64))
            .collect()
    } else {
        HashMap::new()
    };
    let child_stride = (n as i64).saturating_add(1);

    let mut link_map: BTreeMap<(u32, i64, i64, u32, i64), i64> = BTreeMap::new();
    for &(child, par, seq) in &parents {
        if let (Some(&c_new), Some(&p_new)) = (new_id.get(&child), new_id.get(&par)) {
            let link_seq = if !is_tree {
                let rank = source_child_rank.get(&child).copied().unwrap_or(0);
                seq.saturating_mul(child_stride).saturating_add(rank)
            } else {
                seq
            };
            link_map.insert((c_new, parent_pid, 0, p_new, 1), link_seq);
        }
    }
    let link_count = link_map.len();
    {
        let mut ins_link =
            w.db.prepare("INSERT INTO link VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
                .map_err(|e| e.to_string())?;
        for ((subj, prop, grp, targ, act), seq) in link_map {
            ins_link
                .execute(params![subj as i64, prop, grp, targ as i64, act, seq])
                .map_err(|e| e.to_string())?;
        }
    }

    literal_rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| cmp_sql_value(&a.3, &b.3))
            .then_with(|| a.4.cmp(&b.4))
    });
    let literal_count = literal_rows.len();
    {
        let mut ins_lit =
            w.db.prepare("INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) VALUES (?1, ?2, ?3, ?4, ?5)")
                .map_err(|e| e.to_string())?;
        for (subj, prop, grp, val, act) in &literal_rows {
            ins_lit
                .execute(params![*subj as i64, prop, grp, val, act])
                .map_err(|e| e.to_string())?;
        }
    }

    identifier_rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| cmp_sql_value(&a.1, &b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let alias_count = identifier_rows.len();
    {
        let mut ins_id =
            w.db.prepare("INSERT OR IGNORE INTO identifier VALUES (?1, ?2, ?3, ?4)")
                .map_err(|e| e.to_string())?;
        for (prop, val, subj, resolves) in &identifier_rows {
            ins_id
                .execute(params![prop, val, *subj as i64, resolves])
                .map_err(|e| e.to_string())?;
        }
    }

    // Post-coordination axes and their roots (the scale ValueSets follow from these records)
    type ScaleRow = (i64, i64, i64, Value, Value, Value, Value, Value);
    let scales: Vec<ScaleRow> = {
        let mut stmt = src
            .prepare(
                "SELECT ps.id, ps.concept, ps.seq, ps.axis, ps.axis_name, ps.required, \
                 ps.allow_multiple, ps.value_set_uri \
                 FROM pc_scale ps JOIN concept c ON c.id = ps.concept \
                 WHERE c.system = ?1 ORDER BY ps.concept, ps.seq",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([sid]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            out.push((
                r.get(0).map_err(|e| e.to_string())?,
                r.get(1).map_err(|e| e.to_string())?,
                r.get(2).map_err(|e| e.to_string())?,
                sql_to_json(r.get_ref(3).map_err(|e| e.to_string())?)?,
                sql_to_json(r.get_ref(4).map_err(|e| e.to_string())?)?,
                sql_to_json(r.get_ref(5).map_err(|e| e.to_string())?)?,
                sql_to_json(r.get_ref(6).map_err(|e| e.to_string())?)?,
                sql_to_json(r.get_ref(7).map_err(|e| e.to_string())?)?,
            ));
        }
        out
    };

    let mut scale_roots: HashMap<i64, Vec<(Option<i64>, String)>> = HashMap::new();
    {
        let mut stmt = src
            .prepare(
                "SELECT e.scale, e.target, e.target_uri, e.seq \
                 FROM pc_scale_entity e JOIN pc_scale ps ON ps.id = e.scale \
                 JOIN concept c ON c.id = ps.concept \
                 WHERE c.system = ?1 ORDER BY e.scale, e.seq",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([sid]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let scale: i64 = r.get(0).map_err(|e| e.to_string())?;
            let target: Option<i64> = r.get(1).map_err(|e| e.to_string())?;
            let target_uri: String = r
                .get::<_, Option<String>>(2)
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            scale_roots
                .entry(scale)
                .or_default()
                .push((target, target_uri));
        }
    }

    let prefix = format!("{url}/");
    let mut axis_rows: Vec<(i64, u32, i64, Option<u32>, i64, String)> = Vec::new();
    let mut root_rows: Vec<(i64, u32, i64, Option<u32>, i64, String)> = Vec::new();
    let mut root_seq: HashMap<u32, i64> = HashMap::new();
    let mut unbound = 0usize;

    for (scale, concept, seq, axis, axis_name, required, allow, vs_url) in scales {
        let cid = new_id[&concept];
        axis_rows.push((
            axis_rel,
            cid,
            seq,
            None,
            1,
            json!([axis, axis_name, required, allow, vs_url]).to_string(),
        ));
        if let Some(entries) = scale_roots.get(&scale) {
            for (target, target_uri) in entries {
                let value = target_uri.strip_prefix(&prefix).unwrap_or(target_uri);
                let k = *root_seq.entry(cid).or_insert(0);
                *root_seq.get_mut(&cid).unwrap() = k + 1;
                if let Some(t) = target
                    && let Some(&t_cid) = new_id.get(t)
                    && codes.get(&t_cid).map(String::as_str) == Some(value)
                {
                    root_rows.push((root_rel, cid, k, Some(t_cid), 1, json!([seq]).to_string()));
                } else {
                    // A root that is not a concept of this file: its code stays in fields.
                    unbound += 1;
                    root_rows.push((root_rel, cid, k, None, 1, json!([seq, value]).to_string()));
                }
            }
        }
    }

    axis_rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    root_rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let axis_count = axis_rows.len();
    let root_count = root_rows.len();
    {
        let mut ins_rec =
            w.db.prepare("INSERT OR IGNORE INTO record VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
                .map_err(|e| e.to_string())?;
        for (rel, subj, seq, targ, act, fields) in axis_rows.into_iter().chain(root_rows) {
            ins_rec
                .execute(params![
                    rel,
                    subj as i64,
                    seq,
                    targ.map(|t| t as i64),
                    act,
                    &fields,
                ])
                .map_err(|e| e.to_string())?;
        }
    }

    if upstream_order {
        // the classic order (cs-icd11.js: nested-set order of a tree, else source id order)
        let mut old_ids: Vec<i64> = rows.keys().copied().collect();
        old_ids.sort_unstable();
        let source_walk: Vec<u32> = if is_tree {
            (1..=n as u32).collect()
        } else {
            old_ids.iter().map(|old| new_id[old]).collect()
        };
        let mut rank = vec![0u32; n + 1];
        for (position, &cid) in source_walk.iter().enumerate() {
            rank[cid as usize] = position as u32;
        }
        let mut ids = Vec::with_capacity(n + 1);
        ids.extend_from_slice(&source_walk);
        ids.push(0);
        // the whole system as cs-icd11.js expands it: in a tree the nested-set order; else the
        // roots in source id order, each followed depth first by its children (`classic_walk`)
        let (walk, reached) = if is_tree {
            (source_walk.clone(), reached)
        } else {
            let (walk, reached) = classic_walk(&old_ids, &parents);
            (walk.into_iter().map(|old| new_id[&old]).collect(), reached)
        };
        w.write_order("walk", &walk, Some(reached))?;
        w.write_order("rank", &rank, None)?;
        w.write_order("ids", &ids, None)?;
    } else {
        let walk: Vec<u32> = (1..=n as u32).collect();
        w.write_order("walk", &walk, Some(reached))?;
    }

    let elapsed1 = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let summary = json!({
        "concepts": n,
        "activeConcepts": n,
        "reachedByWalk": reached,
        "items": item_count,
        "links": link_count,
        "literals": literal_count,
        "aliases": alias_count,
        "maps": map_count,
        "axes": axis_count,
        "axisRoots": root_count,
        "unboundRoots": unbound,
        "system": system_code,
        "seconds": elapsed1,
    });
    w.set_rules(catalog_rule);
    let done = w.finish(
        "fhirsmith-next tx-import icd11",
        std::slice::from_ref(src_info),
        &summary,
    )?;

    let mut out = Map::new();
    out.insert("path".into(), json!(dest.display().to_string()));
    if let Some(obj) = summary.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    if let Some(obj) = done.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    let elapsed_final = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    out.insert("seconds".into(), json!(elapsed_final));
    Ok(Value::Object(out))
}

/// Convert a single ICD-11 system (`mms`, `icf`, or `foundation`) from the WHO importer database
/// into a `tx-terminology/1` file at `dest`.
pub fn convert_system(
    source: &Path,
    system_code: &str,
    dest: &Path,
    upstream_order: bool,
) -> Result<Value> {
    let info = source_info(source)?;
    let src = open_readonly(source)?;
    convert_system_conn(&src, system_code, dest, &info, upstream_order)
}

/// Convert one or more ICD-11 systems from the WHO importer database into
/// `<dest_dir>/icd11-<system>-<release><suffix>.db`.
///
/// If `systems` is empty, defaults to `["mms", "icf", "foundation"]`.
pub fn convert_all(
    source: &Path,
    dest_dir: &Path,
    systems: &[&str],
    suffix: &str,
    upstream_order: bool,
) -> Result<Vec<Value>> {
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("{}: {e}", dest_dir.display()))?;
    let info = source_info(source)?;
    let src = open_readonly(source)?;

    let meta_release: Option<String> = src
        .query_row("SELECT value FROM meta WHERE key = 'release'", [], |r| {
            r.get(0)
        })
        .optional()
        .ok()
        .flatten();

    let target_systems = if systems.is_empty() {
        DEFAULT_SYSTEMS
    } else {
        systems
    };

    let mut targets = Vec::with_capacity(target_systems.len());
    for &code in target_systems {
        let release = match &meta_release {
            Some(r) => r.clone(),
            None => src
                .query_row("SELECT version FROM system WHERE code = ?1", [code], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(|e| format!("query release/version for system '{code}': {e}"))?,
        };
        let dest = dest_dir.join(format!("icd11-{code}-{release}{suffix}.db"));
        check_dest_overwrite(&dest)?;
        targets.push((code, dest));
    }

    let mut results = Vec::with_capacity(targets.len());
    for (code, dest) in targets {
        results.push(convert_system_conn(
            &src,
            code,
            &dest,
            &info,
            upstream_order,
        )?);
    }
    Ok(results)
}

/// ICD-11's FHIR reading (docs/format-round4-spec.md 7.4, 7.5): MMS and ICF; the Foundation
/// (`foundation`) without `conceptStatus` and grammar, `classificationCode` not always listed,
/// and no alias parameter.
pub fn reading(foundation: bool) -> crate::reading::SystemReading {
    use crate::reading::{Filters, Row, Sel, Step, SystemReading, filter, never, ranked};
    let mut meta = vec![
        (
            "order",
            json!({"searchTies": ["id"], "links": ["property-id", "stored", "code"]}),
        ),
        (
            "search",
            json!({"names": {"items": {"designations": true, "includeUses": [null, "indexTerm", "inclusion", "fullySpecifiedName"]}}}),
        ),
        ("version", json!({"match": "prefix"})),
        (
            "compatibility",
            json!({"lookupNameIsTitle": true, "expansionKeepsRepeatedDesignations": true}),
        ),
    ];
    if !foundation {
        meta.insert(
            0,
            (
                "conceptStatus",
                json!([{"property": "classKind", "values": {"block": ["notSelectable"], "chapter": ["notSelectable"], "window": ["notSelectable"]}}]),
            ),
        );
        meta.push(("grammar", json!("icd11")));
    }
    let not_expanded = |r: Row| Row {
        expansion: Some("never"),
        ..r
    };
    SystemReading {
        rows: vec![
            Row {
                expansion_rank: Some(0),
                ..ranked(Sel::Code("code"), 0)
            },
            Row {
                expansion_rank: Some(2),
                expansion: Some(if foundation { "asked" } else { "always" }),
                ..ranked(Sel::Code("classificationCode"), 1)
            },
            Row {
                expansion_rank: Some(1),
                ..ranked(Sel::Code("classKind"), 2)
            },
            Row {
                expansion_rank: Some(3),
                shape: Some("reading"),
                fhir_type: Some("boolean"),
                ..ranked(Sel::Code("notSelectable"), 3)
            },
            not_expanded(ranked(Sel::Code("blockId"), 4)),
            not_expanded(ranked(Sel::Code("codeRange"), 5)),
            Row {
                shape: Some("mapping"),
                ..not_expanded(ranked(Sel::Code("source"), 6))
            },
            Row {
                lookup: Some("named"),
                ..not_expanded(ranked(Sel::Code("browserUrl"), 7))
            },
            not_expanded(ranked(Sel::Code("parent"), 8)),
            Row {
                lookup: Some("named"),
                ..not_expanded(ranked(Sel::Code("child"), 9))
            },
            never(Sel::Code("residual")),
            Row {
                alias_parameter: (!foundation).then_some("classificationCode"),
                alias_extension: Some("http://id.who.int/icd/schema/extension/classificationCode"),
                ..never(Sel::Code("shortCode"))
            },
        ],
        steps: vec![Step::DropLiterals {
            property: "notSelectable",
        }],
        filters: vec![Filters::Row(filter(
            "concept",
            &["is-a", "descendent-of"],
            "concept",
        ))],
        meta,
        ..Default::default()
    }
}

/// The meta keys every ICD-11 file (MMS, ICF, Foundation) gets.
pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        // the properties cs-icd11.js reports in expansions (the only ones), in its order
        (
            "propertyUris",
            json!([
                ["code", "http://id.who.int/icd/schema/entityId"],
                ["classKind", "http://id.who.int/icd/schema/classKind"],
                ["classificationCode", "http://id.who.int/icd/schema/code"],
                ["notSelectable", "http://hl7.org/fhir/concept-properties#notSelectable"]
            ])
            .to_string(),
        ),
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        // cs-icd11.js takes `concept is-a` and `descendent-of`, with a value
        (
            "behaviour.filters",
            json!([{"code": "concept", "operator": ["is-a", "descendent-of"]}]).to_string(),
        ),
        ("behaviour.keepDuplicateDesignations", "true".to_owned()),
        // the order $lookup lists properties in (the order the reader applied before the key)
        (
            "behaviour.lookupOrder",
            json!({"ranks": {"CLASS": 0, "COMPONENT": 1, "PROPERTY": 2, "TIME_ASPCT": 3, "SYSTEM": 4,
                "SCALE_TYP": 5, "METHOD_TYP": 6, "AnswerList": 8, "parent": 9, "child": 9,
                "STATUS": 11, "RELATEDNAMES2": 12}, "concept": 8, "other": 10})
            .to_string(),
        ),
        // the names text search reads: titles and designations without a use, index terms,
        // inclusions and fully specified names (tx/cs/cs-icd11.js SEARCH_KINDS)
        (
            "ix.ix_word.names",
            r#"{"items":{"designations":true,"includeUses":[null,"indexTerm","inclusion","fullySpecifiedName"]}}"#.to_owned(),
        ),
        ("behaviour.textSearch", json!("icd11").to_string()),
        // versions are release dates (2026-01): a criterion matches the versions it begins
        ("behaviour.versionAlgorithm", json!("date").to_string()),
        ("linkOrder", "property-seq".to_owned()),
        ("searchTieBreak", "rank".to_owned()),
        ("behaviour.lookupName", json!("title").to_string()),
        ("behaviour.preferredForLanguage", json!(true).to_string()),
    ]
}

/// The catalog `report` of an ICD-11 property: `residual` is a filter
/// only (cs-icd11.js properties never lists it); `child` and `browserUrl` only when named.
fn report_of(code: &str, _shape: &str) -> Option<&'static str> {
    match code {
        "residual" => Some("never"),
        "child" | "browserUrl" => Some("named"),
        _ => None,
    }
}

/// The importer's catalog rule for a property (`report_of`).
pub fn catalog_rule(code: &str, shape: &str) -> crate::writer::CatalogRule {
    crate::writer::CatalogRule {
        report: report_of(code, shape),
        ..Default::default()
    }
}

#[cfg(test)]
mod classic_walk_tests {
    use super::classic_walk;

    /// Roots in id order, children by (seq, id) depth first, a concept where first reached.
    #[test]
    fn the_whole_system_in_the_classic_expansion_order() {
        // 1 and 5 roots; 1 -> 3 (seq 0), 2 (seq 0), 4 (seq 1); 3 -> 4; 5 -> 2; 9 unreached (cycle)
        let parents = [
            (3, 1, 0),
            (2, 1, 0),
            (4, 1, 1),
            (4, 3, 0),
            (2, 5, 0),
            (9, 9, 0),
        ];
        let (walk, reached) = classic_walk(&[1, 2, 3, 4, 5, 9], &parents);
        assert_eq!(walk, vec![1, 2, 3, 4, 5, 9]);
        assert_eq!(reached, 5);
        let (walk, _) = classic_walk(
            &[1, 2, 3, 4, 5],
            &[(5, 1, 0), (2, 1, 1), (3, 5, 0), (4, 2, 0)],
        );
        assert_eq!(walk, vec![1, 5, 3, 2, 4]);
    }
}
