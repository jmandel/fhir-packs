//! Decisions left to the application: what to do about references, which messages to suppress, and
//! where to find things that are not at hand.

use super::Result;
use crate::context::{Context, Resource};
use crate::element::Tree;
use crate::fhirpath::regex::Pattern;
use crate::i18n::Arg;
use crate::json::Node;
use crate::package::PackageInfo;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

/// How much to check about the target of a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferencePolicy {
    Ignore,
    CheckTypeIfExists,
    CheckExists,
    CheckExistsAndType,
    CheckValid,
}

impl ReferencePolicy {
    /// By the name Java gives it.
    pub fn from_name(name: &str) -> Option<ReferencePolicy> {
        use ReferencePolicy::*;
        Some(match name {
            "IGNORE" => Ignore,
            "CHECK_TYPE_IF_EXISTS" => CheckTypeIfExists,
            "CHECK_EXISTS" => CheckExists,
            "CHECK_EXISTS_AND_TYPE" => CheckExistsAndType,
            "CHECK_VALID" => CheckValid,
            _ => return None,
        })
    }

    pub fn checks_existence(self) -> bool {
        self != ReferencePolicy::Ignore
    }

    pub fn checks_type(self) -> bool {
        !matches!(self, ReferencePolicy::Ignore | ReferencePolicy::CheckExists)
    }
}

/// Where the target of a reference is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Contained,
    Internal,
    External,
}

impl Destination {
    pub fn code(self) -> &'static str {
        match self {
            Destination::Contained => "contained",
            Destination::Internal => "internal",
            Destination::External => "external",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainedPolicy {
    Ignore,
    CheckType,
    CheckValid,
}

/// Checks of whole code systems and value sets that an application can turn off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialRule {
    CodeSystemMetadata,
    CodeSystemSupplement,
    CodeSystemValueSet,
    CodeSystemProperty,
    CodeSystemDesignation,
    ValueSetMetadata,
    ValueSetSystem,
    ValueSetImport,
}

pub trait Advisor {
    fn is_suppressed(&self, _path: &str, _id: &str, _args: &[Arg]) -> bool {
        false
    }

    fn reference_policy(&self, _path: &str, _url: &str, _to: Destination) -> ReferencePolicy {
        ReferencePolicy::CheckValid
    }

    fn contained_policy(&self, _path: &str) -> ContainedPolicy {
        ContainedPolicy::CheckValid
    }

    /// Stands for dates that are relative to now, in messages.
    fn relative_date_placeholder(&self) -> Option<&str> {
        None
    }

    fn applies(&self, _rule: SpecialRule, _path: &str) -> bool {
        true
    }
}

/// Java's `BasePolicyAdvisorForFullValidation`.
pub struct Standard {
    pub references: ReferencePolicy,
    /// References starting with one of these are checked in any case.
    pub check_references_to: Vec<String>,
}

impl Default for Standard {
    fn default() -> Standard {
        Standard { references: ReferencePolicy::CheckValid, check_references_to: Vec::new() }
    }
}

impl Advisor for Standard {
    fn reference_policy(&self, _path: &str, url: &str, _to: Destination) -> ReferencePolicy {
        let url = url.replace("https://", "http://");
        match self.check_references_to.iter().any(|u| url.starts_with(u)) {
            true => ReferencePolicy::CheckValid,
            false => self.references,
        }
    }
}

struct Suppression {
    id: String,
    /// Path segments, or a pattern for the whole path. Absent if the rule applies everywhere.
    path: Option<PathRule>,
}

enum PathRule {
    Segments(Vec<String>),
    Pattern(Pattern),
}

/// Suppresses the messages listed in a file, as Java's `JsonDrivenPolicyAdvisor` and
/// `TextDrivenPolicyAdvisor` do, and leaves other decisions to another advisor.
pub struct Suppressions {
    rules: Vec<Suppression>,
    base: Rc<dyn Advisor>,
}

impl Suppressions {
    /// Reads rules of the form `id`, `id@path` or `id@^regex`.
    fn new(rules: impl Iterator<Item = String>, base: Rc<dyn Advisor>) -> std::result::Result<Suppressions, String> {
        let read = |rule: String| {
            let (id, path) = match rule.split_once('@') {
                None => return Ok(Suppression { id: rule, path: None }),
                Some((id, path)) => (id.to_string(), path),
            };
            let path = match path.strip_prefix('^') {
                Some(regex) => PathRule::Pattern(Pattern::new(regex).map_err(|e| e.to_string())?),
                None => PathRule::Segments(path.split('.').map(str::to_string).collect()),
            };
            Ok(Suppression { id, path: Some(path) })
        };
        Ok(Suppressions { rules: rules.map(read).collect::<std::result::Result<_, String>>()?, base })
    }

    pub fn from_json(source: &Node, base: Rc<dyn Advisor>) -> std::result::Result<Suppressions, String> {
        let rules = source.list("suppress").iter().filter_map(|n| n.as_str().map(str::to_string));
        Suppressions::new(rules, base)
    }

    /// Lines starting with `-` are rules.
    pub fn from_text(source: &str, base: Rc<dyn Advisor>) -> std::result::Result<Suppressions, String> {
        let rules = source.lines().filter_map(|l| Some(l.trim().strip_prefix('-')?.trim().to_string()));
        Suppressions::new(rules, base)
    }
}

fn id_matches(rule: &str, id: &str) -> bool {
    match rule.strip_suffix('*') {
        Some(prefix) => {
            let start: String = id.chars().take(prefix.chars().count()).collect();
            prefix.eq_ignore_ascii_case(&start)
        }
        None => rule.eq_ignore_ascii_case(id),
    }
}

fn path_matches(rule: &[String], path: &[&str]) -> bool {
    let segment = |rule: &str, actual: &str| {
        let bare = if rule.contains('[') { actual } else { actual.split('[').next().unwrap_or(actual) };
        rule == "*" || rule == bare
    };
    rule.len() <= path.len()
        && rule.iter().zip(path).all(|(r, p)| segment(r, p))
        && (path.len() == rule.len() || rule.last().is_some_and(|r| r == "*"))
}

impl Advisor for Suppressions {
    fn is_suppressed(&self, path: &str, id: &str, args: &[Arg]) -> bool {
        let steps: Vec<&str> = path.split('.').collect();
        let matches = |r: &Suppression| {
            id_matches(&r.id, id)
                && match &r.path {
                    None => true,
                    Some(PathRule::Segments(s)) => path_matches(s, &steps),
                    Some(PathRule::Pattern(p)) => p.matches(path) == Ok(true),
                }
        };
        self.rules.iter().any(matches) || self.base.is_suppressed(path, id, args)
    }

    fn reference_policy(&self, path: &str, url: &str, to: Destination) -> ReferencePolicy {
        self.base.reference_policy(path, url, to)
    }

    fn contained_policy(&self, path: &str) -> ContainedPolicy {
        self.base.contained_policy(path)
    }

    // Java does not pass on the last two, so the application's answers are lost.
}

/// Finds what is not in the content or the loaded packages. An `Err` is what Java reports as an
/// exception.
pub trait Fetcher {
    /// A resource that a reference points to.
    fn fetch(&self, _context: &Context, _url: &str) -> Result<Option<Arc<Tree>>> {
        Ok(None)
    }

    /// Whether a URL can be resolved.
    fn resolves(&self, context: &Context, url: &str, type_name: &str) -> Result<bool>;

    /// Whether to look for profiles that are not loaded.
    fn fetches_canonicals(&self, _url: &str) -> bool {
        false
    }

    fn fetch_canonical(&self, _context: &Context, _url: &str) -> Result<Option<Resource>> {
        Ok(None)
    }

    /// Versions of a canonical resource that exist. One that was found twice is listed twice.
    fn canonical_versions(&self, _context: &Context, _url: &str) -> Vec<String> {
        Vec::new()
    }

    /// Types that HL7 has approved as additional resources, if its list can be read.
    fn additional_resources(&self) -> Option<BTreeSet<String>> {
        None
    }

    /// The content at a web address.
    fn fetch_raw(&self, url: &str) -> Result<Vec<u8>>;
}

/// One fetcher for several validators.
impl<T: Fetcher> Fetcher for Arc<T> {
    fn fetch(&self, context: &Context, url: &str) -> Result<Option<Arc<Tree>>> {
        (**self).fetch(context, url)
    }

    fn resolves(&self, context: &Context, url: &str, type_name: &str) -> Result<bool> {
        (**self).resolves(context, url, type_name)
    }

    fn fetches_canonicals(&self, url: &str) -> bool {
        (**self).fetches_canonicals(url)
    }

    fn fetch_canonical(&self, context: &Context, url: &str) -> Result<Option<Resource>> {
        (**self).fetch_canonical(context, url)
    }

    fn canonical_versions(&self, context: &Context, url: &str) -> Vec<String> {
        (**self).canonical_versions(context, url)
    }

    fn additional_resources(&self) -> Option<BTreeSet<String>> {
        (**self).additional_resources()
    }

    fn fetch_raw(&self, url: &str) -> Result<Vec<u8>> {
        (**self).fetch_raw(url)
    }
}

/// What HL7's registries have, and packages that are not loaded. Java looks for these by itself,
/// whether or not it has a fetcher.
pub trait Packages: Send + Sync {
    /// The id of the package with a canonical URL. Several can have the same, and Java takes any of those at hand. Here that is
    /// the expected one if it is among them.
    fn id_of(&self, url: &str, expected: Option<&str>) -> Result<Option<String>>;

    /// The canonical URL of a package.
    fn url_of(&self, id: &str) -> Result<Option<String>>;

    fn package(&self, id: &str, version: &str) -> Result<Option<PackageInfo>>;

    /// The latest version of a package that is not a draft, by the main registry; without an answer from it, the
    /// latest one at hand.
    fn latest_release(&self, _id: &str) -> Option<String> {
        None
    }

    /// The definitions of a published version of FHIR, such as `4.3`.
    fn core(&self, version: &str) -> Result<Arc<Context>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_by_id_and_path() {
        let source = "# note\n- A_B*\n- C_D@Patient.name.*\n- E_F@^Patient.*id$";
        let s = Suppressions::from_text(source, Rc::new(Standard::default())).unwrap();
        assert!(s.is_suppressed("x", "a_bc", &[]) && !s.is_suppressed("x", "A", &[]));
        assert!(s.is_suppressed("Patient.name[0].given[1]", "C_D", &[]));
        assert!(!s.is_suppressed("Patient.id", "C_D", &[]));
        assert!(s.is_suppressed("Patient.x.id", "E_F", &[]) && !s.is_suppressed("Patient.x", "E_F", &[]));
    }
}
