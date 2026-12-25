//! Verifier contracts of a `fhir-reading` revision file (docs/format-round4-spec.md sections
//! 3, 4, 6, 10; the kept round-3 checks live in `writer::check_contracts`).

use super::renumber::status_disagreements;
use super::{
    FHIR_READING, ITEM_USE_DDL, PROPERTY_DDL, REMOVED_PROPERTY_COLUMNS, e, has_column, has_table,
    reads_list, set_properties,
};
use crate::writer::Result;
use fhirsmith_next::edition::reading::{REMOVED_COMPATIBILITY, REMOVED_KEYS, is_message_id};
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

const MEANINGS: &[&str] = &["inactive", "deprecated", "notSelectable", "unlisted"];
const OPERATORS: &[&str] = &[
    "=",
    "is-a",
    "descendent-of",
    "is-not-a",
    "regex",
    "in",
    "not-in",
    "generalizes",
    "child-of",
    "descendent-leaf",
    "exists",
    // (VCL `of` and set-valued `in` only, 5.5.5)
    "of",
];
const SHAPES: &[&str] = &[
    "link",
    "literal",
    "both",
    "identifier",
    "record",
    "union",
    "item-use",
    "mapping",
    "reading",
];
const GRAMMARS: &[&str] = &["snomed", "icd11", "cpt"];
const READ_WORDS: &[&str] = &["concept", "inactive", "display", "designations", "grammar"];

fn fail<T>(m: impl Into<String>) -> Result<T> {
    Err(format!("contract: {}", m.into()))
}

fn words(v: &Value, key: &str, allowed: &[&str]) -> Result<()> {
    let a = v
        .as_array()
        .ok_or(format!("contract: {key} is not a list"))?;
    for w in a {
        match w.as_str() {
            Some(s) if allowed.contains(&s) => {}
            _ => return fail(format!("{key}: {w} is not one of {allowed:?}")),
        }
    }
    Ok(())
}

fn only_members(v: &Value, key: &str, allowed: &[&str]) -> Result<Map<String, Value>> {
    let o = v
        .as_object()
        .ok_or(format!("contract: meta {key} is not a JSON object"))?;
    if let Some(k) = o.keys().find(|k| !allowed.contains(&k.as_str())) {
        return fail(format!("meta {key} has the unknown member {k}"));
    }
    Ok(o.clone())
}

fn is_str_list(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}

fn check_status_list(v: &Value, key: &str, literals: &HashSet<String>) -> Result<()> {
    let list = v
        .as_array()
        .ok_or(format!("contract: {key} is not a list"))?;
    let mut seen = HashSet::new();
    for en in list {
        let o = only_members(en, key, &["property", "values"])?;
        let p = o
            .get("property")
            .and_then(Value::as_str)
            .ok_or(format!("contract: {key} entry without a property"))?;
        if !literals.contains(p) {
            return fail(format!("{key} names {p}, which is not a literal property"));
        }
        if !seen.insert(p.to_owned()) {
            return fail(format!("{key} has two entries for {p}"));
        }
        let values = o
            .get("values")
            .and_then(Value::as_object)
            .ok_or(format!("contract: {key} entry {p} without values"))?;
        for (val, meanings) in values {
            let m = meanings
                .as_array()
                .filter(|m| !m.is_empty())
                .ok_or(format!("contract: {key} {p} {val}: not a non-empty list"))?;
            let mut distinct = HashSet::new();
            for x in m {
                match x.as_str() {
                    Some(s) if MEANINGS.contains(&s) && distinct.insert(s) => {}
                    _ => return fail(format!("{key} {p} {val}: meaning {x} unknown or repeated")),
                }
            }
        }
    }
    Ok(())
}

/// Check the meta keys of this revision (shapes and word lists, section 4 and 6) and the
/// contracts of section 10 that the kept checks of `writer::check_contracts` do not cover.
pub fn check_contracts(db: &Connection) -> Result<()> {
    let meta: HashMap<String, String> = db
        .prepare("SELECT key, value FROM meta")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let json = |k: &str| -> Result<Option<Value>> {
        meta.get(k)
            .map(|raw| {
                serde_json::from_str::<Value>(raw)
                    .map_err(|_| format!("contract: meta {k} is not JSON: {raw}"))
            })
            .transpose()
    };
    // identification
    if meta.get("format").map(String::as_str) != Some(crate::writer::FORMAT) {
        return fail("meta format is not tx-terminology/1");
    }
    match json("requires")? {
        Some(Value::Array(a))
            if a.len() == 2
                && a.iter().any(|f| f == "identifier-text")
                && a.iter().any(|f| f == FHIR_READING) => {}
        other => {
            return fail(format!(
                "meta requires is {other:?}, not [\"identifier-text\",\"fhir-reading\"]"
            ));
        }
    }
    if let Some(k) = meta
        .keys()
        .find(|k| k.starts_with("behaviour.") || REMOVED_KEYS.contains(&k.as_str()))
    {
        return fail(format!("meta {k} is a key of round 3"));
    }
    if let Some(k) = meta
        .keys()
        .find(|k| !fhirsmith_next::edition::file_facts::is_known_key(k))
    {
        return fail(format!("meta {k} is not a key of the format"));
    }
    for c in REMOVED_PROPERTY_COLUMNS {
        if has_column(db, "property", c)? {
            return fail(format!("property has the removed column {c}"));
        }
    }
    if has_column(db, "item_use", "reported_as")? {
        return fail("item_use has the removed column reported_as");
    }
    for (table, ddl) in [("property", PROPERTY_DDL), ("item_use", ITEM_USE_DDL)] {
        let want: Vec<String> = column_names_of_ddl(ddl);
        let got: Vec<String> = db
            .prepare(&format!(
                "SELECT name FROM pragma_table_info('{table}') ORDER BY cid"
            ))
            .map_err(e)?
            .query_map([], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        if got != want {
            return fail(format!("{table} columns {got:?}, not {want:?}"));
        }
    }
    if !has_table(db, "filter")? {
        return fail("no filter table");
    }

    // the catalog (3.1)
    #[derive(Debug)]
    struct P {
        id: i64,
        code: String,
        fhir_code: Option<String>,
        also: Option<String>,
        shape: String,
        role: Option<String>,
        fhir_type: Option<String>,
        lookup: String,
        expansion: String,
        lookup_rank: Option<i64>,
        expansion_rank: Option<i64>,
        internal: i64,
        uri: Option<String>,
        alias: [Option<String>; 3],
        presentation: Option<String>,
    }
    let catalog: Vec<P> = db
        .prepare(
            "SELECT id, code, fhir_code, also_asked_as, shape, role, fhir_type, lookup, expansion, lookup_rank, \
             expansion_rank, internal, uri, alias_parameter, alias_extension, alias_literals, presentation \
             FROM property ORDER BY id",
        )
        .map_err(e)?
        .query_map([], |r| {
            Ok(P {
                id: r.get(0)?,
                code: r.get(1)?,
                fhir_code: r.get(2)?,
                also: r.get(3)?,
                shape: r.get(4)?,
                role: r.get(5)?,
                fhir_type: r.get(6)?,
                lookup: r.get(7)?,
                expansion: r.get(8)?,
                lookup_rank: r.get(9)?,
                expansion_rank: r.get(10)?,
                internal: r.get(11)?,
                uri: r.get(12)?,
                alias: [r.get(13)?, r.get(14)?, r.get(15)?],
                presentation: r.get(16)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let by_code: HashMap<&str, &P> = catalog.iter().map(|p| (p.code.as_str(), p)).collect();
    let mut names: HashMap<String, i64> = HashMap::new();
    let mut aliased = 0;
    let mut status_rows = 0;
    for p in &catalog {
        let at = |m: String| format!("contract: property {} ({}): {m}", p.code, p.id);
        if !SHAPES.contains(&p.shape.as_str()) {
            return Err(at(format!("shape {}", p.shape)));
        }
        if !["default", "named", "never"].contains(&p.lookup.as_str()) {
            return Err(at(format!("lookup {}", p.lookup)));
        }
        if !["asked", "always", "never"].contains(&p.expansion.as_str()) {
            return Err(at(format!("expansion {}", p.expansion)));
        }
        if p.lookup_rank.is_some_and(|r| r < 0) || p.expansion_rank.is_some_and(|r| r < 0) {
            return Err(at("a negative rank".into()));
        }
        if p.fhir_code.as_deref() == Some("") {
            return Err(at("an empty fhir_code".into()));
        }
        if !matches!(p.internal, 0 | 1) {
            return Err(at(format!("internal {}", p.internal)));
        }
        if p.internal == 1 && (p.lookup != "never" || p.expansion != "never" || p.uri.is_some()) {
            return Err(at("internal, but reported or with a uri".into()));
        }
        if p.alias.iter().any(Option::is_some) {
            if p.shape != "identifier" {
                return Err(at(
                    "alias columns on a row that is not an identifier scheme".into(),
                ));
            }
            aliased += 1;
            if let Some(l) = &p.alias[2]
                && !serde_json::from_str::<Value>(l).is_ok_and(|v| v.is_object())
            {
                return Err(at(format!("alias_literals {l} is not a JSON object")));
            }
        }
        if let Some(x) = &p.presentation {
            check_presentation(x, &p.shape).map_err(at)?;
        }
        match p.role.as_deref() {
            None | Some("language") => {}
            Some("status") => {
                status_rows += 1;
                if p.shape != "literal" {
                    return Err(at("role status on a row that is not a literal".into()));
                }
            }
            Some(r) => return Err(at(format!("role {r}"))),
        }
        if p.shape == "reading" {
            if !["inactive", "deprecated", "notSelectable"].contains(&p.code.as_str())
                || p.fhir_type.as_deref() != Some("boolean")
            {
                return Err(at(
                    "a reading row must be inactive, deprecated or notSelectable, boolean".into(),
                ));
            }
            let rows: i64 = db
                .query_row(
                    "SELECT (SELECT count(*) FROM link WHERE property_id=?1)+(SELECT count(*) FROM literal WHERE property_id=?1)\
                     +(SELECT count(*) FROM identifier WHERE property_id=?1)+(SELECT count(*) FROM record WHERE relation_id=?1)",
                    [p.id],
                    |r| r.get(0),
                )
                .map_err(e)?;
            if rows > 0 {
                return Err(at(format!("a reading row with {rows} fact rows")));
            }
        }
        if p.internal == 0 && p.shape != "record" {
            let name = p.fhir_code.clone().unwrap_or_else(|| p.code.clone());
            if let Some(other) = names.insert(name.clone(), p.id) {
                return Err(at(format!(
                    "reported name {name} is also property {other}'s"
                )));
            }
        }
        if let Some(a) = &p.also {
            let v: Value = serde_json::from_str(a).map_err(|_| at(format!("also_asked_as {a}")))?;
            let list = v
                .as_array()
                .ok_or_else(|| at(format!("also_asked_as {a}")))?;
            let mut seen = HashSet::new();
            for x in list {
                match x.as_str() {
                    Some(s) if !s.is_empty() && seen.insert(s) => {}
                    _ => {
                        return Err(at(format!(
                            "also_asked_as {a}: not distinct non-empty strings"
                        )));
                    }
                }
            }
        }
    }
    for p in &catalog {
        if let Some(a) = &p.also {
            let v: Value = serde_json::from_str(a).map_err(e_json)?;
            for x in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
                if catalog
                    .iter()
                    .any(|q| q.id != p.id && (q.code == x || q.fhir_code.as_deref() == Some(x)))
                {
                    return fail(format!(
                        "{}: also_asked_as {x} is another row's name",
                        p.code
                    ));
                }
            }
        }
    }
    if aliased > 1 {
        return fail("more than one row with alias columns");
    }
    if status_rows > 1 {
        return fail("more than one status row");
    }

    // a union's stored rows (through nested unions) are all identifier rows or none
    let mut members_of: HashMap<i64, Vec<i64>> = HashMap::new();
    for (parent, child) in db
        .prepare("SELECT parent_id, child_id FROM property_member")
        .map_err(e)?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?
    {
        members_of.entry(parent).or_default().push(child);
    }
    let by_id: HashMap<i64, &P> = catalog.iter().map(|p| (p.id, p)).collect();
    for p in catalog.iter().filter(|p| p.shape == "union") {
        let (mut stored, mut todo, mut seen) = (vec![], vec![p.id], HashSet::new());
        while let Some(at) = todo.pop() {
            if !seen.insert(at) {
                continue;
            }
            match members_of.get(&at) {
                Some(m) => todo.extend(m),
                None if at != p.id => stored.push(at),
                None => {}
            }
        }
        let identifiers = stored
            .iter()
            .filter(|m| by_id.get(m).is_some_and(|q| q.shape == "identifier"))
            .count();
        if identifiers > 0 && identifiers < stored.len() {
            return fail(format!(
                "property {}: a union of identifier and other rows",
                p.code
            ));
        }
    }

    // item_use (3.2)
    let uses: Vec<(i64, Option<String>, Option<String>)> = db
        .prepare("SELECT use_id, role, as_property FROM item_use")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut as_props: HashSet<String> = HashSet::new();
    for (id, role, as_property) in &uses {
        if let Some(r) = role
            && !["fsn", "synonym", "display"].contains(&r.as_str())
        {
            return fail(format!("item_use {id}: role {r}"));
        }
        if let Some(a) = as_property {
            if by_code.get(a.as_str()).map(|p| p.shape.as_str()) != Some("item-use") {
                return fail(format!(
                    "item_use {id}: as_property {a} is not an item-use row"
                ));
            }
            if !as_props.insert(a.clone()) {
                return fail(format!("two uses with as_property {a}"));
            }
        }
    }
    for p in catalog.iter().filter(|p| p.shape == "item-use") {
        if !as_props.contains(&p.code) {
            return fail(format!(
                "item-use row {} is named by no item_use.as_property",
                p.code
            ));
        }
    }
    // mapping rows
    let bad: Vec<i64> = db
        .prepare(
            "SELECT DISTINCT property_id FROM mapping WHERE property_id IS NOT NULL AND property_id NOT IN \
             (SELECT id FROM property WHERE shape='mapping')",
        )
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if let Some(b) = bad.first() {
        return fail(format!(
            "mapping.property_id {b} is not a mapping-shape row"
        ));
    }

    // filter (3.3)
    let has_grammar = meta.contains_key("grammar");
    let filters: Vec<FilterCheckRow> = db
        .prepare(
            "SELECT id, code, code_pattern, code_any_case, operators, reads, allowed_values, value_case, \
             value_as_display, where_literal, then_link, value_prefix FROM filter ORDER BY id",
        )
        .map_err(e)?
        .query_map([], |r| {
            Ok(FilterCheckRow {
                id: r.get(0)?,
                code: r.get(1)?,
                pattern: r.get(2)?,
                any_case: r.get(3)?,
                operators: r.get(4)?,
                reads: r.get(5)?,
                allowed: r.get(6)?,
                value_case: r.get(7)?,
                as_display: r.get(8)?,
                where_literal: r.get(9)?,
                then_link: r.get(10)?,
                prefix: r.get(11)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    // (each name's rows so far: operators, value prefix)
    type Taken = Vec<(HashSet<String>, Option<String>)>;
    let mut ops_by_code: HashMap<String, Taken> = HashMap::new();
    for f in &filters {
        let at = |m: String| format!("contract: filter {}: {m}", f.id);
        let pattern_groups = match (&f.code, &f.pattern) {
            (Some(c), None) if !c.is_empty() => 0,
            (None, Some(p)) => {
                let re = Regex::new(&format!("^(?:{p})$"))
                    .map_err(|err| at(format!("code_pattern {p}: {err}")))?;
                re.captures_len() - 1
            }
            _ => return Err(at("not exactly one of code, code_pattern".into())),
        };
        if !matches!(f.any_case, 0 | 1) || !matches!(f.as_display, 0 | 1) {
            return Err(at("a flag that is not 0 or 1".into()));
        }
        if !["any", "exact"].contains(&f.value_case.as_str()) {
            return Err(at(format!("value_case {}", f.value_case)));
        }
        let ops: Vec<String> = serde_json::from_str::<Value>(&f.operators)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .filter(|a| !a.is_empty())
            .ok_or_else(|| at(format!("operators {}", f.operators)))?
            .iter()
            .map(|o| {
                o.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| at(format!("operator {o}")))
            })
            .collect::<Result<_>>()?;
        let set: HashSet<String> = ops.iter().cloned().collect();
        if set.len() != ops.len() || ops.iter().any(|o| !OPERATORS.contains(&o.as_str())) {
            return Err(at(format!("operators {} unknown or repeated", f.operators)));
        }
        if let Some(c) = &f.code {
            // (an internal row may be read, never named)
            if by_code.get(c.as_str()).is_some_and(|p| p.internal == 1) {
                return Err(at(format!("named by the internal property {c}")));
            }
            // two rows of one name have disjoint operators, or value prefixes no value has
            // both of (neither starts with the other; not with `exists`, which takes none)
            let others = ops_by_code.entry(c.clone()).or_default();
            let apart = |ops: &HashSet<String>, prefix: &Option<String>| {
                let shared: Vec<&String> = ops.intersection(&set).collect();
                shared.is_empty()
                    || match (prefix, &f.prefix) {
                        (Some(a), Some(b)) => {
                            !a.starts_with(b.as_str())
                                && !b.starts_with(a.as_str())
                                && !shared.iter().any(|o| *o == "exists")
                        }
                        _ => false,
                    }
            };
            if others.iter().any(|(o, prefix)| !apart(o, prefix)) {
                return Err(at(format!(
                    "two rows named {c} share an operator, and values could be read by both"
                )));
            }
            others.push((set, f.prefix.clone()));
        }
        for r in reads_list(&f.reads).map_err(at)? {
            if r == "{1}" {
                if pattern_groups == 0 {
                    return Err(at("reads {1} without a capture group".into()));
                }
            } else if r == "grammar" {
                if !has_grammar {
                    return Err(at("reads grammar, the file has no meta grammar".into()));
                }
            } else if !READ_WORDS.contains(&r.as_str()) && !by_code.contains_key(r.as_str()) {
                return Err(at(format!("reads {r}, which is no property of the file")));
            }
        }
        if let Some(a) = &f.allowed {
            let v: Value =
                serde_json::from_str(a).map_err(|_| at(format!("allowed_values {a}")))?;
            if v != json!("codes") && !is_str_list(&v) {
                return Err(at(format!("allowed_values {a}")));
            }
        }
        if let Some(t) = &f.then_link
            && by_code.get(t.as_str()).map(|p| p.shape.as_str()) != Some("link")
        {
            return Err(at(format!("then_link {t} is not a link property")));
        }
        if let Some(w) = &f.where_literal {
            let v: Value = serde_json::from_str(w).map_err(|_| at(format!("where_literal {w}")))?;
            for (k, val) in v
                .as_object()
                .ok_or_else(|| at(format!("where_literal {w}")))?
            {
                if by_code.get(k.as_str()).map(|p| p.shape.as_str()) != Some("literal")
                    || !val.is_string()
                {
                    return Err(at(format!("where_literal {k} is not a literal property")));
                }
            }
        }
    }

    // meta of section 4 and 6
    let literals: HashSet<String> = catalog
        .iter()
        .filter(|p| p.shape == "literal")
        .map(|p| p.code.clone())
        .collect();
    if let Some(v) = json("conceptStatus")? {
        check_status_list(&v, "conceptStatus", &literals)?;
    }
    if let Some(v) = json("expansionLimits")? {
        let o = only_members(&v, "expansionLimits", &["maxCodes", "wholeSystem"])?;
        if o.get("maxCodes")
            .is_some_and(|m| m.as_u64().is_none_or(|m| m < 1))
        {
            return fail("expansionLimits.maxCodes is not an integer >= 1");
        }
        if o.get("wholeSystem")
            .is_some_and(|w| w != "list" && w != "refuse")
        {
            return fail("expansionLimits.wholeSystem is not list or refuse");
        }
    }
    let mut uses_stored = false;
    if let Some(v) = json("order")? {
        let o = only_members(
            &v,
            "order",
            &["expansion", "searchTies", "links", "literals"],
        )?;
        for (m, allowed) in [
            ("expansion", &["id", "stored", "code"][..]),
            (
                "searchTies",
                &["id", "stored", "code", "code-number", "display"][..],
            ),
            (
                "links",
                &[
                    "property-id",
                    "property",
                    "group",
                    "stored",
                    "code",
                    "code-number",
                ][..],
            ),
            (
                "literals",
                &["property-id", "property", "group", "stored", "value"][..],
            ),
        ] {
            if let Some(w) = o.get(m) {
                words(w, &format!("order.{m}"), allowed)?;
                if m == "literals"
                    && w.as_array()
                        .is_some_and(|a| a.iter().any(|x| x == "stored"))
                    && !has_column(db, "literal", "seq")?
                {
                    return fail("order.literals names stored but literal has no seq column");
                }
                if matches!(m, "expansion" | "searchTies")
                    && w.as_array()
                        .is_some_and(|a| a.iter().any(|x| x == "stored"))
                {
                    uses_stored = true;
                }
            }
        }
    }
    if uses_stored {
        for name in ["rank", "ids"] {
            let has: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM ix_order WHERE name=?)",
                    [name],
                    |r| r.get(0),
                )
                .map_err(e)?;
            if !has {
                return fail(format!("order uses stored without ix_order {name}"));
            }
        }
    }
    let search = json("search")?;
    if let Some(v) = &search {
        let o = only_members(
            v,
            "search",
            &[
                "names",
                "candidates",
                "codeMatch",
                "codeHits",
                "nameScore",
                "shortlist",
                "supplementsChooseLanguage",
            ],
        )?;
        if let Some(names) = o.get("names") {
            let n = only_members(names, "search.names", &["display", "items"])?;
            if n.get("display").is_some_and(|d| !d.is_string()) {
                return fail("search.names.display is not a language tag");
            }
            if let Some(items) = n.get("items") {
                let i = only_members(
                    items,
                    "search.names.items",
                    &[
                        "active",
                        "designations",
                        "includeUses",
                        "excludeUses",
                        "language",
                    ],
                )?;
                for b in ["active", "designations"] {
                    if i.get(b).is_some_and(|x| !x.is_boolean()) {
                        return fail(format!("search.names.items.{b} is not a boolean"));
                    }
                }
                if i.get("excludeUses").is_some_and(|x| !is_str_list(x)) {
                    return fail("search.names.items.excludeUses is not a list of strings");
                }
                if i.get("includeUses").is_some_and(|x| {
                    !x.as_array()
                        .is_some_and(|a| a.iter().all(|u| u.is_string() || u.is_null()))
                }) {
                    return fail(
                        "search.names.items.includeUses is not a list of strings and null",
                    );
                }
                if i.get("language").is_some_and(|x| !x.is_string()) {
                    return fail("search.names.items.language is not a string");
                }
            }
        }
        if let Some(c) = o.get("candidates") {
            let c = only_members(c, "search.candidates", &["active", "hasLiteral"])?;
            if c.get("active").is_some_and(|x| !x.is_boolean()) {
                return fail("search.candidates.active is not a boolean");
            }
            if let Some(h) = c.get("hasLiteral") {
                let h = only_members(h, "search.candidates.hasLiteral", &["property", "except"])?;
                let p = h
                    .get("property")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !literals.contains(p) {
                    return fail(format!(
                        "search.candidates.hasLiteral.property {p} is not a literal property"
                    ));
                }
                if h.get("except").is_some_and(|x| !is_str_list(x)) {
                    return fail("search.candidates.hasLiteral.except is not a list of strings");
                }
            }
        }
        for (m, allowed) in [
            ("codeMatch", &["text-prefix", "number-prefix"][..]),
            ("codeHits", &["merged", "first"][..]),
            ("nameScore", &["distinct-words", "as-written"][..]),
        ] {
            if let Some(x) = o.get(m)
                && !x.as_str().is_some_and(|s| allowed.contains(&s))
            {
                return fail(format!("search.{m} {x} is not one of {allowed:?}"));
            }
        }
        if o.get("shortlist")
            .is_some_and(|s| s.as_u64().is_none_or(|s| s < 1))
        {
            return fail("search.shortlist is not an integer >= 1");
        }
        if o.get("supplementsChooseLanguage")
            .is_some_and(|x| !x.is_boolean())
        {
            return fail("search.supplementsChooseLanguage is not a boolean");
        }
    }
    // the word index exists iff search does; the counts row iff shortlist
    let words_rows: i64 = db
        .query_row("SELECT count(*) FROM ix_word WHERE word<>''", [], |r| {
            r.get(0)
        })
        .map_err(e)?;
    let counts_rows: i64 = db
        .query_row("SELECT count(*) FROM ix_word WHERE word=''", [], |r| {
            r.get(0)
        })
        .map_err(e)?;
    let ix_keys = meta.keys().any(|k| k.starts_with("ix.ix_word."));
    match &search {
        None if words_rows + counts_rows > 0 || ix_keys => {
            return fail("a word index without meta search");
        }
        Some(s) if !meta.contains_key("ix.ix_word.format") => {
            let _ = s;
            return fail("meta search without a word index (ix.ix_word.format)");
        }
        Some(s) if (counts_rows > 0) != s.get("shortlist").is_some() => {
            return fail("the ix_word counts row exists iff search.shortlist does");
        }
        _ => {}
    }
    if let Some(v) = json("version")? {
        let o = only_members(&v, "version", &["match", "partial", "describe"])?;
        if o.get("match")
            .is_some_and(|m| m != "exact" && m != "prefix")
        {
            return fail("version.match is not exact or prefix");
        }
        if o.get("partial")
            .is_some_and(|p| !p.as_str().is_some_and(|s| !s.is_empty()))
        {
            return fail("version.partial is not a separator string");
        }
        if o.get("describe").is_some_and(|d| d != "release-date") {
            return fail("version.describe is not release-date");
        }
    }
    if let Some(v) = json("grammar")?
        && !v.as_str().is_some_and(|g| GRAMMARS.contains(&g))
    {
        return fail(format!("grammar {v} is not one of {GRAMMARS:?}"));
    }
    if let Some(v) = json("implicitValueSets")? {
        for t in v
            .as_array()
            .ok_or("contract: implicitValueSets is not a list")?
        {
            let o = t
                .as_object()
                .ok_or("contract: an implicitValueSets template is not an object")?;
            if o.contains_key("grammar") {
                if o.len() != 1 || !o["grammar"].is_string() {
                    return fail("an implicitValueSets grammar template has other members");
                }
                if !has_grammar {
                    return fail("an implicitValueSets grammar template without meta grammar");
                }
                continue;
            }
            let o = only_members(
                t,
                "implicitValueSets",
                &[
                    "url",
                    "v",
                    "mustBeCode",
                    "include",
                    "enumerate",
                    "name",
                    "title",
                    "description",
                ],
            )?;
            if !o.get("url").is_some_and(Value::is_string) {
                return fail("an implicitValueSets template without url");
            }
            if let Some(re) = o.get("v") {
                let re = re
                    .as_str()
                    .ok_or("contract: implicitValueSets v is not a string")?;
                Regex::new(re)
                    .map_err(|err| format!("contract: implicitValueSets v {re}: {err}"))?;
            }
            if o.get("mustBeCode").is_some_and(|b| !b.is_boolean()) {
                return fail("implicitValueSets mustBeCode is not a boolean");
            }
            if o.contains_key("include") == o.contains_key("enumerate") {
                return fail(
                    "an implicitValueSets template needs exactly one of include, enumerate",
                );
            }
            for m in ["include", "enumerate"] {
                if o.get(m).is_some_and(|x| !x.is_object()) {
                    return fail(format!("implicitValueSets {m} is not an object"));
                }
            }
            for m in ["name", "title", "description"] {
                let Some(x) = o.get(m) else { continue };
                let text = x
                    .as_str()
                    .ok_or(format!("contract: implicitValueSets {m} is not a string"))?;
                if let Some(p) = placeholders(text).find(|p| !TEMPLATE_PLACEHOLDERS.contains(p)) {
                    return fail(format!(
                        "implicitValueSets {m} {text:?}: placeholder {{{p}}} is not one of {TEMPLATE_PLACEHOLDERS:?}"
                    ));
                }
            }
        }
    }
    if let Some(v) = json("implicitMaps")? {
        let o = only_members(
            &v,
            "implicitMaps",
            &["base", "maps", "used", "forwardOnly", "associations"],
        )?;
        if o.get("base").is_some_and(|b| !b.is_string())
            || o.get("used").is_some_and(|b| !b.is_string())
        {
            return fail("implicitMaps base / used is not a string");
        }
        if o.get("forwardOnly").is_some_and(|b| !b.is_boolean()) {
            return fail("implicitMaps.forwardOnly is not a boolean");
        }
        if let Some(maps) = o.get("maps") {
            let ok = maps.as_array().is_some_and(|a| {
                a.iter().all(|m| {
                    m.as_array()
                        .is_some_and(|p| p.len() == 2 && p.iter().all(Value::is_string))
                })
            });
            if !ok {
                return fail("implicitMaps.maps is not a list of [system, key]");
            }
        }
        if let Some(a) = o.get("associations") {
            for x in a
                .as_array()
                .ok_or("contract: implicitMaps.associations is not a list")?
            {
                let x = only_members(
                    x,
                    "implicitMaps.associations",
                    &["relation", "equivalence", "relationship"],
                )?;
                if x.len() != 3 || x.values().any(|v| !v.is_string()) {
                    return fail(
                        "an implicitMaps association needs relation, equivalence, relationship",
                    );
                }
            }
        }
    }
    if let Some(v) = json("compatibility")? {
        check_compatibility(db, &v, &literals)?;
    }
    // the reader's own parse of every key of the revision (it refuses what it does not
    // implement)
    let reader_meta: HashMap<String, String> = meta
        .iter()
        .filter(|(k, _)| !k.starts_with("provenance."))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    fhirsmith_next::edition::reading::Reading::read(&reader_meta)
        .map_err(|m| format!("contract: the reader refuses the meta: {m}"))?;
    // concept.active by 5.1
    if let Some(k) = status_disagreements(db)?
        && k > 0
    {
        return fail(format!(
            "{k} concepts' active flag disagrees with conceptStatus (5.1)"
        ));
    }
    // ix_set kind 5 sets only for the properties of section 10 (and the members of their unions)
    let mut allowed = set_properties(db)?;
    let members: Vec<(i64, i64)> = db
        .prepare("SELECT parent_id, child_id FROM property_member")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    loop {
        let before = allowed.len();
        for (p, c) in &members {
            if allowed.contains(p) {
                allowed.insert(*c);
            }
        }
        if allowed.len() == before {
            break;
        }
    }
    let with_sets: Vec<i64> = db
        .prepare("SELECT DISTINCT property_id FROM ix_set WHERE kind=5")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if let Some(p) = with_sets.iter().find(|p| !allowed.contains(p)) {
        return fail(format!(
            "ix_set kind 5 sets of property {p}, which no filter, refinement, subsumption, search candidate or status reads"
        ));
    }
    Ok(())
}

/// The placeholders an implicit value set's `name`, `title` and `description` may hold (4.6).
const TEMPLATE_PLACEHOLDERS: &[&str] = &["v", "v_", "display", "version"];

/// The `{...}` placeholders of a template text.
fn placeholders(text: &str) -> impl Iterator<Item = &str> {
    text.split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(p, _)| p))
}

/// `property.presentation` (3.1): `{value?, parts?}`; `value` one of `PRESENTED_VALUES`,
/// `parts` a list of `PRESENTED_PARTS`; `equivalence` and `version` only on a `mapping`-shape
/// row.
const PRESENTED_VALUES: &[&str] = &["code", "string", "display", "coding"];
const PRESENTED_PARTS: &[&str] = &[
    "description",
    "code-display",
    "partCode",
    "equivalence",
    "version",
];

fn check_presentation(raw: &str, shape: &str) -> Result<()> {
    let bad = || format!("presentation {raw}");
    let v: Value = serde_json::from_str(raw).map_err(|_| bad())?;
    let o = v.as_object().ok_or_else(bad)?;
    if o.keys().any(|k| k != "value" && k != "parts") {
        return Err(format!("{}: a member other than value, parts", bad()));
    }
    if let Some(x) = o.get("value")
        && !x.as_str().is_some_and(|s| PRESENTED_VALUES.contains(&s))
    {
        return Err(format!(
            "{}: value is not one of {PRESENTED_VALUES:?}",
            bad()
        ));
    }
    if let Some(parts) = o.get("parts") {
        for part in parts.as_array().ok_or_else(bad)? {
            match part.as_str() {
                Some(p @ ("equivalence" | "version")) if shape != "mapping" => {
                    return Err(format!("{}: part {p} on a {shape} row", bad()));
                }
                Some(s) if PRESENTED_PARTS.contains(&s) => {}
                _ => {
                    return Err(format!(
                        "{}: part {part} is not one of {PRESENTED_PARTS:?}",
                        bad()
                    ));
                }
            }
        }
    }
    Ok(())
}

struct FilterCheckRow {
    id: i64,
    code: Option<String>,
    pattern: Option<String>,
    any_case: i64,
    operators: String,
    reads: String,
    allowed: Option<String>,
    value_case: String,
    as_display: i64,
    where_literal: Option<String>,
    then_link: Option<String>,
    prefix: Option<String>,
}

fn e_json(err: serde_json::Error) -> String {
    err.to_string()
}

pub(super) fn column_names_of_ddl(ddl: &str) -> Vec<String> {
    let body = &ddl[ddl.find('(').unwrap_or(0) + 1..];
    let mut out = Vec::new();
    for part in body.split(['\n', ',']) {
        let t = part.trim();
        let Some(word) = t.split_whitespace().next() else {
            continue;
        };
        if word.starts_with("--")
            || word == "UNIQUE"
            || word.starts_with('(')
            || word.starts_with(')')
        {
            continue;
        }
        let rest = t[word.len()..].trim_start();
        // a column definition: a name then a type
        if rest.starts_with("INTEGER") || rest.starts_with("TEXT") {
            out.push(word.to_owned());
        }
    }
    out
}

/// A message a file names (`compatibility.*MessageId`): `{"id", "params"?}`, the id one of the
/// server's translations, each param `code`, `system` or `version`.
fn check_message_ref(member: &str, x: &Value) -> Result<()> {
    let ok = x.as_object().is_some_and(|o| {
        o.keys().all(|k| k == "id" || k == "params")
            && o.get("id")
                .and_then(Value::as_str)
                .is_some_and(is_message_id)
            && o.get("params").is_none_or(|p| {
                p.as_array().is_some_and(|a| {
                    a.iter().all(|p| {
                        p.as_str()
                            .is_some_and(|p| ["code", "system", "version"].contains(&p))
                    })
                })
            })
    });
    if !ok {
        return fail(format!(
            "compatibility.{member} = {x} is not a message reference"
        ));
    }
    let id = x["id"].as_str().unwrap_or_default();
    if !fhirsmith_next::engine::message_known(id) {
        return fail(format!(
            "compatibility.{member} names the message {id}, which the server's translations do not have"
        ));
    }
    Ok(())
}

/// `compatibility` (section 6): every member known and well-formed.
fn check_compatibility(db: &Connection, v: &Value, literals: &HashSet<String>) -> Result<()> {
    // a message's text where this revision names its id: a file written before it
    if let Some(m) = REMOVED_COMPATIBILITY.iter().find(|m| v.get(**m).is_some()) {
        return fail(format!(
            "compatibility.{m}: a message's text, written before messages were named by id; \
             re-import the file, or upgrade it (tx-import upgrade)"
        ));
    }
    let o = only_members(
        v,
        "compatibility",
        &[
            "statusReadingsIgnored",
            "generalizesLeavesOutFocus",
            "wholeSystemIncludeActiveOnly",
            "isAListsFocusFirst",
            "wholeSystemIncludeEmpty",
            "lookupOmitsTextDefinitions",
            "displayDesignation",
            "designationUse",
            "typedDesignationsInLookup",
            "lookupListsCopyright",
            "lookupNameIsTitle",
            "expansionDeclaresProperties",
            "expansionKeepsRepeatedDesignations",
            "expansionNeverNests",
            "unknownCodeMessageId",
            "filterUnknownCodeMessageId",
            "filterRejectMessageId",
            "missingValueFiltersAs",
            "lookupRankWhenConceptHas",
            "translationDisplayIsSourceDisplay",
        ],
    )?;
    for (k, x) in &o {
        let ok = match k.as_str() {
            "statusReadingsIgnored" => {
                check_status_list(x, "compatibility.statusReadingsIgnored", literals)?;
                true
            }
            "displayDesignation" => x
                .as_str()
                .is_some_and(|s| ["none", "once", "always"].contains(&s)),
            "designationUse" => x.as_str().is_some_and(|s| ["source", "none"].contains(&s)),
            "unknownCodeMessageId" | "filterUnknownCodeMessageId" | "filterRejectMessageId" => {
                check_message_ref(k, x)?;
                true
            }
            "missingValueFiltersAs" => x
                .as_object()
                .is_some_and(|m| m.iter().all(|(p, v)| literals.contains(p) && v.is_string())),
            "lookupRankWhenConceptHas" => x.as_array().is_some_and(|a| {
                a.iter().all(|r| {
                    r.as_object().is_some_and(|r| {
                        r.len() == 3
                            && r.get("property").and_then(Value::as_str).is_some()
                            && r.get("when").and_then(Value::as_str).is_some()
                            && r.get("rank").and_then(Value::as_u64).is_some()
                    })
                })
            }),
            _ => x.is_boolean(),
        };
        if !ok {
            return fail(format!("compatibility.{k} = {x} is malformed"));
        }
    }
    if o.get("lookupListsCopyright") == Some(&Value::Bool(true)) {
        let has: bool = db
            .query_row(
                "SELECT json_extract(resource, '$.copyright') IS NOT NULL FROM code_system WHERE served=1",
                [],
                |r| r.get(0),
            )
            .map_err(e)?;
        if !has {
            return fail(
                "compatibility.lookupListsCopyright without code_system.resource.copyright",
            );
        }
    }
    Ok(())
}
