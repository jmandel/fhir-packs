//! Shared row encoding. The caller owns transaction, row IDs and physical ordering.
use super::{
    code_systems::{add_names, walk_value, without},
    error,
    store_util::ids_blob,
    value_sets::{REST_COLUMNS, value_set_summary},
};
use crate::{
    TxError,
    concept_names::NamePostings,
    field,
    indexed::{Indexed, ValueSetRow, inactive, str_value},
    list, primitive, text_search,
};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub fn code_system(
    tx: &Connection,
    cs: i64,
    file: &str,
    slot: usize,
    source: Value,
    leaf: bool,
) -> Result<usize, TxError> {
    tx.prepare_cached("INSERT INTO p_source VALUES(?,?)")
        .map_err(error)?
        .execute(params![cs, source.to_string()])
        .map_err(error)?;
    let index = Indexed::new(source);
    let c = index.c();
    let resource = &index.resource;
    let mut concept = tx
        .prepare_cached("INSERT INTO p_concept VALUES(?,?,?,?,?)")
        .map_err(error)?;
    let mut node = tx
        .prepare_cached("INSERT INTO p_node VALUES(?,?,?)")
        .map_err(error)?;
    let mut parents = tx
        .prepare_cached("INSERT INTO p_parent VALUES(?,?,?,?)")
        .map_err(error)?;
    let mut children = tx
        .prepare_cached("INSERT INTO p_child VALUES(?,?,?,?)")
        .map_err(error)?;
    let mut values = tx
        .prepare_cached("INSERT INTO p_value VALUES(?,?,?,?,?)")
        .map_err(error)?;
    let mut lower_codes = tx
        .prepare_cached("INSERT INTO p_code VALUES(?,?,?)")
        .map_err(error)?;
    let mut known = tx
        .prepare_cached("INSERT INTO p_known VALUES(?,?,?,?,?,?)")
        .map_err(error)?;
    let mut names = HashMap::<String, NamePostings<usize>>::new();
    let default = resource["language"].as_str().unwrap_or("en");
    let mut dynamic_known = false;
    for (ord, code) in c.order.iter().enumerate() {
        let fact = index.uncached_fact(ord);
        concept
            .execute(params![cs, ord, c.nesting[ord], code, !inactive(&fact)])
            .map_err(error)?;
        let own = index.node_of(ord);
        let own = &*own;
        node.execute(params![cs, ord, without(own, "concept").to_string()])
            .map_err(error)?;
        lower_codes
            .execute(params![cs, code.to_lowercase(), ord])
            .map_err(error)?;
        let k = index.known_values(&fact);
        if k.not_selectable.is_some() || k.status.is_some() || k.inactive || k.deprecated {
            known
                .execute(params![
                    cs,
                    ord,
                    k.not_selectable,
                    k.status,
                    k.inactive,
                    k.deprecated
                ])
                .map_err(error)?;
        }
        for p in list(&fact, "property") {
            dynamic_known |= p["valueDateTime"].is_string();
            if let Some(v) = primitive(p) {
                values
                    .execute(params![
                        cs,
                        field(p, "code"),
                        str_value(v),
                        ord,
                        p["_derived"] == true
                    ])
                    .map_err(error)?;
            }
        }
        for (seq, parent) in c.parents.get(code).into_iter().flatten().enumerate() {
            parents
                .execute(params![cs, ord, seq, parent])
                .map_err(error)?;
        }
        for (seq, child) in c.children.get(&ord).into_iter().flatten().enumerate() {
            children
                .execute(params![cs, ord, seq, child])
                .map_err(error)?;
        }
        add_names(&mut names, ord, own, default);
    }
    let mut word = tx
        .prepare_cached("INSERT INTO p_word VALUES(?,?,?,?,?)")
        .map_err(error)?;
    let mut word_languages = Vec::new();
    let mut names: BTreeMap<_, _> = names.into_iter().collect();
    for (lang, postings) in &mut names {
        postings.finish(lang);
        if postings.entries().next().is_some() {
            word_languages.push(lang);
        }
        for (w, ids) in postings.entries() {
            word.execute(params![
                cs,
                lang,
                w,
                text_search::stem(w, lang),
                ids_blob(ids)
            ])
            .map_err(error)?;
        }
    }
    word_languages.sort_unstable();
    tx.prepare_cached("INSERT INTO p_walk VALUES(?,?)")
        .map_err(error)?
        .execute(params![cs, walk_value(&index).to_string()])
        .map_err(error)?;
    let mut header = without(resource, "concept");
    if leaf {
        header.as_object_mut().unwrap().shift_remove("text");
    }
    tx.prepare_cached("INSERT INTO p_header VALUES(?,?,?,?,?,?,?,?,?)")
        .map_err(error)?
        .execute(params![
            cs,
            file,
            slot,
            c.order.len(),
            header.to_string(),
            serde_json::to_string(&index.text_languages().iter().collect::<BTreeSet<_>>())
                .map_err(error)?,
            serde_json::to_string(&index.declared().iter().collect::<BTreeSet<_>>())
                .map_err(error)?,
            serde_json::to_string(&word_languages).map_err(error)?,
            dynamic_known
        ])
        .map_err(error)?;
    if leaf {
        tx.execute("INSERT INTO p_complete VALUES(?)", [file])
            .map_err(error)?;
    }
    Ok(c.order.len())
}

/// Expansion rows are read from body.raw on demand. Keep their original position.
pub fn leaf_value_set(
    tx: &Connection,
    n: i64,
    file: &str,
    mut source: Value,
) -> Result<(), TxError> {
    let at = if source["compose"].is_object() {
        source
            .get_mut("expansion")
            .and_then(Value::as_object_mut)
            .and_then(|exp| {
                let pos = exp.keys().position(|k| k == "contains")?;
                exp.shift_remove("contains");
                Some(pos)
            })
    } else {
        None
    };
    let mut row = Indexed::installed_from_file(source, None, None, None)?
        .value_set_row()
        .ok_or_else(|| error("invalid ValueSet row"))?;
    row.contains_at = at;
    if let Some(fields) = row.metadata.as_object_mut() {
        fields.shift_remove("text");
    }
    value_set(tx, n, file, row)
}

pub fn value_set(tx: &Connection, n: i64, file: &str, row: ValueSetRow) -> Result<(), TxError> {
    let mut add = tx
        .prepare_cached("INSERT INTO value_set VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
        .map_err(error)?;
    let mut body = tx
        .prepare_cached("INSERT INTO value_set_body VALUES(?,?,?)")
        .map_err(error)?;
    let mut extra = row
        .definition
        .as_ref()
        .and_then(|_| value_set_summary(&row.metadata));
    let columns = REST_COLUMNS.map(|name| row.metadata[name].as_str());
    let extra_json = if let Some(fields) = &mut extra {
        fields.shift_remove("resourceType");
        for (name, text) in REST_COLUMNS.into_iter().zip(columns) {
            if text.is_some() {
                fields.shift_remove(name);
            }
        }
        (!fields.is_empty())
            .then(|| serde_json::to_string(fields))
            .transpose()
            .map_err(error)?
    } else {
        None
    };
    let imports = (!row.imports.is_empty())
        .then(|| serde_json::to_string(&row.imports))
        .transpose()
        .map_err(error)?;
    let systems = (!row.include_systems.is_empty())
        .then(|| serde_json::to_string(&row.include_systems))
        .transpose()
        .map_err(error)?;
    body.execute(params![n, row.metadata.to_string(), row.definition])
        .map_err(error)?;
    add.execute(params![
        n,
        file,
        columns[0],
        columns[1],
        columns[2],
        columns[3],
        columns[4],
        columns[5],
        columns[6],
        columns[7],
        columns[8],
        row.definition.is_some(),
        row.costly,
        row.contains_at,
        extra.is_some(),
        extra_json,
        imports,
        systems,
    ])
    .map_err(error)?;
    Ok(())
}
