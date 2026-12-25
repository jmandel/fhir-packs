//! Unicode collation and property-key sorting for flat expansion pages.
use super::super::{Tx, TxError, Value, field, typed};
use std::cmp::Ordering;

/// What sortByProp compares for a row: `None` when the row carries no properties at all.
pub(super) type PropKey = Option<Option<Value>>;

pub(super) fn prop_key(properties: &[Value], name: &str) -> PropKey {
    if properties.is_empty() {
        return None;
    }
    Some(
        properties
            .iter()
            .find(|p| field(p, "code") == Some(name))
            .and_then(|p| typed(p).map(|(_, v)| v))
            // A Coding orders by its code.
            .map(|v| match v {
                Value::Object(o) => o.get("code").cloned().unwrap_or_else(|| "".into()),
                v => v.clone(),
            }),
    )
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn text(v: &Value) -> std::borrow::Cow<'_, str> {
    match v {
        Value::String(s) => s.as_str().into(),
        v => v.to_string().into(),
    }
}

pub(super) fn sort(rows: &mut Vec<Value>, sort: &str, props: Option<Vec<PropKey>>) -> Tx<()> {
    if rows.len() < 2 || rows.iter().any(|row| row.get("contains").is_some()) {
        return Ok(());
    }
    let (descending, key) = match sort.strip_prefix('-') {
        Some(key) => (true, key),
        None => (false, sort),
    };
    let direction = |o: Ordering| if descending { o.reverse() } else { o };
    let collator = || {
        icu_collator::Collator::try_new(Default::default(), Default::default())
            .map_err(|e| TxError::new(500, "exception", e.to_string()))
    };
    match key {
        "code" | "display" => {
            let collator = collator()?;
            rows.sort_by(|a, b| {
                direction(collator.compare(
                    field(a, key).unwrap_or("zzz"),
                    field(b, key).unwrap_or("zzz"),
                ))
            });
        }
        _ if key.starts_with("prop:") => {
            let Some(props) = props.filter(|props| props.len() == rows.len()) else {
                return Ok(());
            };
            // A row that returned no property at all has no value for this one either,
            // and orders last with the rows that lack it. (FHIRsmith fails here with a
            // 500, `cc.property is not iterable`: getPropValue reads the missing array.)
            let collator = collator()?;
            let mut keyed: Vec<_> = props
                .into_iter()
                .map(Option::flatten)
                .zip(rows.drain(..))
                .collect();
            keyed.sort_by(|(a, _), (b, _)| {
                direction(match (a, b) {
                    (None, None) => Ordering::Equal,
                    (None, _) => Ordering::Greater,
                    (_, None) => Ordering::Less,
                    (Some(a @ (Value::Number(_) | Value::Bool(_))), Some(b)) => number(a)
                        .zip(number(b))
                        .and_then(|(a, b)| a.partial_cmp(&b))
                        .unwrap_or(Ordering::Equal),
                    (Some(a), Some(b)) => collator.compare(&text(a), &text(b)),
                })
            });
            rows.extend(keyed.into_iter().map(|(_, row)| row));
        }
        _ => {}
    }
    Ok(())
}
