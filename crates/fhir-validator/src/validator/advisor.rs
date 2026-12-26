//! Decisions left to the application: what to do about references, which messages to suppress, and
//! where to find things that are not at hand.

use crate::characters::JavaText;
use super::Result;
use crate::context::{Context, Resource};
use crate::element::Tree;
use crate::fhirpath::regex::Pattern;
use crate::i18n::Arg;
use crate::json::Node;
use crate::package::PackageInfo;
use crate::terminology::java::eq_ignore_case;
use std::cell::RefCell;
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

    /// What could not be used when it was asked for since this was called last: where, and why.
    fn take_faults(&self) -> Vec<(String, String)> {
        Vec::new()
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
    /// An expression that cannot be read, and why.
    Faulty(String, String),
}

/// Suppresses the messages listed in a file, as Java's `JsonDrivenPolicyAdvisor` and
/// `TextDrivenPolicyAdvisor` do, and leaves other decisions to another advisor.
pub struct Suppressions {
    rules: Vec<Suppression>,
    base: Rc<dyn Advisor>,
    faults: RefCell<Vec<(String, String)>>,
}

impl Suppressions {
    /// Reads rules of the form `id`, `id@path` or `id@^regex`.
    fn new(rules: impl Iterator<Item = String>, base: Rc<dyn Advisor>) -> Suppressions {
        let read = |rule: String| {
            let (id, path) = match rule.split_once('@') {
                None => return Suppression { id: rule, path: None },
                Some((id, path)) => (id.to_string(), path),
            };
            let path = match path.strip_prefix('^').map(|regex| (regex, Pattern::new(regex))) {
                Some((_, Ok(regex))) => PathRule::Pattern(regex),
                Some((regex, Err(e))) => PathRule::Faulty(regex.to_string(), e.to_string()),
                None => PathRule::Segments(segments(path).into_iter().map(str::to_string).collect()),
            };
            Suppression { id, path: Some(path) }
        };
        Suppressions { rules: rules.map(read).collect(), base, faults: RefCell::default() }
    }

    pub fn from_json(source: &Node, base: Rc<dyn Advisor>) -> Suppressions {
        let rules = source.list("suppress").iter().filter_map(|n| n.as_str().map(str::to_string));
        Suppressions::new(rules, base)
    }

    /// Lines starting with `-` are rules.
    pub fn from_text(source: &str, base: Rc<dyn Advisor>) -> Suppressions {
        let rules = source.split(['\n', '\r']).filter_map(|l| Some(l.java_trim().strip_prefix('-')?.java_trim().to_string()));
        Suppressions::new(rules, base)
    }
}

/// The parts of a place. As Java splits texts, dots at the end count for nothing.
fn segments(path: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = crate::budget::collect(path.split('.'));
    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts == [""] && !path.is_empty() {
        parts.clear();
    }
    parts
}

fn id_matches(rule: &str, id: &str) -> bool {
    match rule.strip_suffix('*') {
        Some(prefix) => {
            let start: String = id.chars().take(prefix.chars().count()).collect();
            eq_ignore_case(prefix, &start)
        }
        None => eq_ignore_case(rule, id),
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
        let steps = segments(path);
        let matches = |r: &Suppression| {
            id_matches(&r.id, id)
                && match &r.path {
                    None => true,
                    Some(PathRule::Segments(s)) => path_matches(s, &steps),
                    Some(PathRule::Pattern(p)) => p.matches(path) == Ok(true),
                    // Java ends here, as it reads the expression only now. Ours goes on without this rule, and says so.
                    Some(PathRule::Faulty(regex, why)) => {
                        // Own text: Java has none.
                        let text = format!("The rule '{}@^{regex}' of the advisor file is left out, as its expression cannot be read: {why}", r.id);
                        let mut faults = self.faults.borrow_mut();
                        if !faults.iter().any(|(_, known)| *known == text) {
                            faults.push((path.to_string(), text));
                        }
                        false
                    }
                }
        };
        self.rules.iter().any(matches) || self.base.is_suppressed(path, id, args)
    }

    fn take_faults(&self) -> Vec<(String, String)> {
        let mut all = self.faults.take();
        all.extend(self.base.take_faults());
        all
    }

    fn reference_policy(&self, path: &str, url: &str, to: Destination) -> ReferencePolicy {
        self.base.reference_policy(path, url, to)
    }

    fn contained_policy(&self, path: &str) -> ContainedPolicy {
        self.base.contained_policy(path)
    }

    // JAVA-BUG(own-policy-is-not-asked): the last two are not passed on, so the application's answers are lost. Right
    // would be to pass them on.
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

/// Files of this machine, which content can name with `file:`. The library opens none by itself: whoever starts it has to
/// give it this. For a server there are none, as its answers would tell anybody what it has.
pub trait Files {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>>;
}

/// There is no file, whatever the name.
pub struct NoFiles;

impl Files for NoFiles {
    fn read(&self, _: &str) -> std::io::Result<Vec<u8>> {
        // As the system says it, so that the text does not tell whether there is one.
        Err(std::io::Error::new(std::io::ErrorKind::NotFound, "No such file or directory"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_faulty_rule_is_named_once_where_it_was_first_needed() {
        let advisor = Suppressions::from_text("- some-id@^(\n- other@^Patient[.].*", Rc::new(Standard::default()));
        assert!(!advisor.is_suppressed("Patient.name", "third", &[]));
        assert_eq!(advisor.take_faults(), []);
        assert!(!advisor.is_suppressed("Patient.gender", "some-id", &[]));
        assert!(!advisor.is_suppressed("Patient.name", "some-id", &[]));
        assert!(advisor.is_suppressed("Patient.gender", "other", &[]));
        let faults = advisor.take_faults();
        let [(path, text)] = faults.as_slice() else { panic!("{faults:?}") };
        assert_eq!(path, "Patient.gender");
        let start = "The rule 'some-id@^(' of the advisor file is left out, as its expression cannot be read: Unclosed group near index 1";
        assert!(text.starts_with(start), "{text}");
    }
}
