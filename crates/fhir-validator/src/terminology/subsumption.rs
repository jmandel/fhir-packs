//! Whether one concept includes another, from the hierarchy of a complete code system.

use crate::json::Node;
use crate::message::Severity;
use crate::msg;
use crate::terminology::java;
use crate::terminology::model::{unknown_rules, url, CodeSystem, Coding, Content, Rule};
use crate::terminology::result::{ErrorClass, Issue};
use crate::terminology::service::Terminology;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Equivalent,
    Subsumes,
    SubsumedBy,
    NotSubsumed,
}

impl Relation {
    pub fn code(self) -> &'static str {
        match self {
            Relation::Equivalent => "equivalent",
            Relation::Subsumes => "subsumes",
            Relation::SubsumedBy => "subsumed-by",
            Relation::NotSubsumed => "not-subsumed",
        }
    }

    pub fn is_subsuming(self) -> bool {
        matches!(self, Relation::Equivalent | Relation::Subsumes)
    }
}

/// Why the relation of two concepts cannot be told.
#[derive(Debug)]
pub struct Undecided {
    pub issue: Issue,
    pub class: ErrorClass,
}

/// How `a` relates to `b`. The paths name the two in issues.
pub fn relation(
    tx: &Terminology,
    a: &Coding,
    b: &Coding,
    path_a: &str,
    path_b: &str,
) -> Result<Relation, Undecided> {
    let fail = |code, tx_code: Option<&str>, path: Option<&str>, class, id: &str, text: String| {
        let issue = Issue::new(Severity::Error, code, text).at(path.map(str::to_string)).id(id);
        let issue = match tx_code {
            Some(c) => issue.tx(c),
            None => issue,
        };
        Err(Undecided { issue, class })
    };
    let bad = Some("invalid-data");
    for (c, path) in [(a, path_a), (b, path_b)] {
        let place = Some(path);
        if c.system.is_none() {
            let id = "SUBSUMPTION_NO_SYSTEM";
            return fail("invalid", bad, place, ErrorClass::Processing, id, msg!(id, path));
        }
        if c.code.is_none() {
            let id = "SUBSUMPTION_NO_CODE";
            return fail("required", bad, place, ErrorClass::Processing, id, msg!(id, path));
        }
    }
    let own = |s: &Option<String>| s.clone().unwrap_or_default();
    let (system, other) = (own(&a.system), own(&b.system));
    if system != other {
        let id = "SUBSUMPTION_SYSTEM_MISMATCH";
        let text = msg!(id, system, other);
        return fail("invalid", bad, Some(path_b), ErrorClass::Processing, id, text);
    }
    if let (Some(x), Some(y)) = (&a.version, &b.version) {
        if x != y {
            let id = "SUBSUMPTION_VERSION_MISMATCH";
            let text = msg!(id, system, x, y);
            return fail("invalid", bad, Some(path_b), ErrorClass::Processing, id, text);
        }
    }
    let version = a.version.as_deref().or(b.version.as_deref());
    let Some(cs) = tx.fetch_code_system(&system, Rule::Default, version, None) else {
        let missing = Some("not-found");
        return match version {
            None => {
                let id = "SUBSUMPTION_CS_NOT_FOUND";
                let class = ErrorClass::CodeSystemUnsupported;
                fail("not-found", missing, None, class, id, msg!(id, system))
            }
            Some(v) => {
                let id = "SUBSUMPTION_CS_NOT_FOUND_VERSION";
                let class = ErrorClass::CodeSystemUnsupportedVersion;
                fail("not-found", missing, None, class, id, msg!(id, system, v))
            }
        };
    };
    let name = cs.versioned_url();
    if let Some(rules) = cs.node.as_deref().and_then(|n: &Node| unknown_rules(n)) {
        let id = "CODESYSTEM_IMPLICIT_RULES_UNKNOWN";
        let place = Some("CodeSystem.implicitRules");
        let text = msg!(id, name, rules);
        return fail("business-rule", None, place, ErrorClass::Processing, id, text);
    }
    if let Some(m) = cs.modifier() {
        let id = "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN";
        let text = msg!(id, name, &m.path, &m.urls);
        return fail("business-rule", None, Some(&m.path), ErrorClass::Processing, id, text);
    }
    if cs.content != Some(Content::Complete) {
        let id = "SUBSUMPTION_CS_NOT_COMPLETE";
        let text = msg!(id, name, cs.content.map_or("(none)", Content::code));
        return fail("not-supported", None, None, ErrorClass::CodeSystemUnsupported, id, text);
    }
    if let Some(m) = cs.hierarchy_meaning.as_ref().filter(|m| *m != "is-a") {
        let id = "SUBSUMPTION_CS_HIERARCHY_MEANING";
        let class = ErrorClass::CodeSystemUnsupported;
        return fail("not-supported", Some("not-supported"), None, class, id, msg!(id, name, m));
    }
    let find = |c: &Coding| {
        let code = own(&c.code);
        // Unlike elsewhere, a code system has to say that it ignores case.
        let ignore_case = cs.case_sensitive == Some(false);
        let found = cs.find(&code).or_else(|| cs.find_any_case(&code).filter(|_| ignore_case));
        found.and_then(|i| cs.concepts[i].code.clone()).ok_or(code)
    };
    let unknown = |code: String, path: &str| {
        let (id, text) = match cs.shown_version() {
            Some(v) => ("Unknown_Code_in_Version", msg!("Unknown_Code_in_Version", code, cs.url(), v)),
            None => ("Unknown_Code_in", msg!("Unknown_Code_in", code, cs.url())),
        };
        fail("code-invalid", Some("invalid-code"), Some(path), ErrorClass::Processing, id, text)
    };
    let a = match find(a) {
        Ok(code) => code,
        Err(code) => return unknown(code, path_a),
    };
    let b = match find(b) {
        Ok(code) => code,
        Err(code) => return unknown(code, path_b),
    };
    if a == b {
        return Ok(Relation::Equivalent);
    }
    let parents = parents(&cs);
    Ok(if has_ancestor(&parents, &b, &a) {
        Relation::Subsumes
    } else if has_ancestor(&parents, &a, &b) {
        Relation::SubsumedBy
    } else {
        Relation::NotSubsumed
    })
}

/// The parents of each code, from nesting and from parent and child properties.
fn parents(cs: &CodeSystem) -> HashMap<&str, Vec<&str>> {
    let codes = |name: &str, fallbacks: &[&'static str]| -> Vec<String> {
        let uri = format!("{}{name}", url::CONCEPT_PROPERTIES);
        let declared = cs.properties.iter().filter(|p| p.uri.as_deref() == Some(&uri));
        let declared: Vec<String> = declared.filter_map(|p| p.code.clone()).collect();
        if declared.is_empty() {
            return fallbacks.iter().map(|f| f.to_string()).collect();
        }
        declared
    };
    // Old releases of HL7 terminology use subsumedBy without declaring it.
    let up = codes("parent", &["parent", "subsumedBy"]);
    let down = codes("child", &["child"]);
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut add = |code, parent| {
        if code != parent {
            parents.entry(code).or_default().push(parent);
        }
    };
    // What is in a concept without a code belongs to the concept around that. A concept comes before what is in it.
    let mut around: Vec<Option<&str>> = vec![None; cs.concepts.len()];
    for (i, c) in cs.concepts.iter().enumerate() {
        let own = c.code.as_deref().or(around[i]);
        for child in &c.children {
            around[*child] = own;
        }
        let Some(code) = c.code.as_deref() else { continue };
        if let Some(parent) = around[i] {
            add(code, parent);
        }
        for p in &c.properties {
            let Some(value) = p.text().filter(|v| !v.is_empty()) else { continue };
            let is_one_of = |list: &[String]| list.iter().any(|x| p.is(x));
            if is_one_of(&up) {
                add(code, value);
            } else if is_one_of(&down) {
                add(value, code);
            }
        }
    }
    parents
}

fn has_ancestor(parents: &HashMap<&str, Vec<&str>>, code: &str, ancestor: &str) -> bool {
    let mut seen = HashSet::new();
    let mut queue = vec![code];
    while let Some(c) = queue.pop() {
        if !seen.insert(c) {
            continue;
        }
        for p in parents.get(c).into_iter().flatten() {
            if java::compare(p, ancestor).is_eq() {
                return true;
            }
            queue.push(p);
        }
    }
    false
}
