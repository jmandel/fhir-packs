//! `ValueSet/$compare`: how two value sets relate (same, subset, superset, overlapping,
//! disjoint, empty or indeterminate). A port of FHIRsmith `tx/workers/compare.js`: the
//! answer comes from the two composes when they can be compared include by include, and
//! from the two expansions otherwise.
use super::*;
use std::cmp::Ordering;
use std::collections::VecDeque;

/// What the compare knows about a code system it met in the composes (compare.js `systems`)
struct SystemUse {
    /// the comparison depends on the code system version (the includes are keyed by it)
    criteria: bool,
    /// codes of different versions are different codes (CodeSystem.versionNeeded)
    codes: bool,
}

#[derive(Default)]
struct Status {
    empty: bool,
    left: bool,
    right: bool,
    fail: bool,
    common: bool,
    reason: Option<String>,
}

#[derive(Default)]
struct Diagnostics {
    // from the expansions
    missing: Vec<String>,
    extra: Vec<String>,
    common: Vec<String>,
    // from the definitions
    missing_codes: Vec<String>,
    extra_codes: Vec<String>,
    common_codes: Vec<String>,
}

#[derive(Default)]
struct Group {
    this: Vec<Value>,
    other: Vec<Value>,
    this_ex: Vec<Value>,
    other_ex: Vec<Value>,
}

struct CodeSystemFacts {
    system: String,
    version: Option<String>,
    version_needed: bool,
    multi_hierarchy: bool,
}

pub(super) fn run(view: &View, p: &Value) -> Tx<Value> {
    let this = read_value_set(view, p, "this")?;
    let other = read_value_set(view, p, "other")?;
    compare(view, p, &this, &other)
}

fn read_value_set<'a>(view: &View, p: &'a Value, prefix: &str) -> Tx<std::borrow::Cow<'a, Value>> {
    if let Some(vs) = arg(p, &format!("{prefix}ValueSet")).filter(|v| v.is_object()) {
        return Ok(std::borrow::Cow::Borrowed(vs));
    }
    let url = string(p, &format!("{prefix}Url")).ok_or_else(|| {
        TxError::new(
            400,
            "required",
            format!("Must provide either a {prefix}ValueSet resource or a {prefix}Url parameter"),
        )
        .with_terminology("invalid-data", "")
    })?;
    let version = string(p, "valueSetVersion");
    match definition(view, url, version, &Value::Null) {
        Ok(vs) => Ok(std::borrow::Cow::Owned((*vs).clone())),
        Err(e) if e.status == 422 || e.status == 404 => Err(TxError::new(
            404,
            "not-found",
            match version {
                Some(v) => format!("ValueSet not found: {url} version {v}"),
                None => format!("ValueSet not found: {url}"),
            },
        )
        .with_terminology("not-found", "")),
        Err(e) => Err(e),
    }
}

fn vurl(vs: &Value) -> String {
    let url = field(vs, "url").unwrap_or("undefined");
    match field(vs, "version") {
        Some(v) if !v.is_empty() => format!("{url}|{v}"),
        _ => url.to_owned(),
    }
}

fn outcome(code: &str, message: String) -> Vec<Value> {
    vec![
        part("result", "valueCode", code),
        part("message", "valueString", message),
    ]
}

fn check_compose(vs: &Value, compose: &Value) -> Tx<()> {
    // the whole value set (compare.js: checkNoModifiersAnywhere)
    crate::modifiers::check_resource(vs)?;
    if compose.get("lockedDate").is_some() {
        return Err(TxError::new(
            422,
            "business-rule",
            format!(
                "Cannot process ValueSet {} due to the presence of a lockedDate on the compose",
                vurl(vs)
            ),
        )
        .into_issue());
    }
    Ok(())
}

fn compare(view: &View, p: &Value, this_vs: &Value, other_vs: &Value) -> Tx<Value> {
    let (this_url, other_url) = (vurl(this_vs), vurl(other_vs));
    let Some(this_c) = this_vs.get("compose") else {
        return Ok(parameters(outcome(
            "indeterminate",
            format!("The ValueSet {this_url} has no compose"),
        )));
    };
    check_compose(this_vs, this_c)?;
    let Some(other_c) = other_vs.get("compose") else {
        return Ok(parameters(outcome(
            "indeterminate",
            format!("The ValueSet {other_url} has no compose"),
        )));
    };
    check_compose(other_vs, other_c)?;

    let all_criteria: Vec<&Value> = [this_c, other_c]
        .iter()
        .flat_map(|c| list(c, "include").iter().chain(list(c, "exclude")))
        .collect();
    let mut systems: Vec<(String, SystemUse)> = vec![];
    let mut groups: Vec<(String, Group)> = vec![];
    for (clauses, side) in [
        (list(this_c, "include"), 0),
        (list(other_c, "include"), 1),
        (list(this_c, "exclude"), 2),
        (list(other_c, "exclude"), 3),
    ] {
        for inc in clauses {
            let system = field(inc, "system").unwrap_or("");
            let mut key = system.to_owned();
            if let Some(version) = version_matters(
                view,
                &mut systems,
                system,
                field(inc, "version"),
                &all_criteria,
            ) {
                key = format!("{key}|{version}");
            }
            let at = match groups.iter().position(|(k, _)| *k == key) {
                Some(at) => at,
                None => {
                    groups.push((key, Group::default()));
                    groups.len() - 1
                }
            };
            let group = &mut groups[at].1;
            [
                &mut group.this,
                &mut group.other,
                &mut group.this_ex,
                &mut group.other_ex,
            ][side]
                .push(slim(inc));
        }
    }

    let mut status = Status::default();
    let mut diagnostics = Diagnostics::default();
    if !multiple_versions_for_any_system(&systems, &groups) {
        for (key, group) in &mut groups {
            view.check()?;
            if key.is_empty() {
                // includes without a system (value set imports alone) are not compared
                status.fail = true;
            } else {
                let cs = code_system(view, key, None);
                compare_systems(view, &mut status, cs.as_ref(), group, &mut diagnostics);
            }
        }
    } else {
        status.fail = true;
    }

    let mut expanded = false;
    if status.fail {
        status = Status::default();
        expanded = true;
        compare_expansions(
            view,
            p,
            &systems,
            &mut status,
            this_vs,
            other_vs,
            &mut diagnostics,
        )?;
    }
    let mut out = if status.fail {
        outcome(
            "indeterminate",
            format!(
                "Unable to compare {this_url} and {other_url}: {}",
                status.reason.as_deref().unwrap_or("undefined")
            ),
        )
    } else if status.empty {
        outcome(
            "empty",
            format!("Both the value sets {this_url} and {other_url} are empty"),
        )
    } else if !status.common {
        outcome(
            "disjoint",
            format!("No shared codes between the value sets {this_url} and {other_url}"),
        )
    } else if !status.left && !status.right {
        outcome(
            "same",
            format!("The value sets {this_url} and {other_url} contain the same codes"),
        )
    } else if status.left && status.right {
        outcome(
            "overlapping",
            format!(
                "Both value sets {this_url} and {other_url} contain the codes the other doesn't, but there is some overlap"
            ),
        )
    } else if status.left {
        outcome(
            "superset",
            format!("The valueSet {this_url} is a super-set of the valueSet {other_url}"),
        )
    } else {
        outcome(
            "subset",
            format!("The valueSet {this_url} is a sub-set of the valueSet {other_url}"),
        )
    };
    if flag(p, "diagnostics") {
        out.push(part("performed-expansion", "valueBoolean", expanded));
        let mut lists = vec![
            ("missing-codes", &diagnostics.missing),
            ("extra-codes", &diagnostics.extra),
            ("common-codes", &diagnostics.common),
        ];
        if !expanded {
            lists.extend([
                ("missing-codes", &diagnostics.missing_codes),
                ("extra-codes", &diagnostics.extra_codes),
                ("common-codes", &diagnostics.common_codes),
            ]);
        }
        for (name, codes) in lists {
            if !codes.is_empty() {
                out.push(part(name, "valueString", codes.join(",")));
            }
        }
    }
    Ok(parameters(out))
}

/// The code system an include names, with what the compare needs to know about it. The key
/// may carry the version (`system|version`).
fn code_system(view: &View, key: &str, version: Option<&str>) -> Option<CodeSystemFacts> {
    let (system, version) = key
        .split_once('|')
        .map_or((key, version), |(s, v)| (s, Some(v)));
    if system.is_empty() {
        return None;
    }
    let resolved = view.version(system, version).ok()?;
    let version = ver(&resolved).map(str::to_owned);
    let meta = view.resolve("CodeSystem", system, version.as_deref());
    let version_needed = meta.as_ref().is_some_and(|m| m["versionNeeded"] == true);
    // A code system resource says whether a concept has more than one parent; for any other
    // provider, assume it may.
    let multi_hierarchy = meta
        .as_ref()
        .filter(|m| m.get("concept").is_some())
        .is_none_or(multiple_parents);
    Some(CodeSystemFacts {
        system: system.to_owned(),
        version,
        version_needed,
        multi_hierarchy,
    })
}

fn multiple_parents(cs: &Value) -> bool {
    fn walk(
        concepts: &[Value],
        parent: Option<&str>,
        depth: usize,
        parents: &mut HashMap<String, usize>,
    ) {
        if depth > 128 {
            return;
        }
        for c in concepts {
            let Some(code) = field(c, "code") else {
                continue;
            };
            if parent.is_some() {
                *parents.entry(code.to_owned()).or_default() += 1;
            }
            for prop in list(c, "property") {
                if field(prop, "code") == Some("parent") && prop.get("valueCode").is_some() {
                    *parents.entry(code.to_owned()).or_default() += 1;
                }
            }
            walk(list(c, "concept"), Some(code), depth + 1, parents);
        }
    }
    let mut parents = HashMap::new();
    walk(list(cs, "concept"), None, 0, &mut parents);
    parents.values().any(|&n| n > 1)
}

/// Whether the comparison of includes for this system depends on the code system version;
/// the version to key them by when it does (compare.js versionMatters)
fn version_matters(
    view: &View,
    systems: &mut Vec<(String, SystemUse)>,
    system: &str,
    version: Option<&str>,
    all_criteria: &[&Value],
) -> Option<String> {
    let cs = code_system(view, system, version);
    let known = systems.iter().find(|(k, _)| k == system).map(|(_, s)| s);
    let already = known.is_some_and(|s| s.criteria);
    let matters = cs.as_ref().is_some_and(|cs| {
        already
            || ((version.is_some_and(|v| !v.is_empty()) || cs.version.is_some())
                && (cs.version_needed || any_criteria_has_filters(all_criteria, system)))
    });
    if known.is_none() {
        systems.push((
            system.to_owned(),
            SystemUse {
                criteria: matters,
                codes: cs.as_ref().is_some_and(|cs| cs.version_needed),
            },
        ));
    }
    if matters {
        Some(
            cs.and_then(|cs| cs.version)
                .unwrap_or_else(|| "undefined".to_owned()),
        )
    } else {
        None
    }
}

/// `resolve_grammar_implicit` attaches a synthetic `constraint = *` filter marked with
/// `_walkOrder: true` to `?fhir_vs` all-system ValueSets so `$expand` walks the edition in
/// walk order. For `$compare` compose reasoning, that include is a full-system include
/// (matching FHIRsmith `cs-snomed.js` `{ system: "http://snomed.info/sct" }`).
fn is_synthetic_all_filter(filters: &[Value]) -> bool {
    matches!(
        filters,
        [f] if field(f, "property") == Some("constraint")
            && field(f, "op") == Some("=")
            && field(f, "value") == Some("*")
            && f.get(crate::edition::WALK_ORDER) == Some(&Value::Bool(true))
    )
}

fn any_criteria_has_filters(all: &[&Value], system: &str) -> bool {
    all.iter().any(|c| {
        let filters = list(c, "filter");
        field(c, "system") == Some(system)
            && !filters.is_empty()
            && !is_synthetic_all_filter(filters)
    })
}

fn multiple_versions_for_any_system(
    systems: &[(String, SystemUse)],
    groups: &[(String, Group)],
) -> bool {
    systems.iter().any(|(url, s)| {
        s.criteria
            && groups
                .iter()
                .filter(|(k, _)| k.starts_with(url.as_str()))
                .count()
                > 1
    })
}

/// A concept's code: of a listed concept, or of one `slim` made (its code alone).
fn code_of(c: &Value) -> Option<&str> {
    c.as_str().or_else(|| field(c, "code"))
}

/// An include as the comparison reads it: its concepts by their codes alone (all it reads of
/// them), so a list of thousands is not copied whole. Synthetic `_walkOrder` all-system
/// filters from `?fhir_vs` are stripped so `is_full_system` matches FHIRsmith `compare.js`.
fn slim(inc: &Value) -> Value {
    let Some(object) = inc.as_object() else {
        return inc.clone();
    };
    Value::Object(
        object
            .iter()
            .filter_map(|(key, value)| {
                if key == "filter"
                    && value
                        .as_array()
                        .is_some_and(|fs| is_synthetic_all_filter(fs))
                {
                    return None;
                }
                let value = match value {
                    Value::Array(concepts) if key == "concept" => Value::Array(
                        concepts
                            .iter()
                            .map(|c| field(c, "code").map_or(Value::Null, Value::from))
                            .collect(),
                    ),
                    other => other.clone(),
                };
                Some((key.clone(), value))
            })
            .collect(),
    )
}

fn has(inc: &Value, key: &str) -> bool {
    inc.get(key).is_some_and(|v| !v.is_null())
}
fn is_full_system(inc: &Value) -> bool {
    !has(inc, "concept") && !has(inc, "filter")
}
fn is_filter(inc: &Value) -> bool {
    !list(inc, "filter").is_empty()
}
fn is_concepts(inc: &Value) -> bool {
    !list(inc, "concept").is_empty() && !is_filter(inc)
}

fn compare_systems(
    view: &View,
    status: &mut Status,
    cs: Option<&CodeSystemFacts>,
    group: &mut Group,
    diagnostics: &mut Diagnostics,
) {
    if !group.this_ex.is_empty() || !group.other_ex.is_empty() {
        // exclusions are not reasoned about
        status.fail = true;
        status.common = true;
        return;
    }
    let value_sets = |l: &[Value]| l.iter().any(|i| has(i, "valueSet"));
    if value_sets(&group.this) || value_sets(&group.other) {
        status.fail = true;
        return;
    }
    let mixed = |l: &[Value]| {
        l.iter()
            .any(|i| is_filter(i) && !list(i, "concept").is_empty())
    };
    if mixed(&group.this) || mixed(&group.other) {
        status.fail = true;
        return;
    }
    tidy_includes(&mut group.this);
    tidy_includes(&mut group.other);
    let (this, other) = (&group.this, &group.other);
    if this.is_empty() {
        status.right = true;
    } else if other.is_empty() {
        status.left = true;
    } else if is_full_system(&this[0]) && is_full_system(&other[0]) {
        status.common = true;
    } else if is_full_system(&this[0]) {
        status.common = true;
        status.left = true;
    } else if is_full_system(&other[0]) {
        status.common = true;
        status.right = true;
    } else if this.len() > 1 || other.len() > 1 {
        // several filters, or concepts and filters: no reasoning about how they overlap,
        // only whether they are identical
        status.common = true;
        if this.len() != other.len()
            || this
                .iter()
                .zip(other)
                .any(|(t, o)| !includes_identical(t, o))
        {
            status.fail = true;
        }
    } else if is_concepts(&this[0]) && is_concepts(&other[0]) {
        compare_code_lists(status, &this[0], &other[0], diagnostics);
    } else if is_filter(&this[0]) && is_filter(&other[0]) {
        if !filter_sets_match(view, status, cs, &this[0], &other[0]) {
            status.fail = true;
        }
    } else {
        status.fail = true;
    }
}

/// JavaScript `localeCompare` for codes: letters compare without case first, and lower case
/// sorts before upper case when they differ only in case
fn locale_cmp(a: &str, b: &str) -> Ordering {
    folded_cmp(a, b).then_with(|| case_cmp(a, b))
}

/// The strings compared as their lower-case forms, without making them: ASCII bytes
/// compare in place.
fn folded_cmp(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        // (codes without capitals, most of them, compare as they are)
        if !a.bytes().any(|c| c.is_ascii_uppercase()) && !b.bytes().any(|c| c.is_ascii_uppercase())
        {
            return a.cmp(b);
        }
        return a
            .bytes()
            .map(|c| c.to_ascii_lowercase())
            .cmp(b.bytes().map(|c| c.to_ascii_lowercase()));
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// `locale_cmp`'s order of two strings with the same lower-case form.
fn case_cmp(a: &str, b: &str) -> Ordering {
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            return match (x.is_lowercase(), y.is_lowercase()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => x.cmp(&y),
            };
        }
    }
    a.len().cmp(&b.len())
}

/// Sort concepts by code in `locale_cmp` order (stable), each code read once.
fn sort_by_code(concepts: &mut Vec<Value>) {
    let order: Vec<usize> = {
        let codes: Vec<&str> = concepts.iter().map(|c| code_of(c).unwrap_or("")).collect();
        let mut order: Vec<usize> = (0..codes.len()).collect();
        order.sort_by(|&a, &b| locale_cmp(codes[a], codes[b]));
        order
    };
    let mut taken = std::mem::take(concepts);
    concepts.extend(order.into_iter().map(|i| taken[i].take()));
}

fn filter_cmp(a: &Value, b: &Value) -> Ordering {
    let f = |v: &Value, k: &str| field(v, k).unwrap_or("").to_owned();
    locale_cmp(&f(a, "property"), &f(b, "property"))
        .then_with(|| locale_cmp(&f(a, "op"), &f(b, "op")))
        .then_with(|| locale_cmp(&f(a, "value"), &f(b, "value")))
}

/// compare.js tidyIncludes: concept lists of the system become one list, every list and
/// filter set is sorted, and the includes are put in a fixed order
fn tidy_includes(includes: &mut Vec<Value>) {
    let mut collector: Option<usize> = None;
    let mut i = includes.len();
    while i > 0 {
        i -= 1;
        let inc = &includes[i];
        if has(inc, "system") && has(inc, "concept") && !has(inc, "filter") {
            if let Some(c) = collector {
                let concepts = list(&includes[i], "concept").to_vec();
                if let Some(target) = includes[c]["concept"].as_array_mut() {
                    target.extend(concepts);
                }
                includes.remove(i);
                collector = Some(c - 1);
            } else {
                collector = Some(i);
            }
        }
    }
    for inc in includes.iter_mut() {
        if let Some(concepts) = inc.get_mut("concept").and_then(Value::as_array_mut) {
            sort_by_code(concepts);
        }
        if let Some(filters) = inc.get_mut("filter").and_then(Value::as_array_mut) {
            filters.sort_by(filter_cmp);
        }
    }
    let rank = |inc: &Value| match (
        has(inc, "system"),
        list(inc, "concept").is_empty(),
        list(inc, "filter").is_empty(),
    ) {
        (false, _, _) => 0,
        (true, true, true) => 1,
        (true, false, true) => 2,
        (true, true, false) => 3,
        (true, false, false) => 4,
    };
    includes.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            match (list(a, "filter").first(), list(b, "filter").first()) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (Some(x), Some(y)) => filter_cmp(x, y),
            }
        })
    });
}

fn codes_of(inc: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    list(inc, "concept")
        .iter()
        .filter_map(code_of)
        .filter(|c| seen.insert(*c))
        .map(str::to_owned)
        .collect()
}

fn compare_code_lists(status: &mut Status, t: &Value, o: &Value, diagnostics: &mut Diagnostics) {
    let (t, o) = (codes_of(t), codes_of(o));
    let (ts, os): (HashSet<_>, HashSet<_>) = (t.iter().collect(), o.iter().collect());
    diagnostics.common_codes = t.iter().filter(|c| os.contains(c)).cloned().collect();
    diagnostics.missing_codes = t.iter().filter(|c| !os.contains(c)).cloned().collect();
    diagnostics.extra_codes = o.iter().filter(|c| !ts.contains(c)).cloned().collect();
    status.common = !diagnostics.common_codes.is_empty();
    status.left = !diagnostics.missing_codes.is_empty();
    status.right = !diagnostics.extra_codes.is_empty();
}

fn filter_triple(f: &Value) -> (&str, &str, &str) {
    (
        field(f, "property").unwrap_or(""),
        field(f, "op").unwrap_or(""),
        field(f, "value").unwrap_or(""),
    )
}

fn includes_identical(t: &Value, o: &Value) -> bool {
    fn codes(v: &Value) -> Vec<Option<&str>> {
        list(v, "concept").iter().map(code_of).collect()
    }
    fn filters(v: &Value) -> Vec<(&str, &str, &str)> {
        list(v, "filter").iter().map(filter_triple).collect()
    }
    codes(t) == codes(o) && filters(t) == filters(o)
}

fn filter_sets_match(
    view: &View,
    status: &mut Status,
    cs: Option<&CodeSystemFacts>,
    t: &Value,
    o: &Value,
) -> bool {
    let (tf, of) = (list(t, "filter"), list(o, "filter"));
    if tf.len() != of.len() {
        return false;
    }
    if tf.len() > 1 {
        // several filters: identical sets only, since how they interact is not guessed
        let sorted = |l: &[Value]| {
            let mut l = l.to_vec();
            l.sort_by(filter_cmp);
            l.iter()
                .map(|f| {
                    filter_triple(f).0.to_owned()
                        + "\u{0}"
                        + filter_triple(f).1
                        + "\u{0}"
                        + filter_triple(f).2
                })
                .collect::<Vec<_>>()
        };
        if sorted(tf) != sorted(of) {
            return false;
        }
        status.common = true;
        return true;
    }
    let ((tp, top, tv), (op, oop, ov)) = (filter_triple(&tf[0]), filter_triple(&of[0]));
    if tp != op || top != oop {
        return false;
    }
    if tv == ov {
        status.common = true;
        return true;
    }
    if top != "is-a" {
        return false;
    }
    let Some(cs) = cs else {
        return false;
    };
    let version = cs.version.as_deref();
    let Ok(found) = view.probe_codes(&cs.system, version, &[tv.to_owned(), ov.to_owned()]) else {
        return false;
    };
    let (Some(a), Some(b)) = (found.get(tv), found.get(ov)) else {
        return false;
    };
    match view.subsumption(&cs.system, version, a, b) {
        Ok("equivalent") => true,
        Ok("subsumes") => {
            status.common = true;
            status.left = true;
            true
        }
        Ok("subsumed-by") => {
            status.common = true;
            status.right = true;
            true
        }
        Ok(_) if !cs.multi_hierarchy => {
            // unrelated codes in a single hierarchy have no descendants in common
            status.common = false;
            status.left = true;
            status.right = true;
            true
        }
        _ => false,
    }
}

fn flatten_contains(items: &[Value], out: &mut Vec<Value>) {
    fn walk(items: &[Value], depth: usize, out: &mut Vec<Value>) {
        if depth > 128 {
            return;
        }
        for c in items {
            if c.get("code").is_some() {
                out.push(c.clone());
            }
            walk(list(c, "contains"), depth + 1, out);
        }
    }
    walk(items, 0, out);
}

fn unclosed(expansion: &Value) -> bool {
    list(expansion, "extension").iter().any(|e| {
        field(e, "url") == Some("http://hl7.org/fhir/StructureDefinition/valueset-unclosed")
    })
}

/// Forward caller `TxParameters` (`activeOnly`, `displayLanguage`, `useSupplement`,
/// `system-version`, etc.) into each `$compare` expansion, overriding `valueSet` and forcing
/// `excludeNested = true` (matching `tx/workers/compare.js` `doExpand`: `this.params.clone()`,
/// `txpe.limit = 10000`, `txpe.excludeNested = true`).
fn expand_for_compare(view: &View, request: &Value, vs: &Value) -> Tx<Value> {
    let mut ps: Vec<Value> = list(request, "parameter")
        .iter()
        .filter(|entry| {
            !matches!(
                field(entry, "name"),
                Some(
                    "thisValueSet"
                        | "otherValueSet"
                        | "thisUrl"
                        | "otherUrl"
                        | "valueSet"
                        | "url"
                        | "valueSetVersion"
                        | "excludeNested"
                        | "count"
                        | "offset"
                        | "limit"
                        | "diagnostics"
                        | "tx-resource"
                )
            )
        })
        .cloned()
        .collect();
    ps.push(json!({"name":"valueSet","resource":vs}));
    ps.push(part("excludeNested", "valueBoolean", true));
    let p = parameters(ps);
    expand::expand(view, &p, None)
}

fn compare_expansions(
    view: &View,
    request: &Value,
    systems: &[(String, SystemUse)],
    status: &mut Status,
    this_vs: &Value,
    other_vs: &Value,
    diagnostics: &mut Diagnostics,
) -> Tx<()> {
    let fatal = |e: &TxError| e.status >= 500 || e.code == "timeout";
    let this = expand_for_compare(view, request, this_vs);
    let other = expand_for_compare(view, request, other_vs);
    for result in [&this, &other] {
        if let Err(e) = result
            && fatal(e)
        {
            return Err(e.clone());
        }
    }
    let (this, other) = match (this, other) {
        (Ok(t), Ok(o)) => (t, o),
        (t, o) => {
            status.fail = true;
            status.reason = Some(match (t, o) {
                (Err(t), Err(o)) => format!(
                    "Both expansions failed with different errors: {}; {}",
                    t.message, o.message
                ),
                (Err(t), _) => format!("This expansion failed: {}", t.message),
                (_, Err(o)) => format!("Other expansion failed: {}", o.message),
                _ => unreachable!(),
            });
            return Ok(());
        }
    };
    let (te, oe) = (&this["expansion"], &other["expansion"]);
    if unclosed(te) || unclosed(oe) {
        status.fail = true;
        status.reason = Some(
            match (unclosed(te), unclosed(oe)) {
                (true, true) => "Both expansions are unclosed.",
                (true, false) => "This expansion is unclosed.",
                _ => "Other expansion is unclosed.",
            }
            .to_owned(),
        );
        return Ok(());
    }
    let (mut left, mut right) = (vec![], vec![]);
    flatten_contains(list(te, "contains"), &mut left);
    flatten_contains(list(oe, "contains"), &mut right);
    if left.is_empty() && right.is_empty() {
        status.empty = true;
        return Ok(());
    }
    let version_matters = |system: &str| {
        systems
            .iter()
            .find(|(k, _)| k == system)
            .is_some_and(|(_, s)| s.codes)
    };
    // the first unmatched entry of the other expansion with the same system and code (and
    // version, where versions make codes differ) matches
    let mut by_code: HashMap<(&str, &str), VecDeque<usize>> = HashMap::new();
    for (i, r) in right.iter().enumerate() {
        by_code
            .entry((
                field(r, "system").unwrap_or(""),
                field(r, "code").unwrap_or(""),
            ))
            .or_default()
            .push_back(i);
    }
    let mut matched_right = vec![false; right.len()];
    let (mut common, mut missing) = (vec![], vec![]);
    for l in &left {
        view.check()?;
        let system = field(l, "system").unwrap_or("");
        let code = field(l, "code").unwrap_or("");
        let candidates = by_code.get_mut(&(system, code));
        let hit = candidates.and_then(|q| {
            let at = q.iter().position(|&i| {
                !version_matters(system) || field(&right[i], "version") == field(l, "version")
            })?;
            q.remove(at)
        });
        match hit {
            Some(i) => {
                matched_right[i] = true;
                common.push(code.to_owned());
            }
            None => missing.push(code.to_owned()),
        }
    }
    let extra: Vec<String> = right
        .iter()
        .zip(&matched_right)
        .filter(|(_, m)| !**m)
        .map(|(r, _)| field(r, "code").unwrap_or("").to_owned())
        .collect();
    status.common = !common.is_empty();
    status.left = !missing.is_empty();
    status.right = !extra.is_empty();
    if !missing.is_empty() || !extra.is_empty() {
        diagnostics.common = common;
    }
    diagnostics.missing = missing;
    diagnostics.extra = extra;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_order_ignores_case_first() {
        let mut codes = vec!["b", "B", "a", "A1", "a2"];
        codes.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(codes, ["a", "A1", "a2", "b", "B"]);
    }

    #[test]
    fn tidy_merges_concept_lists_and_orders_includes() {
        let mut includes = vec![
            json!({"system":"s","filter":[{"property":"concept","op":"is-a","value":"B"}]}),
            json!({"system":"s","concept":[{"code":"z"}]}),
            json!({"system":"s","concept":[{"code":"c"},{"code":"a"}]}),
        ];
        tidy_includes(&mut includes);
        assert_eq!(includes.len(), 2);
        assert_eq!(
            includes[0]["concept"],
            json!([{"code":"a"},{"code":"c"},{"code":"z"}])
        );
        assert!(is_filter(&includes[1]));
    }
}
