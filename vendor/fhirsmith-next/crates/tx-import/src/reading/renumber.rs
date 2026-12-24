//! Concept status evaluation (section 5.1) and active-first concept renumbering (section 9.3).

use super::{e, has_table, meta_json, pid_of};
use crate::writer::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// ---------------------------------------------------------------------------------------------
// Concept status (section 5.1)

#[derive(Clone, Debug, Default)]
pub(super) struct StatusEntry {
    pub(super) property: String,
    /// value -> meanings, after `compatibility.statusReadingsIgnored`
    values: BTreeMap<String, BTreeSet<String>>,
    /// some value of the entry (before the ignored readings) means `inactive`
    gives_inactive: bool,
}

pub(super) fn status_entries(db: &Connection) -> Result<Vec<StatusEntry>> {
    let Some(cs) = meta_json(db, "conceptStatus")? else {
        return Ok(vec![]);
    };
    let ignored = meta_json(db, "compatibility")?
        .and_then(|c| c.get("statusReadingsIgnored").cloned())
        .unwrap_or(json!([]));
    let mut out = Vec::new();
    for entry in cs.as_array().ok_or("meta conceptStatus is not a list")? {
        let property = entry["property"]
            .as_str()
            .ok_or("conceptStatus entry without property")?
            .to_owned();
        let mut values: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut gives_inactive = false;
        for (v, meanings) in entry["values"]
            .as_object()
            .ok_or("conceptStatus entry without values")?
        {
            let set: BTreeSet<String> = meanings
                .as_array()
                .ok_or("conceptStatus meanings are not a list")?
                .iter()
                .filter_map(|m| m.as_str().map(str::to_owned))
                .collect();
            gives_inactive |= set.contains("inactive");
            values.insert(v.clone(), set);
        }
        for ig in ignored.as_array().into_iter().flatten() {
            if ig["property"].as_str() != Some(&property) {
                continue;
            }
            for (v, meanings) in ig["values"].as_object().into_iter().flatten() {
                if let Some(set) = values.get_mut(v) {
                    for m in meanings.as_array().into_iter().flatten() {
                        if let Some(m) = m.as_str() {
                            set.remove(m);
                        }
                    }
                }
            }
        }
        out.push(StatusEntry {
            property,
            values,
            gives_inactive,
        });
    }
    Ok(out)
}

/// SQL selecting the concept ids (`subject_id`) whose readings contain `meaning`; None when no
/// entry gives it.
fn concepts_meaning(
    db: &Connection,
    entries: &[StatusEntry],
    meaning: &str,
) -> Result<Option<String>> {
    let mut parts = Vec::new();
    for en in entries {
        let vals: Vec<String> = en
            .values
            .iter()
            .filter(|(_, m)| m.contains(meaning))
            .map(|(v, _)| format!("'{}'", v.replace('\'', "''")))
            .collect();
        if vals.is_empty() {
            continue;
        }
        let pid = pid_of(db, &en.property)?.ok_or_else(|| {
            format!(
                "conceptStatus names {}, which the catalog does not have",
                en.property
            )
        })?;
        // (stored values compared exactly as text)
        parts.push(format!(
            "SELECT subject_id FROM literal WHERE property_id = {pid} AND CAST(value AS TEXT) IN ({})",
            vals.join(",")
        ));
    }
    Ok((!parts.is_empty()).then(|| parts.join(" UNION ")))
}

/// The SQL of the unlisted concepts (5.1), for the word index; None: none.
pub fn unlisted_sql(db: &Connection) -> Result<Option<String>> {
    let entries = status_entries(db)?;
    concepts_meaning(db, &entries, "unlisted")
}

/// When `conceptStatus` gives some value the meaning `inactive`: the number of concepts whose
/// stored `active` differs from 5.1. None: `concept.active` is source material.
pub fn status_disagreements(db: &Connection) -> Result<Option<i64>> {
    let entries = status_entries(db)?;
    if !entries.iter().any(|en| en.gives_inactive) {
        return Ok(None);
    }
    let inactive =
        concepts_meaning(db, &entries, "inactive")?.unwrap_or_else(|| "SELECT NULL WHERE 0".into());
    db.query_row(
        &format!("SELECT count(*) FROM concept WHERE active <> (id NOT IN ({inactive}))"),
        [],
        |r| r.get(0),
    )
    .map(Some)
    .map_err(e)
}

// ---------------------------------------------------------------------------------------------
// Rebuild after a status edit (section 9.3)

/// Recompute `concept.active` by 5.1 and number the concepts active first, keeping their
/// relative order; rewrite every table that holds a concept id. Returns the number of concepts
/// whose id changed. The caller rebuilds the derived tables (`writer::build_indexes`).
pub fn renumber_active_first(db: &Connection) -> Result<usize> {
    let entries = status_entries(db)?;
    if !entries.iter().any(|en| en.gives_inactive) {
        return Err(
            "no conceptStatus entry gives the meaning inactive: concept.active is source material"
                .into(),
        );
    }
    let n: i64 = db
        .query_row(
            "SELECT concept_count FROM code_system WHERE served=1",
            [],
            |r| r.get(0),
        )
        .map_err(e)?;
    let inactive =
        concepts_meaning(db, &entries, "inactive")?.unwrap_or_else(|| "SELECT NULL WHERE 0".into());
    db.execute_batch("BEGIN;").map_err(e)?;
    db.execute_batch(&format!(
        "UPDATE concept SET active = (id NOT IN ({inactive}));
         DROP TABLE IF EXISTS temp.concept_map;
         CREATE TEMP TABLE concept_map (old INTEGER PRIMARY KEY, new INTEGER NOT NULL);
         INSERT INTO temp.concept_map SELECT id, row_number() OVER (ORDER BY active DESC, id) FROM concept;
         DELETE FROM temp.concept_map WHERE old = new;"
    ))
    .map_err(e)?;
    let moved: i64 = db
        .query_row("SELECT count(*) FROM temp.concept_map", [], |r| r.get(0))
        .map_err(e)?;
    let map: HashMap<i64, i64> = db
        .prepare("SELECT old, new FROM temp.concept_map")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if moved > 0 {
        remap_columns(
            db,
            "temp.concept_map",
            &[
                ("concept", "id"),
                ("item", "concept_id"),
                ("link", "subject_id"),
                ("link", "target_id"),
                ("literal", "subject_id"),
                ("identifier", "subject_id"),
                ("record", "subject_id"),
                ("record", "target_id"),
                ("mapping", "concept_id"),
                ("property", "concept_id"),
                ("node_extra", "id"),
                ("ix_key", "id"),
            ],
        )?;
        remap_record_fields(db, &map, n)?;
        remap_orders(db, &map, n)?;
    }
    db.execute_batch(
        "UPDATE code_system SET active_count = (SELECT count(*) FROM concept WHERE active = 1) WHERE served = 1;
         DROP TABLE temp.concept_map;
         COMMIT;",
    )
    .map_err(e)?;
    Ok(moved as usize)
}

/// Rewrite each (table, column) by the map table (`old` -> `new`), through negative values so
/// that no key collides on the way.
fn remap_columns(db: &Connection, map: &str, columns: &[(&str, &str)]) -> Result<()> {
    for (table, column) in columns {
        if !has_table(db, table)? {
            continue;
        }
        db.execute_batch(&format!(
            "UPDATE {table} SET {column} = -(SELECT new FROM {map} WHERE old = {table}.{column}) \
               WHERE {column} IN (SELECT old FROM {map});
             UPDATE {table} SET {column} = -{column} WHERE {column} < 0;"
        ))
        .map_err(|err| format!("remap {table}.{column}: {err}"))?;
    }
    Ok(())
}

/// Node ids (concept ids) in `record.fields`: the fields of type `c` of the relation, without
/// the target field when the row's target is in `target_id`.
fn remap_record_fields(db: &Connection, map: &HashMap<i64, i64>, n: i64) -> Result<()> {
    let rels: Vec<(i64, Option<String>)> = db
        .prepare("SELECT id, fields FROM property WHERE shape = 'record'")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (rel, fields) in rels {
        let Some(fields) = fields else { continue };
        let fields: Value =
            serde_json::from_str(&fields).map_err(|err| format!("property {rel} fields: {err}"))?;
        let defs: Vec<(bool, bool)> = fields
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| (f["type"] == "c", f["target"] == true))
            .collect();
        if !defs.iter().any(|(c, _)| *c) {
            continue;
        }
        let rows: Vec<(i64, i64, Option<i64>, String)> = db
            .prepare("SELECT subject_id, seq, target_id, fields FROM record WHERE relation_id = ?1 AND fields IS NOT NULL")
            .map_err(e)?
            .query_map([rel], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        let mut upd = db
            .prepare("UPDATE record SET fields = ?4 WHERE relation_id = ?1 AND subject_id = ?2 AND seq = ?3")
            .map_err(e)?;
        for (subject, seq, target, raw) in rows {
            let mut values: Value =
                serde_json::from_str(&raw).map_err(|err| format!("record fields: {err}"))?;
            let Some(arr) = values.as_array_mut() else {
                continue;
            };
            let mut changed = false;
            let mut i = 0usize;
            for (is_concept, is_target) in &defs {
                if *is_target && target.is_some() {
                    continue;
                }
                if let Some(v) = arr.get_mut(i)
                    && *is_concept
                    && let Some(id) = v.as_i64()
                    && id <= n
                    && let Some(new) = map.get(&id)
                {
                    *v = json!(new);
                    changed = true;
                }
                i += 1;
            }
            if changed {
                upd.execute(params![rel, subject, seq, values.to_string()])
                    .map_err(e)?;
            }
        }
    }
    Ok(())
}

/// The importer's stored orders (`ix_order`, derived-by-importer) with the concept ids remapped:
/// `rank` is indexed by concept id, `ids` and `walk` hold concept ids.
fn remap_orders(db: &Connection, map: &HashMap<i64, i64>, n: i64) -> Result<()> {
    if !has_table(db, "ix_order")? {
        return Ok(());
    }
    let names: Vec<String> = db
        .prepare("SELECT DISTINCT name FROM ix_order")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let id = |v: u32| -> u32 { map.get(&i64::from(v)).map_or(v, |&x| x as u32) };
    for name in names {
        let blocks: Vec<Vec<u8>> = db
            .prepare("SELECT data FROM ix_order WHERE name = ?1 ORDER BY block")
            .map_err(e)?
            .query_map([&name], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        let values: Vec<u32> = blocks
            .iter()
            .flat_map(|b| b.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)))
            .collect();
        let new: Vec<u32> = match name.as_str() {
            "rank" => {
                let mut out = vec![0u32; values.len()];
                for (old, &r) in values.iter().enumerate() {
                    let target = if old == 0 || old as i64 > n {
                        old
                    } else {
                        id(old as u32) as usize
                    };
                    if target < out.len() {
                        out[target] = r;
                    }
                }
                out
            }
            // (the active walk is recomputed by the index build)
            "active" => continue,
            _ => values
                .iter()
                .map(|&v| if v == 0 { 0 } else { id(v) })
                .collect(),
        };
        db.execute("DELETE FROM ix_order WHERE name = ?1", [&name])
            .map_err(e)?;
        crate::writer::write_order_array(db, &name, &new, None)?;
    }
    Ok(())
}
