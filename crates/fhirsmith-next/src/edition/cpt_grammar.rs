//! meta `grammar` = `cpt` (FHIRsmith's `tx/sqlite-v2/cpt.js`, "Using CPT with HL7 Standards"
//! https://terminology.hl7.org/CPT.html):
//!
//! Expressions: a 5-character CPT code followed by `:`-separated codes, each a modifier or
//! another 5-character CPT code (`23040:52:LT`, `45378:43200:51`). Each modifier is validated
//! against the preceding 5-character code. Display is the parts' displays joined by ` | `;
//! inactive when any part is inactive; kind is `expression`.
//!
//! Filters:
//! - `kind` (`=`, `in`, `not-in`): stored kinds plus `expression` (matches no stored concept;
//!   open when admitted by the filter)
//! - `mod-cat-I-and-III`, `mod-cat-II`, `mod-aps`, `mod-hou` (`= true` / `= false`)
//! - `code in` comma-separated ranges (`20100-69990, 92920`, alphabetical over codes of equal length)
//! - `modified = true` (expressions only, open) / `false` (all stored concepts, closed)

use super::{Edition, Id, Result, Set, err, sql_array};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) const CODE_KINDS: &[&str] = &["cat-I", "cat-II", "cat-III", "pla", "amaaa"];
pub(crate) const MODIFIER_FLAGS: &[&str] =
    &["mod-cat-I-and-III", "mod-cat-II", "mod-aps", "mod-hou"];

const MODIFIER_63_CODES: &[&str] = &[
    "92920", "92928", "92953", "92960", "92986", "92987", "92990", "92997", "92998", "93312",
    "93313", "93314", "93315", "93316", "93317", "93318", "93452", "93505", "93563", "93564",
    "93568", "93569", "93573", "93574", "93575", "93580", "93581", "93582", "93590", "93591",
    "93592", "93593", "93594", "93595", "93596", "93597", "93598", "93615", "93616",
];

const MODIFIER_92_CODES: &[&str] = &["86701", "86702", "86703", "87389"];

const EXCLUSIVE: &[&[&str]] = &[
    &["25", "57", "59"],
    &["52", "53", "73", "74"],
    &["76", "77", "78", "79"],
    &["93", "95"],
];

/// Whether `code` is written as an expression of the CPT grammar.
pub(crate) fn is_expression(code: &str) -> bool {
    code.contains(':')
}

/// Whether a single filter admits CPT expressions (mirrors `admitsExpressions` in
/// `tx/sqlite-v2/cpt.js`).
pub(crate) fn admits_expressions(f: &Value) -> bool {
    let prop = f["property"].as_str().unwrap_or("");
    let op = f["op"].as_str().unwrap_or("");
    let value = f["value"].as_str().unwrap_or("");
    if prop == "modified" && op == "=" {
        return value == "true";
    }
    if prop == "kind" {
        let has_expr = || {
            value
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .any(|v| v == "expression")
        };
        return match op {
            "=" => value == "expression",
            "in" => has_expr(),
            "not-in" => !has_expr(),
            _ => false,
        };
    }
    false
}

/// Whether a valid expression passes `filters` (all filters admit expressions; empty filter
/// list = whole code system, which also admits expressions).
pub(crate) fn expression_passes(filters: &[Value]) -> bool {
    filters.iter().all(admits_expressions)
}

/// Whether `f` is a `modified = ...` filter.
pub(super) fn is_modified_filter(f: &Value) -> bool {
    f["property"] == "modified" && f["op"] == "="
}

/// Parse one item of `code in`: either a single code or `<from>-<to>` of equal length with
/// `from <= to` (alphabetical).
pub(super) fn parse_code_range(item: &str) -> Option<(&str, &str)> {
    let mut parts = item.split('-').map(str::trim);
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    match parts.next() {
        None => Some((first, first)),
        Some(second) => {
            if second.is_empty() || parts.next().is_some() {
                return None;
            }
            if first.len() != second.len() || first > second {
                return None;
            }
            Some((first, second))
        }
    }
}

pub(super) fn valid_code_range(item: &str) -> bool {
    parse_code_range(item).is_some()
}

struct PartAtom {
    code: String,
    display: String,
    active: bool,
    kind: Option<String>,
    flags: HashSet<String>,
}

impl PartAtom {
    fn is_code(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|k| CODE_KINDS.contains(&k))
    }
}

impl Edition {
    /// The expressions among `codes` and the other codes, where the edition has the grammar
    /// and `codes` has an expression.
    pub(super) fn split_cpt_expressions(
        &self,
        codes: &[String],
    ) -> Option<(Vec<String>, Vec<String>)> {
        if !self.config.cpt_grammar || !codes.iter().any(|c| is_expression(c)) {
            return None;
        }
        Some(codes.iter().cloned().partition(|c| is_expression(c)))
    }

    /// Evaluate one `code in` range item against `concept`.
    pub(super) fn cpt_code_range(&self, item: &str) -> Result<Option<Set>> {
        let Some((from, to)) = parse_code_range(item) else {
            return Ok(None);
        };
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT id FROM concept WHERE cs_id={cs} AND code >= ?1 AND code <= ?2 AND length(code) = ?3 ORDER BY id",
            ))
            .map_err(err)?;
        let len = from.len() as i64;
        let ids: Vec<Id> = stmt
            .query_map(rusqlite::params![from, to, len], |r| r.get::<_, Id>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        Ok(Some(Set::from_sorted_iter(ids)))
    }

    /// Resolve and validate one CPT expression, returning its JSON fact on success or the
    /// diagnostic reason on failure. Stops early on empty or unknown parts so huge invalid
    /// expressions fail in milliseconds.
    fn eval_cpt_expression(&self, code: &str) -> Result<std::result::Result<Value, String>> {
        let parts: Vec<&str> = code.split(':').collect();
        if parts.iter().any(|p| p.is_empty()) {
            return Ok(Err(format!(
                "The expression {code} has an empty part: codes are separated by a single ':'"
            )));
        }

        // Probe concept rows in order (chunked) so an early unknown part fails fast without
        // querying thousands of trailing tokens.
        let mut atoms: HashMap<String, (Id, String, bool)> = HashMap::new();
        let mut q_concept = self
            .db
            .prepare_cached(self.sql(
                "SELECT id, code, display, active FROM concept WHERE cs_id={cs} AND code IN rarray(?)",
            ))
            .map_err(err)?;
        for chunk in parts.chunks(256) {
            self.check_control()?;
            let mut missing_in_chunk: Vec<String> = Vec::new();
            let mut seen_chunk: HashSet<&str> = HashSet::new();
            for &p in chunk {
                if !atoms.contains_key(p) && seen_chunk.insert(p) {
                    missing_in_chunk.push(p.to_owned());
                }
            }
            if !missing_in_chunk.is_empty() {
                let ids_arr = sql_array(missing_in_chunk);
                let mut rows = q_concept.query([&ids_arr]).map_err(err)?;
                while let Some(r) = rows.next().map_err(err)? {
                    let id: Id = r.get(0).map_err(err)?;
                    let c: String = r.get(1).map_err(err)?;
                    let display: String = r.get::<_, Option<String>>(2).map_err(err)?.unwrap_or_default();
                    let active: bool = r.get(3).map_err(err)?;
                    atoms.insert(c, (id, display, active));
                }
            }
            // Check immediately for any unknown part in this chunk in original order.
            for &p in chunk {
                if !atoms.contains_key(p) {
                    let idx = parts.iter().position(|&x| x == p).unwrap_or(0);
                    let msg = if idx == 0 {
                        format!("Base CPT Code '{p}' not found")
                    } else if p.len() == 2 {
                        format!("Modifier CPT code '{p}' not found")
                    } else {
                        format!("CPT code '{p}' not found")
                    };
                    return Ok(Err(msg));
                }
            }
        }

        // Load `kind` and `mod-*` literals for all distinct concept IDs in this expression.
        let id_list: Vec<Id> = atoms.values().map(|(id, _, _)| *id).collect();
        let mut kind_by_id: HashMap<Id, String> = HashMap::new();
        let mut flags_by_id: HashMap<Id, HashSet<String>> = HashMap::new();
        let mut q_lit = self
            .db
            .prepare_cached(
                "SELECT l.subject_id, p.code, CAST(l.value AS TEXT) FROM literal l \
                 JOIN property p ON p.id=l.property_id \
                 WHERE l.subject_id IN rarray(?) AND l.active=1 \
                   AND p.code IN ('kind','mod-cat-I-and-III','mod-cat-II','mod-aps','mod-hou')",
            )
            .map_err(err)?;
        for chunk in id_list.chunks(512) {
            self.check_control()?;
            let arr = sql_array(chunk.iter().copied());
            let mut rows = q_lit.query([&arr]).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let sid: Id = r.get(0).map_err(err)?;
                let prop: String = r.get(1).map_err(err)?;
                let val: String = r.get(2).map_err(err)?;
                if prop == "kind" {
                    kind_by_id.entry(sid).or_insert(val);
                } else if MODIFIER_FLAGS.contains(&prop.as_str())
                    && (val == "1"
                        || val.eq_ignore_ascii_case("true")
                        || val.parse::<f64>().is_ok_and(|n| n == 1.0))
                {
                    flags_by_id.entry(sid).or_default().insert(prop);
                }
            }
        }

        let resolved: Vec<PartAtom> = parts
            .iter()
            .map(|&p| {
                let (id, display, active) = &atoms[p];
                PartAtom {
                    code: p.to_owned(),
                    display: display.clone(),
                    active: *active,
                    kind: kind_by_id.get(id).cloned(),
                    flags: flags_by_id.get(id).cloned().unwrap_or_default(),
                }
            })
            .collect();

        Ok(build_expression(code, &resolved))
    }

    /// The valid expressions among `codes`, as facts.
    pub(super) fn cpt_expression_facts(&self, codes: &[String]) -> Result<HashMap<String, Value>> {
        let mut facts = HashMap::new();
        for code in codes.iter().filter(|c| is_expression(c)) {
            if let Ok(fact) = self.eval_cpt_expression(code)? {
                facts.insert(code.clone(), fact);
            }
        }
        if !facts.is_empty() {
            self.note_content();
        }
        Ok(facts)
    }

    pub(crate) fn cpt_reason(&self, code: &str) -> Result<Option<String>> {
        if !is_expression(code) {
            return Ok(None);
        }
        Ok(self.eval_cpt_expression(code)?.err())
    }
}

fn check_expression(parts: &[PartAtom]) -> Vec<String> {
    let mut errors = Vec::new();
    if !parts[0].is_code() {
        return vec![format!(
            "The modifier {} cannot start an expression: an expression starts with a 5-character CPT code",
            parts[0].code
        )];
    }
    let mut current = &parts[0];
    let mut modifiers: Vec<&PartAtom> = Vec::new();
    let check_exclusive = |modifiers: &[&PartAtom], errors: &mut Vec<String>| {
        for group in EXCLUSIVE {
            let used: Vec<&str> = modifiers
                .iter()
                .filter(|m| group.contains(&m.code.as_str()))
                .map(|m| m.code.as_str())
                .collect();
            if used.len() > 1 {
                errors.push(format!(
                    "There can only be one modifier in the set {} but found {}",
                    group.join(", "),
                    used.join(", ")
                ));
            }
        }
    };
    for part in &parts[1..] {
        if part.is_code() {
            check_exclusive(&modifiers, &mut errors);
            current = part;
            modifiers.clear();
            continue;
        }
        modifiers.push(part);
        let cur_kind = current.kind.as_deref().unwrap_or("");
        let cur_code = current.code.as_str();
        let m_code = part.code.as_str();
        if part.flags.contains("mod-cat-II") && cur_kind != "cat-II" {
            errors.push(format!(
                "The modifier {m_code} is a Category II modifier that can only be used with Category II codes"
            ));
        }
        if part.flags.contains("mod-aps") && !("00100"..="01999").contains(&cur_code) {
            errors.push(format!(
                "The modifier {m_code} is a physical status modifier that can only be used with codes in the range 00100 - 01999"
            ));
        }
        if matches!(m_code, "50" | "51") && cur_kind == "cat-II" {
            errors.push(format!(
                "The modifier {m_code} cannot be used with Category II codes"
            ));
        }
        if m_code == "63"
            && !("20100"..="69990").contains(&cur_code)
            && !MODIFIER_63_CODES.contains(&cur_code)
        {
            errors.push(format!(
                "The modifier 63 cannot be used with the code {cur_code}"
            ));
        }
        if m_code == "92" && !MODIFIER_92_CODES.contains(&cur_code) {
            errors.push(format!(
                "The modifier 92 cannot be used with the code {cur_code}"
            ));
        }
    }
    check_exclusive(&modifiers, &mut errors);
    errors
}

fn build_expression(code: &str, parts: &[PartAtom]) -> std::result::Result<Value, String> {
    let errors = check_expression(parts);
    if !errors.is_empty() {
        return Err(errors.join(", "));
    }
    let inactive = parts.iter().any(|p| !p.active);
    let display = parts
        .iter()
        .map(|p| p.display.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    let mut properties = Vec::with_capacity(2 + parts.len() * 2);
    properties.push(json!({"code": "kind", "valueCode": "expression"}));
    if inactive {
        properties.push(json!({"code": "inactive", "valueBoolean": true}));
    }
    for p in parts {
        let name = if p.is_code() { "code" } else { "modifier" };
        properties.push(json!({"code": name, "valueCode": p.code}));
        properties.push(json!({"code": format!("{name}-display"), "valueString": p.display}));
    }
    let mut desig = json!({
        "language": "en",
        "use": {
            "system": "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
            "code": "preferredForLanguage",
            "display": "Preferred For Language"
        },
        "value": display
    });
    if inactive {
        desig["status"] = json!("inactive");
    }
    let designation = vec![desig];
    Ok(json!({
        "code": code,
        "display": display,
        "inactive": inactive,
        "designation": designation,
        "property": properties
    }))
}
