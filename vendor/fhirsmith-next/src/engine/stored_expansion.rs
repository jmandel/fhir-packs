//! Whether a value set's stored expansion (`ValueSet.expansion`, in the value set as it came:
//! sent in the request, or in a package) can answer a request (FHIRsmith
//! tx/library/stored-expansion.js `storedExpansionProblem`).
//!
//! A stored expansion is an expansion made with the parameters in its `expansion.parameter`;
//! one that is not there was the default. It answers a request only when what the request asks
//! for can be had from it:
//! - `count`, `offset` and `filter` are applied to it, and so are `activeOnly`,
//!   `excludeNotForUI` and `excludeNested`, unless it was made with a narrower one (made with
//!   `activeOnly`, for a request that wants inactive codes);
//! - what cannot be made from it must match: the display language (by default the value set's
//!   language, else the default, English), designations, properties, the code system versions
//!   it was made from, the supplements used;
//! - one that is only part of an expansion (a page), or was made with a text filter, is not the
//!   value set.
//!
//! A validation needs only what decides membership: displays are checked against the code
//! system. When the stored expansion cannot answer, the request is refused (422).
use super::*;

/// What the stored expansion is asked to answer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Expand,
    Validate,
}

/// The refusal of a request that the stored expansion of `vs` cannot answer, if it cannot.
/// `request` holds the request's parameters (with the value set's own expansion parameters
/// merged in); `declarations` the property declarations of the stored expansion, by code.
pub(super) fn refusal(
    view: &View,
    vs: &Value,
    expansion: &Value,
    request: &Value,
    declarations: &HashMap<String, Value>,
    purpose: Purpose,
) -> Option<TxError> {
    let (id, args) = problem(view, vs, expansion, request, declarations, purpose)?;
    let label = label(vs);
    let message = match id {
        "VALUESET_STORED_EXPANSION_PARTIAL" => format!(
            "The value set {label} has a stored expansion that is only part of its expansion ({}), so the stored expansion can't be used for this request",
            args[0]
        ),
        "VALUESET_STORED_EXPANSION_PARAMETER" => format!(
            "The value set {label} has a stored expansion made with {} = '{}', but this request has {} = '{}', so the stored expansion can't be used for it",
            args[0], args[1], args[0], args[2]
        ),
        "VALUESET_STORED_EXPANSION_MISSING" => format!(
            "The value set {label} has a stored expansion with no {} '{}', which this request asks for, so the stored expansion can't be used for it",
            args[0], args[1]
        ),
        _ => format!(
            "The value set {label} has a stored expansion made with version {} of {}, but this request asks for version {} ({}), so the stored expansion can't be used for it",
            args[0], args[1], args[2], args[3]
        ),
    };
    Some(TxError::new(422, "not-supported", message).with_terminology("vs-invalid", id))
}

/// How the value set is named: url|version, else its url, else its id (tx/workers/expand.js
/// vsLabel, validate.js prepare).
fn label(vs: &Value) -> String {
    match (field(vs, "url"), field(vs, "version"), field(vs, "id")) {
        (Some(url), Some(version), _) => format!("{url}|{version}"),
        (Some(url), None, _) => url.to_owned(),
        (None, _, Some(id)) => id.to_owned(),
        (None, _, None) => "in the request".to_owned(),
    }
}

/// Whether a code system (version) the compose includes or excludes is not available here,
/// so that the compose cannot be expanded (tx/workers/expand.js useStoredExpansion: each
/// include's and exclude's code system, at the version it names or the request's version
/// rules give).
pub(super) fn compose_unavailable(view: &View, compose: &Value) -> bool {
    list(compose, "include")
        .iter()
        .chain(list(compose, "exclude"))
        .any(|c| {
            let Some(system) = field(c, "system") else {
                return false;
            };
            let declared = field(c, "version");
            let rule = if declared.is_some() {
                view.named_hint("force-system-version", system)
            } else {
                view.unversioned_rule(system)
            };
            let requested = rule.map(|(_, v)| v).or(declared);
            matches!(view.unhinted_version(system, requested), Err(e) if e.status == 404)
        })
}

/// A stored row's designation as the release writes it: to R4, R5's `additionalUse` in its
/// cross-version extensions, after the extensions it has (tx/xversion/xv-valueset.js
/// expansionFromR5).
pub(super) fn designation_for(release: crate::release::Release, d: &Value) -> Value {
    const ADDITIONAL_USE: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.concept.designation.additionalUse";
    let mut d = d.clone();
    if !release.is_legacy() {
        return d;
    }
    let Some(Value::Array(uses)) = d
        .as_object_mut()
        .and_then(|o| o.shift_remove("additionalUse"))
    else {
        return d;
    };
    let mut extensions = list(&d, "extension").to_vec();
    extensions.extend(
        uses.into_iter()
            .map(|c| json!({"url": ADDITIONAL_USE, "valueCoding": c})),
    );
    d["extension"] = extensions.into();
    d
}

/// The values of each parameter of the expansion, as text, by name.
fn stored_parameters(expansion: &Value) -> HashMap<&str, Vec<String>> {
    let mut out: HashMap<&str, Vec<String>> = HashMap::new();
    for p in list(expansion, "parameter") {
        let (Some(name), Some((_, value))) = (field(p, "name"), typed(p)) else {
            continue;
        };
        let text = match value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        out.entry(name).or_default().push(text);
    }
    out
}

/// How many codes the expansion's `contains` holds, at every level: entries with a code, not
/// the ones that only group others (stored-expansion.js `countCodes`).
fn count_codes(parent: &Value) -> usize {
    let mut total = 0usize;
    let mut stack = vec![list(parent, "contains")];
    while let Some(items) = stack.pop() {
        for c in items {
            if field(c, "code").is_some_and(|x| !x.is_empty()) {
                total += 1;
            }
            let children = list(c, "contains");
            if !children.is_empty() {
                stack.push(children);
            }
        }
    }
    total
}

/// An integer parameter of the stored expansion (absent or not an integer: 0).
fn stored_int(stored: &HashMap<&str, Vec<String>>, name: &str) -> u64 {
    stored
        .get(name)
        .and_then(|v| v[0].trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Whether the value set fixes the version of a code system: it has includes for it, and
/// they all state a version (`system-version` is then no rule for it: stored-expansion.js
/// `composeFixesVersion`).
fn compose_fixes_version(vs: &Value, system: &str) -> bool {
    let includes: Vec<&Value> = list(&vs["compose"], "include")
        .iter()
        .filter(|i| field(i, "system") == Some(system))
        .collect();
    !includes.is_empty()
        && includes
            .iter()
            .all(|i| field(i, "version").is_some_and(|v| !v.is_empty()))
}

/// The versions of `system` the stored expansion records using: its `used-codesystem` and
/// `version` parameters, and the versions its codes state.
fn versions_used(
    expansion: &Value,
    stored: &HashMap<&str, Vec<String>>,
    system: &str,
) -> Vec<String> {
    let mut versions = vec![];
    let mut add = |v: &str| {
        if !versions.iter().any(|x: &String| x == v) {
            versions.push(v.to_owned());
        }
    };
    for name in ["used-codesystem", "version"] {
        for value in stored.get(name).into_iter().flatten() {
            if let Some((s, v)) = value.split_once('|')
                && !s.is_empty()
                && s == system
            {
                add(v);
            }
        }
    }
    fn walk(parent: &Value, system: &str, depth: usize, add: &mut impl FnMut(&str)) {
        if depth > 128 {
            return;
        }
        for c in list(parent, "contains") {
            if field(c, "system") == Some(system)
                && let Some(v) = field(c, "version").filter(|v| !v.is_empty())
            {
                add(v);
            }
            walk(c, system, depth + 1, add);
        }
    }
    walk(expansion, system, 0, &mut add);
    versions
}

/// Whether the stored expansion has codes from the code system, or records using it
/// (stored-expansion.js usesSystem).
fn uses_system(expansion: &Value, stored: &HashMap<&str, Vec<String>>, system: &str) -> bool {
    let recorded = ["used-codesystem", "version"].iter().any(|name| {
        stored
            .get(name)
            .into_iter()
            .flatten()
            .any(|v| v.split_once('|').map_or(v.as_str(), |(s, _)| s) == system)
    });
    fn walk(parent: &Value, system: &str, depth: usize) -> bool {
        if depth > 128 {
            return false;
        }
        list(parent, "contains")
            .iter()
            .any(|c| field(c, "system") == Some(system) || walk(c, system, depth + 1))
    }
    recorded || walk(expansion, system, 0)
}

type Problem = (&'static str, Vec<String>);

fn problem(
    view: &View,
    vs: &Value,
    expansion: &Value,
    request: &Value,
    declarations: &HashMap<String, Value>,
    purpose: Purpose,
) -> Option<Problem> {
    let stored = stored_parameters(expansion);
    let expand = purpose == Purpose::Expand;
    let stored_flag = |name: &str| stored.get(name).is_some_and(|v| v[0] == "true");

    // only part of an expansion: a page of one. Servers echo offset 0 and a big count on a
    // complete expansion, so it is a page if it does not start at the beginning, if the total
    // says there are more, or (no total) if it filled the count it was made with
    let n = count_codes(expansion);
    let offset = match &expansion["offset"] {
        Value::Number(o) => o.as_u64().unwrap_or(0),
        _ => stored_int(&stored, "offset"),
    };
    if offset > 0 {
        return Some((
            "VALUESET_STORED_EXPANSION_PARTIAL",
            vec![format!("offset {offset}")],
        ));
    }
    match expansion["total"].as_u64() {
        Some(total) if total as usize > n => {
            return Some((
                "VALUESET_STORED_EXPANSION_PARTIAL",
                vec![format!("{n} of {total} codes")],
            ));
        }
        Some(_) => {}
        None => {
            let count = stored_int(&stored, "count");
            if count > 0 && n as u64 >= count {
                return Some((
                    "VALUESET_STORED_EXPANSION_PARTIAL",
                    vec![format!("{n} codes, made with count {count}")],
                ));
            }
        }
    }

    // made with a text filter: only some of the value set
    let text = string(request, "filter").filter(|_| expand);
    if let Some(made) = stored.get("filter").map(|v| &v[0]) {
        let same = text.is_some_and(|t| t.trim().to_lowercase() == made.trim().to_lowercase());
        if !same {
            return Some((
                "VALUESET_STORED_EXPANSION_PARAMETER",
                vec![
                    "filter".into(),
                    made.clone(),
                    text.unwrap_or_default().into(),
                ],
            ));
        }
    }

    // made with a narrower selection than the request wants
    for name in ["activeOnly", "excludeNotForUI", "excludePostCoordinated"] {
        if stored_flag(name) && !flag(request, name) {
            return Some((
                "VALUESET_STORED_EXPANSION_PARAMETER",
                vec![name.into(), "true".into(), "false".into()],
            ));
        }
    }

    // the code system versions it was made from
    for p in list(request, "parameter") {
        let Some(name) = field(p, "name").filter(|n| {
            matches!(
                *n,
                "system-version" | "force-system-version" | "check-system-version"
            )
        }) else {
            continue;
        };
        let Some((system, version)) = typed(p)
            .and_then(|(_, v)| v.as_str())
            .and_then(|v| v.split_once('|'))
            .filter(|(s, v)| !s.is_empty() && !v.is_empty())
        else {
            continue;
        };
        // a rule about a code system the stored expansion has nothing from (a context's
        // SNOMED CT system-version on a value set of LOINC codes) does not apply
        if !uses_system(expansion, &stored, system) {
            continue;
        }
        // a default: the value set says which version, so it does not apply
        if name == "system-version" && compose_fixes_version(vs, system) {
            continue;
        }
        let used = versions_used(expansion, &stored, system);
        if used.is_empty()
            || used.iter().any(|u| {
                u != version
                    && !view.version_matches(system, version, u)
                    && !version_search_matches(version, u)
            })
        {
            let used = if used.is_empty() {
                "(none recorded)".to_owned()
            } else {
                used.join(", ")
            };
            return Some((
                "VALUESET_STORED_EXPANSION_VERSION",
                vec![used, system.into(), version.into(), name.into()],
            ));
        }
    }

    if !expand {
        // a validation checks displays against the code system: the rest does not matter
        return None;
    }

    // the display language: a request for the language it is in (by default the value set's,
    // else the default, English) matches
    let requested = string(request, "displayLanguage")
        .or_else(|| string(request, "__Accept-Language"))
        .and_then(preferred_language);
    if let Some(preferred) = requested.filter(|p| *p != "*") {
        let made = stored
            .get("displayLanguage")
            .map(|v| v[0].as_str())
            .or_else(|| field(vs, "language"))
            .unwrap_or("");
        let first = made
            .split(',')
            .next()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if !matches_for_display(first, preferred) && !matches_for_display(preferred, first) {
            return Some((
                "VALUESET_STORED_EXPANSION_PARAMETER",
                vec![
                    "displayLanguage".into(),
                    if first.is_empty() {
                        "(none: the default, en)".into()
                    } else {
                        first.into()
                    },
                    preferred.into(),
                ],
            ));
        }
    }

    // designations
    if flag(request, "includeDesignations") && !stored_flag("includeDesignations") {
        return Some((
            "VALUESET_STORED_EXPANSION_PARAMETER",
            vec!["includeDesignations".into(), "false".into(), "true".into()],
        ));
    }
    let made_designations = stored.get("designation").cloned().unwrap_or_default();
    for d in values(request, "designation").filter_map(Value::as_str) {
        if !made_designations.iter().any(|m| m == d) {
            return Some((
                "VALUESET_STORED_EXPANSION_MISSING",
                vec!["designation".into(), d.into()],
            ));
        }
    }

    // properties: each one asked for must be one it has (by code or uri); `*` is all of them,
    // which it cannot be said to have unless it was made that way
    let made_properties = stored.get("property").cloned().unwrap_or_default();
    for p in values(request, "property").filter_map(Value::as_str) {
        if made_properties.iter().any(|m| m == p || m == "*") {
            continue;
        }
        let declared = declarations
            .iter()
            .any(|(code, d)| code == p || field(d, "uri") == Some(p));
        if p == "*" || !declared {
            return Some((
                "VALUESET_STORED_EXPANSION_MISSING",
                vec!["property".into(), p.into()],
            ));
        }
    }

    // the supplements: each one the request (or the value set) uses must have been used
    let used = stored.get("used-supplement").cloned().unwrap_or_default();
    let mut wanted: Vec<&str> = vec![];
    for s in values(request, "useSupplement").filter_map(Value::as_str) {
        if !wanted.contains(&s) {
            wanted.push(s);
        }
    }
    for e in list(vs, "extension") {
        if field(e, "url") == Some(SUPPLEMENT_EXTENSION)
            && let Some(s) = field(e, "valueCanonical").or_else(|| field(e, "valueUri"))
            && !wanted.contains(&s)
        {
            wanted.push(s);
        }
    }
    for s in wanted {
        let url = s.split('|').next().unwrap_or(s);
        let found = used
            .iter()
            .any(|u| u == s || (!s.contains('|') && u.split('|').next() == Some(url)));
        if !found {
            return Some((
                "VALUESET_STORED_EXPANSION_MISSING",
                vec!["supplement".into(), s.into()],
            ));
        }
    }
    None
}

const SUPPLEMENT_EXTENSION: &str = "http://hl7.org/fhir/StructureDefinition/valueset-supplement";

/// The language a request prefers: the first of its languages by quality (tx/library
/// languages.js Languages, sorted by quality), as written.
fn preferred_language(languages: &str) -> Option<&str> {
    let mut best: Option<(&str, f32)> = None;
    for entry in languages.split(',') {
        let mut parts = entry.split(';');
        let tag = parts.next().unwrap_or("").trim();
        if tag.is_empty() {
            continue;
        }
        let quality = parts
            .find_map(|p| p.trim().strip_prefix("q="))
            .and_then(|q| q.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        if best.is_none_or(|(_, q)| quality > q) {
            best = Some((tag, quality));
        }
    }
    best.map(|(tag, _)| tag)
}

/// The subtags of a language tag FHIRsmith compares for display: language, script, region,
/// variant (tx/library languages.js `_parse`).
struct Tag {
    language: String,
    script: String,
    region: String,
    variant: String,
}

fn parse_tag(code: &str) -> Tag {
    let mut tag = Tag {
        language: String::new(),
        script: String::new(),
        region: String::new(),
        variant: String::new(),
    };
    let mut parts = code.split(['-', '_']).filter(|p| !p.is_empty());
    if let Some(first) = parts.next() {
        tag.language = first.to_ascii_lowercase();
    }
    for part in parts {
        let alpha = part.chars().all(|c| c.is_ascii_alphabetic());
        let digits = part.chars().all(|c| c.is_ascii_digit());
        if part.len() == 1 {
            break; // an extension or private use: not compared
        } else if tag.script.is_empty() && tag.region.is_empty() && part.len() == 4 && alpha {
            tag.script = part.to_ascii_lowercase();
        } else if tag.region.is_empty()
            && ((part.len() == 2 && alpha) || (part.len() == 3 && digits))
        {
            tag.region = part.to_ascii_uppercase();
        } else if tag.variant.is_empty() {
            tag.variant = part.to_ascii_lowercase();
        }
    }
    tag
}

/// Whether a display in language `this` serves a request for `other` (tx/library languages.js
/// `matchesForDisplay`): no language matches only `en` or `en-US`; otherwise the languages
/// are the same, and each of script, region and variant that `other` states is the same.
fn matches_for_display(this: &str, other: &str) -> bool {
    let (a, b) = (parse_tag(this), parse_tag(other));
    if a.language.is_empty() {
        return other == "en" || other == "en-US";
    }
    if b.language.is_empty() {
        return this == "en" || this == "en-US";
    }
    a.language == b.language
        && (b.script.is_empty() || a.script == b.script)
        && (b.region.is_empty() || a.region == b.region)
        && (b.variant.is_empty() || a.variant == b.variant)
}

/// Whether a stored code-system version `candidate` matches a requested version `criteria`
/// by version format, matching FHIRsmith's `VersionUtilities.versionSearchMatches(criteria,
/// candidate, null)` (for example a SNOMED CT edition URI matching any version of that
/// edition even when the edition is not installed on this server).
fn version_search_matches(criteria: &str, candidate: &str) -> bool {
    if criteria.is_empty() || criteria == candidate {
        return true;
    }
    if candidate.is_empty() {
        return false;
    }
    // Plain integer: exact match only (already checked above).
    if candidate.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    // Plain numeric 3-part semver (`major.minor.patch`): wildcard component match.
    let cand_parts: Vec<&str> = candidate.split('.').collect();
    if cand_parts.len() == 3
        && cand_parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return semver_search_matches(criteria, [cand_parts[0], cand_parts[1], cand_parts[2]]);
    }
    // Date, natural, alpha, or URI-structured versions (SNOMED CT editions): prefix match.
    candidate.starts_with(criteria)
}

fn semver_search_matches(criteria: &str, candidate: [&str; 3]) -> bool {
    let (pattern, ends_with_q) = match criteria.strip_suffix('?') {
        Some(p) => (p, true),
        None => (criteria, false),
    };
    // Candidate has no prerelease/build label (3 numeric parts); a criteria with `-` or `+`
    // cannot match it.
    if pattern.is_empty() || pattern.contains(['-', '+']) {
        return false;
    }
    let parts: Vec<&str> = pattern.split('.').collect();
    if !(2..=3).contains(&parts.len()) {
        return false;
    }
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_wild = |s: &str| matches!(s, "x" | "X" | "*");
    if !is_digits(parts[0]) || parts[0] != candidate[0] {
        return false;
    }
    if !(is_digits(parts[1]) || is_wild(parts[1]))
        || (!is_wild(parts[1]) && parts[1] != candidate[1])
    {
        return false;
    }
    match parts.get(2).copied() {
        None => ends_with_q,
        Some(patch) => {
            (is_digits(patch) || is_wild(patch)) && (is_wild(patch) || patch == candidate[2])
        }
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn version_search_matches_by_format() {
        // SNOMED CT edition URI matches any version of that edition, not another edition.
        let au = "http://snomed.info/sct/32506021000036107";
        let au_ver = "http://snomed.info/sct/32506021000036107/version/20261130";
        let intl = "http://snomed.info/sct/900000000000207008";
        assert!(version_search_matches(au, au_ver));
        assert!(!version_search_matches(intl, au_ver));
        // SemVer wildcard matching.
        assert!(version_search_matches("1.2.x", "1.2.3"));
        assert!(version_search_matches("1.X.*", "1.2.3"));
        assert!(version_search_matches("1.2?", "1.2.3"));
        assert!(!version_search_matches("1.2", "1.2.3"));
        assert!(!version_search_matches("1.3.x", "1.2.3"));
        // Plain integer versions match only exactly.
        assert!(version_search_matches("10", "10"));
        assert!(!version_search_matches("1", "10"));
        // Date and prefix-structured versions match by prefix.
        assert!(version_search_matches("2024", "2024-01-01"));
        assert!(version_search_matches("2.8", "2.83"));
    }

    #[test]
    fn display_language_matching_follows_fhirsmith() {
        // no language: the default, English
        assert!(matches_for_display("", "en"));
        assert!(matches_for_display("", "en-US"));
        assert!(!matches_for_display("", "de"));
        // a more specific display serves a less specific request, and the converse is the
        // caller's second test
        assert!(matches_for_display("en-US", "en"));
        assert!(!matches_for_display("en", "en-US"));
        assert!(!matches_for_display("de", "en"));
        assert!(matches_for_display("de", "de"));
    }

    #[test]
    fn preferred_language_is_the_first_by_quality() {
        assert_eq!(preferred_language("de;q=0.5, fr"), Some("fr"));
        assert_eq!(preferred_language("en-US,en;q=0.9"), Some("en-US"));
        assert_eq!(preferred_language(""), None);
    }

    #[test]
    fn a_page_of_an_expansion_is_partial() {
        let expansion = json!({"total": 10, "contains": [
            {"code": "a"}, {"code": "b", "contains": [{"code": "b1"}]}
        ]});
        assert_eq!(count_codes(&expansion), 3);
        // an entry that only groups others is no code
        let grouped = json!({"contains": [{"display": "All", "abstract": true, "contains": [
            {"code": "a"}, {"code": "b"}
        ]}]});
        assert_eq!(count_codes(&grouped), 2);
        let pinned = json!({"compose": {"include": [{"system": "s", "version": "1"}]}});
        assert!(compose_fixes_version(&pinned, "s"));
        assert!(!compose_fixes_version(&pinned, "t"));
        let open =
            json!({"compose": {"include": [{"system": "s", "version": "1"}, {"system": "s"}]}});
        assert!(!compose_fixes_version(&open, "s"));
    }
}
