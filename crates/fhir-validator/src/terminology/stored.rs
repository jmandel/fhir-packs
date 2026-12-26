//! Whether an expansion stored in a value set can answer a request (Java's
//! `StoredExpansionChecker`).

use crate::characters::JavaText;
use crate::terminology::failure::Failure;
use crate::terminology::java::split;
use crate::terminology::model::{url, Contains, Expansion, ValueSet};
use crate::terminology::parameters::Parameters;
use crate::terminology::process::Process;

/// Why it cannot: a message id, and its arguments after the value set's name.
pub struct Problem(pub &'static str, pub Vec<String>);

const PARTIAL: &str = "VALUESET_STORED_EXPANSION_PARTIAL";
const PARAMETER: &str = "VALUESET_STORED_EXPANSION_PARAMETER";
const MISSING: &str = "VALUESET_STORED_EXPANSION_MISSING";

/// How a value set is named in these messages.
pub fn label(vs: &ValueSet) -> String {
    match (&vs.meta.url, &vs.meta.id) {
        (Some(_), _) => vs.versioned_url(),
        (None, Some(id)) => id.clone(),
        _ => "in the request".into(),
    }
}

fn first_language(list: &str) -> &str {
    let first = |s, separator| split(s, separator).first().copied().unwrap_or_default();
    first(first(list, ','), ';').java_trim()
}

fn count_codes(list: &[Contains]) -> i64 {
    list.iter().map(|c| c.has_code as i64 + count_codes(&c.contains)).sum()
}

fn all<'a>(list: &'a [Contains], out: &mut Vec<&'a Contains>) {
    for c in list {
        out.push(c);
        all(&c.contains, out);
    }
}

/// The code systems the expansion says it used, as `url` or `url|version`.
fn systems_used(e: &Expansion) -> impl Iterator<Item = &str> {
    e.parameter("used-codesystem").chain(e.parameter("version"))
}

/// `active_only` is what the caller's options ask for, besides the parameters. Validating a code
/// only needs the expansion to have the right members; `expand` needs all of it to be right.
pub fn problem(
    process: &Process,
    vs: &ValueSet,
    request: &Parameters,
    active_only: bool,
    expand: bool,
) -> Result<Option<Problem>, Failure> {
    let Some(e) = &vs.expansion else { return Ok(None) };
    let stored = |name: &'static str| e.parameter(name).next();
    let number = |name| stored(name).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let problem = |id, args: &[&str]| {
        Ok(Some(Problem(id, args.iter().map(|a| a.to_string()).collect())))
    };

    let codes = count_codes(&e.contains);
    let check = |name, class: &str| match e.without_value.contains(&name) {
        true => Err(Failure::Other(format!("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"org.hl7.fhir.model.core.{class}.getValue()\" is null"))),
        false => Ok(()),
    };
    check("offset", "IntegerType")?;
    let offset = e.offset.unwrap_or_else(|| number("offset"));
    if offset > 0 {
        return problem(PARTIAL, &[&format!("offset {offset}")]);
    }
    check("total", "IntegerType")?;
    if let Some(total) = e.total {
        if total > codes {
            return problem(PARTIAL, &[&format!("{codes} of {total} codes")]);
        }
    } else {
        let count = number("count");
        if count > 0 && codes >= count {
            return problem(PARTIAL, &[&format!("{codes} codes, made with count {count}")]);
        }
    }

    // The last value of a parameter counts for the request, the first for the expansion.
    let asked = |name: &'static str| request.named(name).filter_map(|p| p.text()).last();
    if let Some(filter) = stored("filter") {
        let wanted = asked("filter").filter(|_| expand);
        let same = |w: &str| crate::terminology::java::eq_ignore_case(w.java_trim(), filter.java_trim());
        if !wanted.is_some_and(same) {
            return problem(PARAMETER, &["filter", filter, wanted.unwrap_or("")]);
        }
    }
    for name in ["activeOnly", "excludeNotForUI", "excludePostCoordinated"] {
        let wanted = asked(name) == Some("true") || (name == "activeOnly" && active_only);
        if stored(name) == Some("true") && !wanted {
            return problem(PARAMETER, &[name, "true", "false"]);
        }
    }

    let mut codes = Vec::new();
    all(&e.contains, &mut codes);
    for p in request.iter() {
        let rule = p.name.as_str();
        if !matches!(rule, "system-version" | "force-system-version" | "check-system-version") {
            continue;
        }
        let Some((system, version)) = p.text().and_then(|t| t.split_once('|')) else { continue };
        let of_system = |u: &&str| u.split('|').next() == Some(system);
        let uses = systems_used(e).any(|u| of_system(&u))
            || codes.iter().any(|c| c.system.as_deref() == Some(system));
        let mut includes = vs.includes().iter().filter(|i| i.is_for(system)).peekable();
        let fixed = includes.peek().is_some() && includes.all(|i| i.version.is_some());
        if !uses || (rule == "system-version" && fixed) {
            continue;
        }
        let mut used: Vec<&str> = Vec::new();
        let stated = systems_used(e).filter(of_system).filter_map(|u| Some(u.split_once('|')?.1));
        let listed = codes.iter().filter(|c| c.system.as_deref() == Some(system));
        for v in stated.chain(listed.filter_map(|c| c.version.as_deref())) {
            if !used.contains(&v) {
                used.push(v);
            }
        }
        let mut matches = !used.is_empty();
        for v in &used {
            matches = matches && (*v == version || process.version_matches(system, Some(v), version)?);
        }
        if !matches {
            let used = if used.is_empty() { "(none recorded)".into() } else { used.join(", ") };
            let args = [&*used, system, version, rule];
            return problem("VALUESET_STORED_EXPANSION_VERSION", &args);
        }
    }
    if !expand {
        return Ok(None);
    }

    let language = asked("displayLanguage").map(first_language);
    if let Some(wanted) = language.filter(|l| !l.is_empty() && *l != "*") {
        let made_in = stored("displayLanguage").or(vs.meta.language.as_deref()).unwrap_or("");
        let made_in = first_language(made_in);
        let effective = if made_in.is_empty() { "en" } else { made_in };
        let primary = |l: &str| l.split('-').next().unwrap_or(l).to_lowercase();
        if primary(effective) != primary(wanted) {
            let made_in = if made_in.is_empty() { "(none: the default, en)" } else { made_in };
            return problem(PARAMETER, &["displayLanguage", made_in, wanted]);
        }
    }
    if asked("includeDesignations") == Some("true") && stored("includeDesignations") != Some("true") {
        return problem(PARAMETER, &["includeDesignations", "false", "true"]);
    }
    for d in request.named("designation").filter_map(|p| p.text()) {
        if !e.parameter("designation").any(|s| s == d) {
            return problem(MISSING, &["designation", d]);
        }
    }
    for p in request.named("property").filter_map(|p| p.text()) {
        if e.parameter("property").any(|s| s == p || s == "*") {
            continue;
        }
        let is = |v: &Option<String>| v.as_deref() == Some(p);
        if p == "*" || !e.properties.iter().any(|d| is(&d.code) || is(&d.uri)) {
            return problem(MISSING, &["property", p]);
        }
    }
    let wanted = request.named("useSupplement").filter_map(|p| p.text());
    let needed = vs.supplements.iter().map(|s| s.url.as_str());
    for s in wanted.chain(needed) {
        let base = |u: &str| u.split('|').next().unwrap_or(u).to_string();
        let found = e
            .parameter("used-supplement")
            .any(|u| u == s || (base(u) == s && !s.contains('|')));
        if !found {
            return problem(MISSING, &["supplement", s]);
        }
    }
    Ok(None)
}

/// Whether a text filter selects a code: each of its words starts a word of one name, or the code
/// starts with the filter.
pub fn passes_filter<'a>(
    filter: Option<&str>,
    code: Option<&str>,
    names: impl IntoIterator<Item = &'a str>,
) -> bool {
    let Some(filter) = filter.filter(|f| !f.is_empty()) else { return true };
    let filter = filter.to_lowercase();
    if code.is_some_and(|c| c.to_lowercase().starts_with(filter.java_trim())) {
        return true;
    }
    let words = |s: &str| -> Vec<String> {
        let parts = s.split(|c: char| !(c.is_alphabetic() || c.is_numeric()));
        parts.filter(|w| !w.is_empty()).map(str::to_string).collect()
    };
    let wanted = words(&filter);
    !wanted.is_empty()
        && names.into_iter().any(|n| {
            let words = words(&n.to_lowercase());
            wanted.iter().all(|w| words.iter().any(|x| x.starts_with(w)))
        })
}

/// Whether a stored code passes the filter of a request.
pub fn stored_code_passes(filter: Option<&str>, c: &Contains) -> bool {
    let designations = c.designations.iter().filter_map(|d| d.value.as_deref());
    passes_filter(filter, c.code.as_deref(), c.display.as_deref().into_iter().chain(designations))
}

/// Whether an expansion failed because a stored expansion could not answer.
pub fn is_refusal(id: Option<&str>) -> bool {
    id.is_some_and(|i| i.starts_with("VALUESET_STORED_EXPANSION_"))
}

/// The extension that marks a truncated expansion.
pub fn is_too_costly(e: &crate::json::Node) -> bool {
    e.str_at("url") == Some(url::TOO_COSTLY)
}
