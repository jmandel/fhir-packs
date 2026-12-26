//! Limits on values and cardinalities that no instance can meet.

use crate::timezone::TimeZone;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::{Result, Structure, Validator};
use crate::definitions::ElementDefinition;
use crate::fhirpath::text::hash_order;
use crate::rule;
use crate::snapshot::compare_values;
use crate::tree::{self, Choice};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

type ById<'a> = HashMap<&'a str, &'a ElementDefinition>;

impl Validator {
    /// The rules on a slicer apply to all its slices, but are not repeated in them, so an element in
    /// a slice is checked together with the same element of what it slices.
    pub(super) fn check_possible_values(&self, m: &mut Messages, sd: &Structure, path: &Rc<Path>) -> Result<bool> {
        let with_id = || sd.elements_or_none().iter().filter(|e| !e.id.is_empty());
        let by_id: ById = with_id().map(|e| (e.id.as_str(), &**e)).collect();
        let mut ok = true;
        for ed in with_id() {
            crate::budget::look();
            let general = general_ids(&ed.id);
            let general = general.iter().filter_map(|id| by_id.get(id.as_str()).copied());
            let rules: Vec<&ElementDefinition> = std::iter::once(&**ed).chain(general).collect();
            ok &= check_range(m, path, ed, &rules, self.context.time_zone)?;
            ok &= check_cardinality(m, path, ed, &rules, &by_id)?;
            if ed.slicing.is_some() && is_limited(ed) {
                let prefix = format!("{}:", ed.id);
                let slices = with_id().filter(|e| {
                    e.id.strip_prefix(&prefix).is_some_and(|rest| !rest.contains(['.', '/']))
                });
                let total: i32 = slices.map(|e| e.min()).sum();
                let id = "SD_SLICE_MIN_EXCEEDS_SLICER_MAX";
                ok &= rule!(m, "business-rule", path, total <= ed.max()?, id, &ed.id, total, ed.max.as_ref());
            }
        }
        Ok(ok)
    }
}

/// Java's minimum and maximum of an element, from the strictest of the rules.
fn check_range(m: &mut Messages, path: &Rc<Path>, ed: &ElementDefinition, rules: &[&ElementDefinition], zone: TimeZone) -> Result<bool> {
    let mut lower: Option<(&ElementDefinition, Choice)> = None;
    let mut upper: Option<(&ElementDefinition, Choice)> = None;
    for r in rules {
        if let Some(v) = r.min_value() {
            if lower.as_ref().map_or(Ok(true), |(_, l)| is_greater(&v, l, zone))? {
                lower = Some((r, v));
            }
        }
        if let Some(v) = r.max_value() {
            if upper.as_ref().map_or(Ok(true), |(_, u)| is_greater(u, &v, zone))? {
                upper = Some((r, v));
            }
        }
    }
    let (Some((low, min)), Some((high, max))) = (lower, upper) else { return Ok(true) };
    let possible = !is_greater(&min, &max, zone)?;
    Ok(rule!(m, "business-rule", path, possible, "SD_VALUE_RANGE_EMPTY", &ed.id, min.text(), &low.id, max.text(), &high.id))
}

fn check_cardinality(
    m: &mut Messages,
    path: &Rc<Path>,
    ed: &ElementDefinition,
    rules: &[&ElementDefinition],
    by_id: &ById,
) -> Result<bool> {
    let (mut min, mut max) = (ed, ed);
    // The cardinality of a slice is about that slice, and the slicer's about all of them.
    if !tail(&ed.id).contains(':') {
        for r in rules {
            if r.min.is_some() && r.min() > min.min() {
                min = r;
            }
            if is_limited(r) && (!is_limited(max) || r.max()? < max.max()?) {
                max = r;
            }
        }
    }
    if min.min.is_none() || !is_limited(max) || exceeds_slicer(ed, by_id)? {
        return Ok(true);
    }
    let possible = min.min() <= max.max()?;
    let id = "SD_CARDINALITY_EMPTY";
    Ok(rule!(m, "business-rule", path, possible, id, &ed.id, min.min(), &min.id, max.max.as_ref(), &max.id))
}

/// Whether there is a maximum other than `*`. An empty one is none, but with an extension it counts, and cannot be read.
fn is_limited(ed: &ElementDefinition) -> bool {
    match ed.max.as_deref() {
        None | Some("") => tree::extra(&ed.source, "max").is_some(),
        Some(max) => max != "*",
    }
}

/// Whether a slice needs more than its slicer allows, which is reported for the slicer.
fn exceeds_slicer(ed: &ElementDefinition, by_id: &ById) -> Result<bool> {
    let last = tail(&ed.id);
    if !last.contains(':') || ed.min.is_none() {
        return Ok(false);
    }
    let separator = if last.contains('/') { '/' } else { ':' };
    let slicer = ed.id.rsplit_once(separator).and_then(|(id, _)| by_id.get(id));
    match slicer.filter(|s| s.slicing.is_some() && is_limited(s)) {
        Some(slicer) => Ok(ed.min() > slicer.max()?),
        None => Ok(false),
    }
}

fn tail(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or(id)
}

/// The ids of the same element without some of the slices it is in, such as
/// `Observation.component.value[x]` for `Observation.component:a.value[x]`.
fn general_ids(id: &str) -> Vec<String> {
    fn collect(id: &str, found: &mut Vec<String>) {
        let parts: Vec<&str> = crate::budget::collect(id.split('.'));
        for (i, part) in parts.iter().enumerate() {
            let Some((name, _)) = part.split_once(':') else { continue };
            let mut parts = parts.clone();
            parts[i] = name;
            let id = parts.join(".");
            if !found.contains(&id) {
                collect(&id, found);
                found.push(id);
            }
        }
    }
    let mut found = Vec::new();
    collect(id, &mut found);
    hash_order(found)
}

fn is_greater(a: &Choice, b: &Choice, zone: TimeZone) -> Result<bool> {
    Ok(compare_values(a, b, zone)? == Some(Ordering::Greater))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;
    use crate::tree::choice;

    #[test]
    fn finds_the_ids_without_slices() {
        let mut ids = general_ids("O.c:a.v[x]:b.d");
        ids.sort();
        assert_eq!(ids, ["O.c.v[x].d", "O.c.v[x]:b.d", "O.c:a.v[x].d"]);
        assert!(general_ids("O.c.v").is_empty());
    }

    #[test]
    fn compares_values_of_the_same_kind() {
        let greater = |a: &str, b: &str| {
            let (a, b) = (parse(a).unwrap(), parse(b).unwrap());
            compare_values(&choice(&a, "minValue").unwrap(), &choice(&b, "minValue").unwrap(), TimeZone::default()).unwrap()
        };
        assert_eq!(greater(r#"{"minValueInteger":10}"#, r#"{"minValueDecimal":9.5}"#), Some(Ordering::Greater));
        let cm = r#"{"minValueQuantity":{"value":1,"code":"cm","system":"u"}}"#;
        assert_eq!(greater(cm, r#"{"minValueQuantity":{"value":2,"code":"cm","system":"u"}}"#), Some(Ordering::Less));
        assert_eq!(greater(cm, r#"{"minValueQuantity":{"value":2,"code":"m","system":"u"}}"#), None);
        assert_eq!(greater(r#"{"minValueDate":"2020-02"}"#, r#"{"minValueDate":"2020-01-31"}"#), Some(Ordering::Greater));
        assert_eq!(greater(r#"{"minValueDate":"2020"}"#, r#"{"minValueTime":"10:00:00"}"#), None);
    }
}
