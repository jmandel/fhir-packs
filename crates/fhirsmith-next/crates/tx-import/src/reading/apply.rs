//! Applying a `SystemReading` to a round-3 `tx-terminology/1` SQLite database to produce the
//! `fhir-reading` revision (docs/format-round4-spec.md sections 3, 7, 8).

use super::renumber::{renumber_active_first, status_disagreements};
use super::{
    FILTER_DDL, FilterRow, Filters, ITEM_USE_DDL, PROPERTY_DDL, REQUIRES, Reads, Step,
    SystemReading, e, filter, is_final, pid_of, props,
};
use crate::writer::Result;
use fhirsmith_next::edition::reading::{KEYS, REMOVED_KEYS};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

/// Give a finished round-3 file (importer output, or a round-3 file `upgrade` copied) the FHIR
/// reading of its system (module doc). The caller rebuilds the derived tables after
/// (`writer::build_indexes`) and finishes the file.
pub fn apply(db: &Connection) -> Result<Value> {
    if is_final(db)? {
        return Err("already in the fhir-reading revision".into());
    }
    let (cs_id, system, n): (i64, String, i64) = db
        .query_row(
            "SELECT cs_id, uri, concept_count FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|err| format!("the served code_system row: {err}"))?;
    let reading = crate::importers::system_reading(&system).unwrap_or_default();
    apply_reading(db, &reading, cs_id, n)
}

/// `apply` with the reading given (tests: a reading of their own).
pub fn apply_reading(
    db: &Connection,
    reading: &SystemReading,
    cs_id: i64,
    n: i64,
) -> Result<Value> {
    let mut stats = Map::new();
    db.execute_batch("BEGIN;").map_err(e)?;

    // 1. the catalog tables of section 3
    rewrite_property_table(db)?;
    rewrite_item_use_table(db)?;
    db.execute_batch("DROP TABLE IF EXISTS filter;")
        .map_err(e)?;
    db.execute_batch(FILTER_DDL).map_err(e)?;

    // 2. new catalog rows and the data changes
    for p in &reading.new_properties {
        // (an item-use row only where an item use of the file is reported as it)
        if p.shape == "item-use" {
            let named: bool = reading.uses.iter().any(|u| {
                u.as_property == Some(p.code.as_str())
                    && db
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM item_use WHERE code=?)",
                            [u.code],
                            |r| r.get(0),
                        )
                        .unwrap_or(false)
            });
            if !named {
                continue;
            }
        }
        if pid_of(db, &p.code)?.is_some() {
            return Err(format!("new property {} is already in the catalog", p.code));
        }
        db.execute(
            "INSERT INTO property (id, cs_id, code, shape, fhir_type, subject_kind, presentation) \
             VALUES ((SELECT coalesce(max(id),0)+1 FROM property), ?1, ?2, ?3, ?4, 'concept', ?5)",
            params![cs_id, p.code, p.shape, p.fhir_type, p.presentation],
        )
        .map_err(e)?;
    }
    if !reading.new_properties.is_empty() {
        stats.insert("newProperties".into(), json!(reading.new_properties.len()));
    }
    for step in &reading.steps {
        let changed = run_step(db, step, n, reading)?;
        stats.insert(step.name().into(), json!(changed));
    }

    // 3. the reading columns, by rule
    let catalog = props(db)?;
    let mut ruled = 0usize;
    for p in &catalog {
        let Some(r) = reading.rows.iter().find(|r| r.sel.matches(p)) else {
            continue;
        };
        ruled += 1;
        let text = |v: Option<&str>| v.map(|s| rusqlite::types::Value::Text(s.to_owned()));
        let int = |v: Option<i64>| v.map(rusqlite::types::Value::Integer);
        let mut sets: Vec<(&str, rusqlite::types::Value)> = Vec::new();
        for (column, value) in [
            ("fhir_code", text(r.fhir_code)),
            (
                "also_asked_as",
                r.also_asked_as
                    .map(|a| rusqlite::types::Value::Text(json!(a).to_string())),
            ),
            ("lookup", text(r.lookup)),
            ("expansion", text(r.expansion)),
            ("lookup_rank", int(r.lookup_rank)),
            ("expansion_rank", int(r.expansion_rank)),
            ("true_value", text(r.true_value)),
            (
                "internal",
                r.internal.then_some(rusqlite::types::Value::Integer(1)),
            ),
            ("alias_parameter", text(r.alias_parameter)),
            ("alias_extension", text(r.alias_extension)),
            ("alias_literals", text(r.alias_literals)),
            ("presentation", text(r.presentation)),
        ] {
            if let Some(v) = value {
                sets.push((column, v));
            }
        }
        if let Some(s) = r.shape {
            sets.push(("shape", rusqlite::types::Value::Text(s.to_owned())));
        }
        if let Some(t) = r.fhir_type {
            sets.push(("fhir_type", rusqlite::types::Value::Text(t.to_owned())));
        }
        for (column, value) in sets {
            db.execute(
                &format!("UPDATE property SET {column}=?1 WHERE id=?2"),
                params![value, p.id],
            )
            .map_err(e)?;
        }
    }
    stats.insert("propertiesByRule".into(), json!(ruled));
    // an internal row is never reported or declared (3.1 contract: no uri; RxNorm's `@` rows
    // repeat their relationship's uri)
    db.execute_batch(
        "UPDATE property SET lookup='never', expansion='never', uri=NULL WHERE internal=1;",
    )
    .map_err(e)?;
    if reading.expansion_rank_is_id {
        db.execute_batch("UPDATE property SET expansion_rank=id;")
            .map_err(e)?;
    }

    // 4. item uses
    for u in &reading.uses {
        let found: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM item_use WHERE code=?)",
                [u.code],
                |r| r.get(0),
            )
            .map_err(e)?;
        if !found {
            continue;
        }
        db.execute(
            "UPDATE item_use SET role=?2, as_property=?3, language_display_rank=?4 WHERE code=?1",
            params![u.code, u.role, u.as_property, u.language_display_rank],
        )
        .map_err(e)?;
    }

    // 5. filter rows
    let rows = filter_rows(db, &reading.filters)?;
    {
        let mut ins = db
            .prepare(
                "INSERT INTO filter (id, code, code_pattern, code_any_case, description, operators, reads, \
                 allowed_values, value_prefix, value_case, value_as_display, where_literal, then_link) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            )
            .map_err(e)?;
        for (i, f) in rows.iter().enumerate() {
            let reads = match &f.reads {
                Reads::One(s) => json!(s),
                Reads::Many(v) => json!(v),
            };
            ins.execute(params![
                i as i64 + 1,
                f.code,
                f.code_pattern,
                f.code_any_case,
                f.description,
                json!(f.operators).to_string(),
                reads.to_string(),
                f.allowed_values.as_ref().map(Value::to_string),
                f.value_prefix,
                f.value_case,
                f.value_as_display,
                f.where_literal.as_ref().map(Value::to_string),
                f.then_link,
            ])
            .map_err(e)?;
        }
    }
    stats.insert("filters".into(), json!(rows.len()));

    // 6. meta
    // Preserve importer-selected `--upstream-order` (`behaviour.expansionOrder = "stored"` with
    // stored `ix_order` rank/ids, e.g. ICD-11 Foundation) before removing round-3 `behaviour.*` keys.
    let had_stored_expansion_order: bool = db
        .query_row(
            "SELECT value FROM meta WHERE key='behaviour.expansionOrder'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(e)?
        .is_some_and(|v| v == "\"stored\"")
        && db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ix_order')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(e)?
        && db
            .query_row(
                "SELECT count(DISTINCT name)=2 FROM ix_order WHERE name IN ('rank','ids')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(e)?;
    let had_rank_search_tie: bool = db
        .query_row(
            "SELECT value FROM meta WHERE key='searchTieBreak'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(e)?
        .is_some_and(|v| v == "rank");

    let mut written = Vec::new();
    for (key, value) in &reading.meta {
        if !KEYS.contains(key) {
            return Err(format!(
                "meta {key} is not a key of the fhir-reading revision"
            ));
        }
        let mut value = value.clone();
        if *key == "order"
            && had_stored_expansion_order
            && let Some(obj) = value.as_object_mut()
        {
            obj.entry("expansion".to_owned())
                .or_insert_with(|| json!(["stored"]));
            if had_rank_search_tie {
                obj.insert("searchTies".to_owned(), json!(["stored"]));
            }
        }
        if *key == "compatibility"
            && let Some(obj) = value.as_object_mut()
            && let Some(rules) = obj
                .get_mut("lookupRankWhenConceptHas")
                .and_then(Value::as_array_mut)
        {
            let mut kept = Vec::with_capacity(rules.len());
            for rule in rules.drain(..) {
                let prop_ok = rule
                    .get("property")
                    .and_then(Value::as_str)
                    .is_some_and(|c| pid_of(db, c).ok().flatten().is_some());
                let when_ok = rule
                    .get("when")
                    .and_then(Value::as_str)
                    .is_some_and(|c| pid_of(db, c).ok().flatten().is_some());
                if prop_ok && when_ok {
                    kept.push(rule);
                }
            }
            if kept.is_empty() {
                obj.remove("lookupRankWhenConceptHas");
            } else {
                *rules = kept;
            }
            if obj.is_empty() {
                continue;
            }
        }
        if *key == "implicitMaps" && !reading.associations.is_empty() {
            let present = associations_present(db, &reading.associations)?;
            if !present.is_empty() {
                value["associations"] = Value::Array(present);
            }
        }
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
            params![key, value.to_string()],
        )
        .map_err(e)?;
        written.push(*key);
    }
    if !reading.associations.is_empty() && !reading.meta.iter().any(|(k, _)| *k == "implicitMaps") {
        let present = associations_present(db, &reading.associations)?;
        if !present.is_empty() {
            db.execute(
                "INSERT OR REPLACE INTO meta VALUES ('implicitMaps', ?1)",
                [json!({"associations": present}).to_string()],
            )
            .map_err(e)?;
            written.push("implicitMaps");
        }
    }
    db.execute_batch("DELETE FROM meta WHERE key LIKE 'behaviour.%';")
        .map_err(e)?;
    for key in REMOVED_KEYS {
        db.execute("DELETE FROM meta WHERE key=?", [key])
            .map_err(e)?;
    }
    // (the word index keys are rebuilt from `search`)
    db.execute_batch("DELETE FROM meta WHERE key LIKE 'ix.ix_word.%';")
        .map_err(e)?;
    db.execute(
        "INSERT OR REPLACE INTO meta VALUES ('requires', ?1)",
        [json!(REQUIRES).to_string()],
    )
    .map_err(e)?;
    stats.insert("metaKeys".into(), json!(written));
    db.execute_batch("COMMIT;").map_err(e)?;

    // 7. concept.active by 5.1
    match status_disagreements(db)? {
        None => {}
        Some(0) => {
            stats.insert("statusAgrees".into(), json!(true));
        }
        Some(k) => {
            let moved = renumber_active_first(db)?;
            stats.insert(
                "statusRebuilt".into(),
                json!({"disagreed": k, "moved": moved}),
            );
        }
    }
    Ok(Value::Object(stats))
}

/// The final `property` table: the columns of section 3.1, round 3's mapped by section 8.2.
fn rewrite_property_table(db: &Connection) -> Result<()> {
    let sql = format!(
        "{ddl_new}
         INSERT INTO property_r4 (id,cs_id,code,fhir_code,also_asked_as,uri,display,concept_id,shape,role,fhir_type,
           subject_kind,subsumption,closure_from,refinable,wildcard,inverse_of,by_target,by_subject,ordered,
           lookup,expansion,true_value,presentation,value_system,fields)
         SELECT id,cs_id,code,reported_as,also_asked_as,uri,display,concept_id,shape,role,fhir_type,
           subject_kind,subsumption,closure_from,refinable,wildcard,inverse_of,by_target,by_subject,ordered,
           CASE report WHEN 'named' THEN 'named' WHEN 'never' THEN 'never' ELSE 'default' END,
           CASE report WHEN 'always' THEN 'always' WHEN 'never' THEN 'never' ELSE 'asked' END,
           true_value,presentation,value_system,fields FROM property;
         DROP TABLE property;
         ALTER TABLE property_r4 RENAME TO property;",
        ddl_new = PROPERTY_DDL.replacen("CREATE TABLE property", "CREATE TABLE property_r4", 1),
    );
    db.execute_batch(&sql)
        .map_err(|err| format!("property table: {err}"))
}

/// The final `item_use` table: role `name` -> `display`, `reported_as` -> `as_property`.
fn rewrite_item_use_table(db: &Connection) -> Result<()> {
    let sql = format!(
        "{ddl}
         INSERT INTO item_use_r4 (use_id,system,code,display,role,as_property,language_display_rank)
         SELECT use_id,system,code,display,CASE role WHEN 'name' THEN 'display' ELSE role END,reported_as,NULL
         FROM item_use;
         DROP TABLE item_use;
         ALTER TABLE item_use_r4 RENAME TO item_use;",
        ddl = ITEM_USE_DDL.replacen("CREATE TABLE item_use", "CREATE TABLE item_use_r4", 1),
    );
    db.execute_batch(&sql)
        .map_err(|err| format!("item_use table: {err}"))
}

fn run_step(db: &Connection, step: &Step, n: i64, reading: &SystemReading) -> Result<usize> {
    let need = |code: &str| -> Result<i64> {
        pid_of(db, code)?.ok_or_else(|| format!("{step:?}: no property {code}"))
    };
    match step {
        Step::LiteralOnEveryConcept { property, value } => {
            let pid = need(property)?;
            db.execute(
                "INSERT INTO literal (subject_id, property_id, group_id, value, active) \
                 SELECT c.id, ?1, 0, ?2, 1 FROM concept c \
                 WHERE NOT EXISTS (SELECT 1 FROM literal l WHERE l.subject_id = c.id AND l.property_id = ?1)",
                params![pid, value],
            )
            .map_err(e)
        }
        Step::AllItemsActive => db
            .execute("UPDATE item SET active = 1 WHERE active = 0", [])
            .map_err(e),
        Step::DropLiterals { property } => match pid_of(db, property)? {
            Some(pid) => db
                .execute("DELETE FROM literal WHERE property_id = ?1", [pid])
                .map_err(e),
            None => Ok(0),
        },
        Step::UsesFromItemLiteral { property, values } => {
            let Some(pid) = pid_of(db, property)? else {
                return Ok(0);
            };
            let found: Vec<String> = db
                .prepare("SELECT DISTINCT CAST(value AS TEXT) FROM literal WHERE property_id = ?1")
                .map_err(e)?
                .query_map([pid], |r| r.get(0))
                .map_err(e)?
                .collect::<rusqlite::Result<_>>()
                .map_err(e)?;
            // (the listed values in their order, then any other value the file has)
            let mut all: Vec<String> = values.iter().map(|v| (*v).to_owned()).collect();
            let mut others: Vec<&String> = found
                .iter()
                .filter(|v| !values.contains(&v.as_str()))
                .collect();
            others.sort();
            all.extend(others.into_iter().cloned());
            let on_concepts: i64 = db
                .query_row(
                    "SELECT count(*) FROM literal WHERE property_id = ?1 AND subject_id <= ?2",
                    params![pid, n],
                    |r| r.get(0),
                )
                .map_err(e)?;
            if on_concepts > 0 {
                return Err(format!(
                    "{property}: {on_concepts} rows on concepts, not items"
                ));
            }
            let first: i64 = db
                .query_row("SELECT coalesce(max(use_id),0) FROM item_use", [], |r| {
                    r.get(0)
                })
                .map_err(e)?;
            for (i, v) in all.iter().enumerate() {
                db.execute(
                    "INSERT INTO item_use (use_id, system, code, display) VALUES (?1, NULL, ?2, ?2)",
                    params![first + 1 + i as i64, v],
                )
                .map_err(e)?;
            }
            let moved = db
                .execute(
                    "UPDATE item SET use_id = (SELECT u.use_id FROM literal l JOIN item_use u ON u.code = l.value \
                       AND u.system IS NULL WHERE l.property_id = ?1 AND l.subject_id = item.id) \
                     WHERE id IN (SELECT subject_id FROM literal WHERE property_id = ?1)",
                    [pid],
                )
                .map_err(e)?;
            db.execute("DELETE FROM literal WHERE property_id = ?1", [pid])
                .map_err(e)?;
            db.execute("DELETE FROM value_label WHERE property_id = ?1", [pid])
                .map_err(e)?;
            db.execute("DELETE FROM property WHERE id = ?1", [pid])
                .map_err(e)?;
            Ok(moved)
        }
        Step::MappingsByImplicitMaps => {
            let maps = reading
                .meta
                .iter()
                .find(|(k, _)| *k == "implicitMaps")
                .and_then(|(_, v)| v["maps"].as_array().cloned())
                .ok_or("MappingsByImplicitMaps without implicitMaps.maps")?;
            let mut changed = 0;
            for m in maps {
                let (Some(system), Some(key)) = (m[0].as_str(), m[1].as_str()) else {
                    return Err(format!("implicitMaps map {m}"));
                };
                let pid = need(key)?;
                changed += db
                    .execute(
                        "UPDATE mapping SET property_id = ?1 WHERE system = ?2",
                        params![pid, system],
                    )
                    .map_err(e)?;
            }
            Ok(changed)
        }
    }
}

fn associations_present(db: &Connection, all: &[Value]) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for a in all {
        let relation = a["relation"].as_str().unwrap_or_default();
        let present: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM record r JOIN property p ON p.id = r.relation_id \
                 WHERE p.code = ?1 AND p.shape = 'record')",
                [relation],
                |r| r.get(0),
            )
            .map_err(e)?;
        if present {
            out.push(a.clone());
        }
    }
    Ok(out)
}

fn filter_rows(db: &Connection, gens: &[Filters]) -> Result<Vec<FilterRow>> {
    let catalog = props(db)?;
    let internal: HashSet<i64> = db
        .prepare("SELECT id FROM property WHERE internal = 1")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let labelled: HashSet<i64> = db
        .prepare("SELECT DISTINCT property_id FROM value_label")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let catalog_codes: HashSet<&str> = catalog.iter().map(|p| p.code.as_str()).collect();
    let mut out = Vec::new();
    for g in gens {
        match g {
            Filters::Row(r) => out.push(r.clone()),
            Filters::EachProperty {
                sel,
                except,
                operators,
                code_any_case,
                value_prefix,
                reads_prefix,
                links_as_display,
                labels_as_display,
            } => {
                for p in &catalog {
                    if !sel.matches(p)
                        || except.contains(&p.code.as_str())
                        || internal.contains(&p.id)
                        || p.shape == "record"
                    {
                        continue;
                    }
                    let reads = match reads_prefix {
                        Some(pfx) => {
                            let target = format!("{pfx}{}", p.code);
                            if !catalog_codes.contains(target.as_str()) {
                                continue;
                            }
                            target
                        }
                        None => p.code.clone(),
                    };
                    let mut f = filter(&p.code, operators, &reads);
                    f.code_any_case = *code_any_case;
                    f.value_prefix = *value_prefix;
                    f.value_as_display = match p.shape.as_str() {
                        "link" => *links_as_display,
                        "literal" | "both" => *labels_as_display && labelled.contains(&p.id),
                        _ => false,
                    };
                    out.push(f);
                }
            }
        }
    }
    Ok(out)
}
