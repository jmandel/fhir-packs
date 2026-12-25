//! The `filter` table (docs/format-round4-spec.md 3.3, 5.5): every filter a code system
//! understands, what it reads and which values it accepts. A filter that matches no row is
//! not understood.
use super::Result;
use super::format1::{Catalog, FILTER_OPS, Shape, VCL_OF};
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;

/// What a filter row reads (`filter.reads`, 5.5.3).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Reads {
    /// a property of the catalog, by code
    Property(String),
    /// the concept named by the value (hierarchy operators by the subsumption property)
    Concept,
    /// `true`: inactive concepts; `false`: active ones
    Inactive,
    /// `concept.display`
    Display,
    /// the active designations whose use has role `fsn` or `synonym`, in the search language
    Designations,
    /// defined by the file's grammar
    Grammar,
    /// the property whose code is the name's first capture group (`{1}`)
    Capture,
}

/// The values a row accepts (`filter.allowed_values`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Allowed {
    Any,
    List(Vec<String>),
    /// codes of the file
    Codes,
}

/// One `filter` row.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct FilterRow {
    pub code: Option<String>,
    #[serde(with = "pattern_text")]
    pub pattern: Option<Regex>,
    pub code_any_case: bool,
    pub operators: Vec<String>,
    pub reads: Vec<Reads>,
    pub allowed: Allowed,
    pub value_prefix: Option<String>,
    /// filter values match stored literal values exactly (else ignoring case)
    pub value_exact: bool,
    pub value_as_display: bool,
    /// literal values that must also hold (property code, value)
    pub where_literal: Vec<(String, String)>,
    /// the result is the targets of this link property's links from what was read
    pub then_link: Option<String>,
}

mod pattern_text {
    use super::Regex;
    use serde::{Deserialize, Serialize};
    pub fn serialize<S: serde::Serializer>(v: &Option<Regex>, s: S) -> Result<S::Ok, S::Error> {
        v.as_ref().map(Regex::as_str).serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Regex>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|s| Regex::new(&s))
            .transpose()
            .map_err(serde::de::Error::custom)
    }
}

impl FilterRow {
    /// Whether the row names filter `name` (5.5.1), and the captured text of a pattern row.
    pub fn names<'a>(&self, name: &'a str) -> Option<Option<&'a str>> {
        if let Some(code) = &self.code {
            let same = if self.code_any_case {
                code.eq_ignore_ascii_case(name)
            } else {
                code == name
            };
            return same.then_some(None);
        }
        let caps = self.pattern.as_ref()?.captures(name)?;
        let whole = caps.get(0)?;
        (whole.start() == 0 && whole.end() == name.len()).then(|| caps.get(1).map(|m| m.as_str()))
    }
    /// The values of a filter, per 5.5.2, with `value_prefix` removed; None: not understood.
    pub fn values<'a>(
        &self,
        op: &str,
        value: &'a str,
        is_code: impl Fn(&str) -> bool,
    ) -> Option<Vec<&'a str>> {
        if op == "exists" && !matches!(value, "true" | "false") {
            return None;
        }
        self.accepts(op, split_values(op, value), is_code)
    }
    /// The values the row accepts (`allowed_values`), with `value_prefix` removed; None: one
    /// is not understood.
    fn accepts<'a>(
        &self,
        op: &str,
        values: Vec<&'a str>,
        is_code: impl Fn(&str) -> bool,
    ) -> Option<Vec<&'a str>> {
        if values.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(values.len());
        for v in values {
            let ok = match &self.allowed {
                Allowed::Any => true,
                Allowed::List(list) => list.iter().any(|a| a == v),
                Allowed::Codes => is_code(v),
            };
            if !ok {
                return None;
            }
            match &self.value_prefix {
                Some(prefix) if op != "exists" => out.push(v.strip_prefix(prefix.as_str())?),
                _ => out.push(v),
            }
        }
        Some(out)
    }
}

/// A filter's values as written (5.5.2): `in` / `not-in` a comma-separated list, items
/// trimmed, empty ones dropped; any other operator the one value, if not empty.
fn split_values<'a>(op: &str, value: &'a str) -> Vec<&'a str> {
    if matches!(op, "in" | "not-in") {
        value
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect()
    } else if value.is_empty() {
        vec![]
    } else {
        vec![value]
    }
}

/// The values of a filter one row reads (`FilterRows::route`).
pub(crate) struct Routed<'a, 'n, 'v> {
    pub row: &'a FilterRow,
    /// a pattern row's capture
    pub capture: Option<&'n str>,
    /// the values, `value_prefix` removed
    pub values: Vec<&'v str>,
    /// the values as written, joined by commas (for the row's messages)
    pub text: String,
}

/// The rows of the `filter` table, in id order.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct FilterRows(pub Vec<FilterRow>);

impl FilterRows {
    pub(super) fn load(
        db: &Connection,
        catalog: &Catalog,
        grammar: bool,
        path: &std::path::Path,
    ) -> Result<Self> {
        let at =
            |m: String| super::EditionError::Storage(format!("{}: filter {m}", path.display()));
        let mut stmt = db
            .prepare("SELECT id,code,code_pattern,code_any_case,description,operators,reads,allowed_values,value_prefix,value_case,value_as_display,where_literal,then_link FROM filter ORDER BY id")
            .map_err(|e| at(format!("table ({e})")))?;
        type Raw = (
            i64,
            Option<String>,
            Option<String>,
            bool,
            Option<String>,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            bool,
            Option<String>,
            Option<String>,
        );
        let raw: Vec<Raw> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            })
            .map_err(|e| at(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| at(e.to_string()))?;
        let mut rows: Vec<FilterRow> = Vec::with_capacity(raw.len());
        let mut ids = Vec::with_capacity(raw.len());
        for (
            id,
            code,
            pattern,
            any_case,
            _description,
            ops,
            reads,
            allowed,
            prefix,
            case,
            as_display,
            where_,
            then,
        ) in raw
        {
            let at = |m: String| at(format!("{id}: {m}"));
            if code.is_some() == pattern.is_some() {
                return Err(at("needs exactly one of code and code_pattern".into()));
            }
            if let Some(c) = &code
                && catalog.get(c).is_some_and(|p| p.internal)
            {
                return Err(at(format!("named by the internal property {c}")));
            }
            let pattern = pattern
                .map(|p| Regex::new(&p).map_err(|e| at(format!("code_pattern {p}: {e}"))))
                .transpose()?;
            let operators: Vec<String> = serde_json::from_str(&ops)
                .ok()
                .filter(|o: &Vec<String>| {
                    !o.is_empty() && o.iter().all(|x| FILTER_OPS.contains(&x.as_str()))
                })
                .ok_or_else(|| at(format!("operators {ops}")))?;
            let reads_v: Value =
                serde_json::from_str(&reads).map_err(|_| at(format!("reads {reads}")))?;
            let words: Vec<String> = match reads_v {
                Value::String(s) => vec![s],
                Value::Array(a) if !a.is_empty() => a
                    .into_iter()
                    .map(|w| w.as_str().map(str::to_owned))
                    .collect::<Option<_>>()
                    .ok_or_else(|| at(format!("reads {reads}")))?,
                _ => return Err(at(format!("reads {reads}"))),
            };
            let mut reads = Vec::with_capacity(words.len());
            for w in words {
                reads.push(match w.as_str() {
                    "concept" => Reads::Concept,
                    "inactive" => Reads::Inactive,
                    "display" => Reads::Display,
                    "designations" => Reads::Designations,
                    "grammar" if grammar => Reads::Grammar,
                    "{1}" if pattern.as_ref().is_some_and(|p| p.captures_len() > 1) => {
                        Reads::Capture
                    }
                    // (an internal row may be read: it is never a filter's name, reported or
                    // declared)
                    p => match catalog.get(p) {
                        Some(_) => Reads::Property(p.to_owned()),
                        None => return Err(at(format!("reads {w}: nothing this file has"))),
                    },
                });
            }
            let allowed = match allowed.map(|a| serde_json::from_str::<Value>(&a)) {
                None => Allowed::Any,
                Some(Ok(Value::String(s))) if s == "codes" => Allowed::Codes,
                Some(Ok(v @ Value::Array(_))) => Allowed::List(
                    serde_json::from_value(v.clone())
                        .map_err(|_| at(format!("allowed_values {v}")))?,
                ),
                Some(_) => return Err(at("allowed_values".into())),
            };
            let value_exact = match case.as_str() {
                "any" => false,
                "exact" => true,
                other => return Err(at(format!("value_case {other}"))),
            };
            let where_literal: Vec<(String, String)> = match where_ {
                None => vec![],
                Some(w) => {
                    let m: std::collections::BTreeMap<String, String> =
                        serde_json::from_str(&w).map_err(|_| at(format!("where_literal {w}")))?;
                    for p in m.keys() {
                        if !catalog.get(p).is_some_and(|r| r.shape == Shape::Literal) {
                            return Err(at(format!("where_literal names {p}, not a literal")));
                        }
                    }
                    m.into_iter().collect()
                }
            };
            if let Some(t) = &then
                && !catalog
                    .get(t)
                    .is_some_and(|r| matches!(r.shape, Shape::Link | Shape::Both))
            {
                return Err(at(format!("then_link {t}: not a link property")));
            }
            ids.push(id);
            rows.push(FilterRow {
                code,
                pattern,
                code_any_case: any_case,
                operators,
                reads,
                allowed,
                value_prefix: prefix,
                value_exact,
                value_as_display: as_display,
                where_literal,
                then_link: then,
            });
        }
        // two rows of one name have disjoint operators, or value prefixes no value has both
        // of (neither starts with the other; not with `exists`, which takes no prefix): a value
        // is read by one row
        for (j, b) in rows.iter().enumerate() {
            for (i, a) in rows[..j].iter().enumerate() {
                let same_code = match (&a.code, &b.code) {
                    (Some(ac), Some(bc)) => {
                        if a.code_any_case || b.code_any_case {
                            ac.eq_ignore_ascii_case(bc)
                        } else {
                            ac == bc
                        }
                    }
                    _ => false,
                };
                if !same_code {
                    continue;
                }
                let shared: Vec<&String> = a
                    .operators
                    .iter()
                    .filter(|o| b.operators.contains(o))
                    .collect();
                if shared.is_empty() {
                    continue;
                }
                let apart = match (&a.value_prefix, &b.value_prefix) {
                    (Some(x), Some(y)) => {
                        !x.starts_with(y.as_str())
                            && !y.starts_with(x.as_str())
                            && !shared.iter().any(|o| *o == "exists")
                    }
                    _ => false,
                };
                if !apart {
                    return Err(at(format!(
                        "{}: shares an operator with filter {} of the same code, and values could be read by both",
                        ids[j], ids[i]
                    )));
                }
            }
        }
        Ok(Self(rows))
    }
    /// The rows that understand filter `name op` (5.5.1), each with a pattern row's capture:
    /// none, one, or several rows of one name told apart by `value_prefix`. The VCL operator
    /// `of` is never a filter's (`find_vcl`).
    pub fn find_all<'a, 'n>(
        &'a self,
        name: &'n str,
        op: &str,
    ) -> Vec<(&'a FilterRow, Option<&'n str>)> {
        if op == VCL_OF {
            return vec![];
        }
        let takes = |r: &FilterRow| r.operators.iter().any(|o| o == op);
        let Some((first, capture)) = self
            .0
            .iter()
            .find_map(|r| r.names(name).filter(|_| takes(r)).map(|c| (r, c)))
        else {
            return vec![];
        };
        match &first.code {
            // (rows of one code that share an operator: told apart by value_prefix, `load`)
            Some(code) => self
                .0
                .iter()
                .filter(|r| r.code.as_ref() == Some(code) && takes(r))
                .map(|r| (r, None))
                .collect(),
            None => vec![(first, capture)],
        }
    }
    /// The first row that understands filter `name op` (`find_all`), and a pattern row's
    /// capture.
    pub fn find<'a, 'n>(
        &'a self,
        name: &'n str,
        op: &str,
    ) -> Option<(&'a FilterRow, Option<&'n str>)> {
        self.find_all(name, op).into_iter().next()
    }
    /// The values of filter `name op value` by the row that reads each (5.5.2): one row, all
    /// of them; rows told apart by `value_prefix`, each value by the row whose prefix it has.
    /// None: no row understands the filter, or a value is not understood (by its row, or
    /// with none of the rows' prefixes).
    pub fn route<'a, 'n, 'v>(
        &'a self,
        name: &'n str,
        op: &str,
        value: &'v str,
        is_code: impl Fn(&str) -> bool,
    ) -> Option<Vec<Routed<'a, 'n, 'v>>> {
        let rows = self.find_all(name, op);
        if let [(row, capture)] = rows.as_slice() {
            let values = row.values(op, value, is_code)?;
            return Some(vec![Routed {
                row,
                capture: *capture,
                values,
                text: value.to_owned(),
            }]);
        }
        let mut by_row: Vec<(usize, Vec<&'v str>)> = vec![];
        for v in split_values(op, value) {
            let at = rows.iter().position(|(r, _)| {
                r.value_prefix
                    .as_deref()
                    .is_some_and(|prefix| v.starts_with(prefix))
            })?;
            match by_row.iter_mut().find(|(i, _)| *i == at) {
                Some((_, vs)) => vs.push(v),
                None => by_row.push((at, vec![v])),
            }
        }
        if by_row.is_empty() {
            return None;
        }
        by_row
            .into_iter()
            .map(|(at, written)| {
                let (row, capture) = rows[at];
                Some(Routed {
                    row,
                    capture,
                    text: written.join(","),
                    values: row.accepts(op, written, &is_code)?,
                })
            })
            .collect()
    }
    /// The row that offers VCL `of` and set-valued `in` on `name` (5.5.5): one whose
    /// operators contain `in` or `of`, and a pattern row's capture.
    pub fn find_vcl<'a, 'n>(&'a self, name: &'n str) -> Option<(&'a FilterRow, Option<&'n str>)> {
        self.0.iter().find_map(|r| {
            let capture = r.names(name)?;
            r.operators
                .iter()
                .any(|o| o == "in" || o == VCL_OF)
                .then_some((r, capture))
        })
    }
    /// Whether some row names filter `name` with a filter operator (not `of` alone).
    pub fn names(&self, name: &str) -> bool {
        self.0
            .iter()
            .any(|r| r.names(name).is_some() && r.operators.iter().any(|o| o != VCL_OF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_filter_overlap_is_refused() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE filter(id INTEGER PRIMARY KEY, code TEXT, code_pattern TEXT,
               code_any_case INTEGER NOT NULL DEFAULT 0, description TEXT, operators TEXT NOT NULL,
               reads TEXT NOT NULL, allowed_values TEXT, value_prefix TEXT,
               value_case TEXT NOT NULL DEFAULT 'any', value_as_display INTEGER NOT NULL DEFAULT 0,
               where_literal TEXT, then_link TEXT);
             INSERT INTO filter(id,code,code_any_case,operators,reads)
               VALUES (1,'TTY',1,'[\"=\"]','\"concept\"'),
                      (2,'tty',0,'[\"=\"]','\"concept\"');",
        )
        .unwrap();
        let err = FilterRows::load(
            &db,
            &Catalog::default(),
            false,
            std::path::Path::new("x.db"),
        )
        .unwrap_err();
        assert!(err.contains("shares an operator"), "{err}");
    }
}
