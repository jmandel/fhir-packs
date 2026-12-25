//! Shared SQLite value conversion, sorting, property catalog, and concept numbering helpers
//! used across the terminology importers.

use crate::writer::{PropertySpec, Result};
use rusqlite::types::{Value as SqlValue, ValueRef};
use serde_json::{Value, json};
use std::cmp::Ordering;

/// Convert a SQLite cell value to `Option<String>`, rejecting unexpected `BLOB` values with an
/// explicit error instead of silently coercing arbitrary bytes.
pub fn sql_to_opt_string(v: ValueRef<'_>) -> Result<Option<String>> {
    match v {
        ValueRef::Null => Ok(None),
        ValueRef::Integer(i) => Ok(Some(i.to_string())),
        ValueRef::Real(f) => Ok(Some(f.to_string())),
        ValueRef::Text(b) => Ok(Some(String::from_utf8_lossy(b).into_owned())),
        ValueRef::Blob(b) => Err(format!(
            "unexpected SQLite BLOB ({} bytes) where text/scalar value was expected",
            b.len()
        )),
    }
}

/// Convert a required non-null, non-empty SQLite column (such as `Code`) to `String`, returning
/// an explicit error on `NULL`, empty string, or `BLOB` instead of coercing to `""`.
pub fn sql_to_required_string(v: ValueRef<'_>, column: &str) -> Result<String> {
    match sql_to_opt_string(v)? {
        Some(s) if !s.is_empty() => Ok(s),
        _ => Err(format!("missing required `{column}` value (NULL or empty)")),
    }
}

/// Truthy string matching Python `if value:` (treats `NULL`, `0`, `0.0`, and `""` as `None`),
/// returning an explicit error on unexpected `BLOB`.
pub fn sql_to_truthy_string(v: ValueRef<'_>) -> Result<Option<String>> {
    match v {
        ValueRef::Null | ValueRef::Integer(0) | ValueRef::Real(0.0) | ValueRef::Text([]) => {
            Ok(None)
        }
        other => sql_to_opt_string(other),
    }
}

/// Convert a SQLite scalar cell value to a `serde_json::Value`, rejecting unexpected `BLOB`.
pub fn sql_to_json(v: ValueRef<'_>) -> Result<Value> {
    match v {
        ValueRef::Null => Ok(Value::Null),
        ValueRef::Integer(i) => Ok(json!(i)),
        ValueRef::Real(f) => Ok(json!(f)),
        ValueRef::Text(b) => Ok(json!(String::from_utf8_lossy(b))),
        ValueRef::Blob(b) => Err(format!(
            "unexpected SQLite BLOB ({} bytes) where JSON scalar was expected",
            b.len()
        )),
    }
}

/// Deterministic ordering for `rusqlite::types::Value` used when sorting literal/identifier rows
/// (integers before text, ascending within each type).
pub fn cmp_sql_value(a: &SqlValue, b: &SqlValue) -> Ordering {
    match (a, b) {
        (SqlValue::Integer(x), SqlValue::Integer(y)) => x.cmp(y),
        (SqlValue::Integer(_), _) => Ordering::Less,
        (_, SqlValue::Integer(_)) => Ordering::Greater,
        (SqlValue::Text(x), SqlValue::Text(y)) => x.cmp(y),
        _ => Ordering::Equal,
    }
}

/// Append a `PropertySpec` to a property catalog vec, assigning its 1-based `id`, and return it.
pub fn push_property(properties: &mut Vec<PropertySpec>, mut spec: PropertySpec) -> i64 {
    spec.id = (properties.len() + 1) as i64;
    let id = spec.id;
    properties.push(spec);
    id
}

pub fn is_all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Deterministic code comparison matching `numbering.js` `compareCodes` (shorter all-digit codes
/// sort numerically before longer ones, otherwise lexicographical).
pub fn compare_codes(a: &str, b: &str) -> Ordering {
    if a.len() != b.len() && is_all_digits(a) && is_all_digits(b) {
        return a.len().cmp(&b.len());
    }
    a.cmp(b)
}

/// Dense active-first topological concept numbering matching `sqlite-v2/numbering.js`.
///
/// `parent_edges` contains `(child, parent)` provisional indices (`0..n`).
/// `cmp` provides the deterministic tie-breaker between two provisional indices.
///
/// Returns `(order, id_of, active_count)`:
/// - `order[k]` = provisional index assigned `concept.id = k + 1`
/// - `id_of[i]` = 1-based `concept.id` (`1..=n`) of provisional index `i`
pub fn number_concepts<F>(
    n: usize,
    active: &[bool],
    parent_edges: &[(u32, u32)],
    cmp: F,
) -> (Vec<u32>, Vec<u32>, usize)
where
    F: Fn(u32, u32) -> Ordering,
{
    let cmp_ref = |&a: &u32, &b: &u32| cmp(a, b);

    if parent_edges.is_empty() {
        let mut order: Vec<u32> = (0..n as u32).filter(|&i| active[i as usize]).collect();
        order.sort_by(cmp_ref);
        let active_count = order.len();
        let mut inactive: Vec<u32> = (0..n as u32).filter(|&i| !active[i as usize]).collect();
        inactive.sort_by(cmp_ref);
        order.extend(inactive);

        let mut id_of = vec![0u32; n];
        for (k, &i) in order.iter().enumerate() {
            id_of[i as usize] = (k + 1) as u32;
        }
        return (order, id_of, active_count);
    }

    // Active-to-active edges, no self-loops, deduplicated by (child, parent).
    let mut pairs: Vec<(u32, u32)> = parent_edges
        .iter()
        .copied()
        .filter(|&(c, p)| c != p && active[c as usize] && active[p as usize])
        .collect();
    pairs.sort_unstable();
    pairs.dedup();

    // CSR child lists (sorted by cmp) and remaining-parent counts.
    let mut child_start = vec![0usize; n + 1];
    let mut remaining = vec![0u32; n];
    for &(c, p) in &pairs {
        child_start[p as usize + 1] += 1;
        remaining[c as usize] += 1;
    }
    for i in 0..n {
        child_start[i + 1] += child_start[i];
    }
    let mut children = vec![0u32; pairs.len()];
    let mut fill = child_start[..n].to_vec();
    for &(c, p) in &pairs {
        let idx = fill[p as usize];
        children[idx] = c;
        fill[p as usize] = idx + 1;
    }
    for p in 0..n {
        let s = child_start[p];
        let e = child_start[p + 1];
        if e - s > 1 {
            children[s..e].sort_by(cmp_ref);
        }
    }

    let mut roots: Vec<u32> = (0..n as u32)
        .filter(|&i| active[i as usize] && remaining[i as usize] == 0)
        .collect();
    roots.sort_by(cmp_ref);

    let mut order = Vec::with_capacity(n);
    let mut placed = vec![false; n];
    let mut stack: Vec<(u32, usize)> = Vec::new();
    for r in roots {
        order.push(r);
        placed[r as usize] = true;
        stack.push((r, child_start[r as usize]));
        while let Some((node, cur)) = stack.last_mut() {
            let nu = *node as usize;
            if *cur >= child_start[nu + 1] {
                stack.pop();
                continue;
            }
            let c = children[*cur];
            *cur += 1;
            let cu = c as usize;
            remaining[cu] -= 1;
            if remaining[cu] != 0 {
                continue;
            }
            order.push(c);
            placed[cu] = true;
            stack.push((c, child_start[cu]));
        }
    }

    // Unreached active concepts (only possible with a cycle).
    let mut rest: Vec<u32> = (0..n as u32)
        .filter(|&i| active[i as usize] && !placed[i as usize])
        .collect();
    rest.sort_by(cmp_ref);
    for i in rest {
        order.push(i);
        placed[i as usize] = true;
    }
    let active_count = order.len();

    let mut inactive: Vec<u32> = (0..n as u32).filter(|&i| !active[i as usize]).collect();
    inactive.sort_by(cmp_ref);
    order.extend(inactive);

    let mut id_of = vec![0u32; n];
    for (k, &i) in order.iter().enumerate() {
        id_of[i as usize] = (k + 1) as u32;
    }
    (order, id_of, active_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_to_opt_string_rejects_blob() {
        assert_eq!(sql_to_opt_string(ValueRef::Null).unwrap(), None);
        assert_eq!(
            sql_to_opt_string(ValueRef::Integer(42)).unwrap(),
            Some("42".to_owned())
        );
        assert_eq!(
            sql_to_opt_string(ValueRef::Text(b"abc")).unwrap(),
            Some("abc".to_owned())
        );
        let err = sql_to_opt_string(ValueRef::Blob(&[0xde, 0xad])).unwrap_err();
        assert!(err.contains("BLOB"), "unexpected error: {err}");
    }

    #[test]
    fn sql_to_required_string_rejects_null_empty_and_blob() {
        assert_eq!(
            sql_to_required_string(ValueRef::Text(b"123-45"), "Code").unwrap(),
            "123-45"
        );
        assert!(sql_to_required_string(ValueRef::Null, "Code").is_err());
        assert!(sql_to_required_string(ValueRef::Text(b""), "Code").is_err());
        assert!(sql_to_required_string(ValueRef::Blob(&[1, 2]), "Code").is_err());
    }

    #[test]
    fn sql_to_truthy_string_handles_falsy_and_rejects_blob() {
        assert_eq!(sql_to_truthy_string(ValueRef::Null).unwrap(), None);
        assert_eq!(sql_to_truthy_string(ValueRef::Integer(0)).unwrap(), None);
        assert_eq!(sql_to_truthy_string(ValueRef::Real(0.0)).unwrap(), None);
        assert_eq!(sql_to_truthy_string(ValueRef::Text(b"")).unwrap(), None);
        assert_eq!(
            sql_to_truthy_string(ValueRef::Text(b"20240101")).unwrap(),
            Some("20240101".to_owned())
        );
        assert!(sql_to_truthy_string(ValueRef::Blob(&[1])).is_err());
    }

    #[test]
    fn cmp_sql_value_orders_integers_before_text() {
        assert_eq!(
            cmp_sql_value(&SqlValue::Integer(2), &SqlValue::Integer(10)),
            Ordering::Less
        );
        assert_eq!(
            cmp_sql_value(&SqlValue::Integer(10), &SqlValue::Text("1".into())),
            Ordering::Less
        );
        assert_eq!(
            cmp_sql_value(&SqlValue::Text("a".into()), &SqlValue::Text("b".into())),
            Ordering::Less
        );
    }

    #[test]
    fn number_concepts_orders_active_topologically_then_inactive() {
        let codes = ["10", "2", "3", "1"];
        let active = [true, true, false, true];
        // child 0 ("10") has parent 3 ("1"); child 1 ("2") has parent 3 ("1").
        let edges = [(0, 3), (1, 3)];
        let (order, id_of, active_count) = number_concepts(4, &active, &edges, |a, b| {
            compare_codes(codes[a as usize], codes[b as usize])
        });
        assert_eq!(active_count, 3);
        // Root 3 ("1"), then child 1 ("2") before child 0 ("10") because "2" < "10" numerically,
        // then inactive 2 ("3").
        assert_eq!(order, vec![3, 1, 0, 2]);
        assert_eq!(id_of, vec![3, 2, 4, 1]);
    }
}
