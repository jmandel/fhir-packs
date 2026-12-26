//! What validating a code and expanding a value set have in common (Java's `ValueSetProcessBase`).

use crate::message::Severity;
use crate::msg;
use crate::terminology::failure::Failure;
use crate::terminology::model::{
    find_modifier, object, set, string, unknown_rules, url, Canonical, CodeSystem, Concept,
    ConceptProperty, Rule, StandardsStatus, ValueSet, VersionAlgorithm,
};
use crate::terminology::parameters::Parameters;
use crate::terminology::result::{ErrorClass, Issue};
use crate::terminology::service::{too_many_imports, Terminology, MAX_IMPORTS};
use crate::version;
use std::sync::Arc;

/// Which alternate codes count as codes.
#[derive(Debug, Clone, Default)]
pub struct AlternateCodes {
    all: bool,
    uses: Vec<String>,
}

impl AlternateCodes {
    pub fn all() -> AlternateCodes {
        AlternateCodes { all: true, uses: Vec::new() }
    }

    pub fn see(&mut self, parameters: &Parameters, vs: Option<&ValueSet>) -> Result<(), String> {
        vs.and_then(|v| v.compose.as_ref()).map_or(Ok(()), |c| c.check_parameters())?;
        const NAME: &str = "includeAlternateCodes";
        let own = vs.and_then(|v| v.compose.as_ref()).into_iter().flat_map(|c| c.parameters());
        let own = own.filter(|(n, _)| n == NAME).map(|(_, v)| v);
        let given = parameters.named(NAME).filter_map(|p| p.value().cloned());
        for value in given.chain(own) {
            if value.kind == "Boolean" {
                self.all = value.is_true();
                self.uses.clear();
            } else {
                self.uses.extend(value.text().filter(|t| !t.is_empty()).map(str::to_string));
            }
        }
        Ok(())
    }

    fn accepts(&self, p: &ConceptProperty) -> bool {
        self.all
            || p.extensions.iter().filter(|e| e.str_at("url") == Some(url::ALTERNATE_USE)).any(|e| {
                let code = e.get("valueCoding").and_then(|c| c.str_at("code"));
                code.is_some_and(|c| self.uses.iter().any(|u| u == c))
            })
    }

    /// The accepted alternate codes of a concept.
    pub fn of<'a>(&'a self, properties: &'a [ConceptProperty]) -> impl Iterator<Item = &'a str> {
        let accepted = properties.iter().filter(|p| p.is("alternateCode") && self.accepts(p));
        accepted.filter_map(ConceptProperty::text)
    }

    pub fn include(&self, c: &Concept, code: &str) -> bool {
        self.of(&c.properties).any(|a| a == code)
    }
}

/// State of one operation on one value set.
pub struct Process<'a> {
    pub tx: &'a Terminology,
    /// The value sets being processed, to detect circular references.
    pub contexts: Vec<Arc<str>>,
    pub required_supplements: Vec<String>,
    pub used_supplements: Vec<String>,
    /// Supplements that have the URL of a code system the operation looked up.
    pub misnamed_supplements: Vec<String>,
    misnamed_checked: Vec<String>,
    pub alternates: AlternateCodes,
    /// The definition with the binding, if the request names one.
    pub source: Option<Arc<Canonical>>,
}

impl<'a> Process<'a> {
    pub fn new(tx: &'a Terminology, contexts: Vec<Arc<str>>) -> Process<'a> {
        Process {
            tx,
            contexts,
            required_supplements: Vec::new(),
            used_supplements: Vec::new(),
            misnamed_supplements: Vec::new(),
            misnamed_checked: Vec::new(),
            alternates: AlternateCodes::default(),
            source: None,
        }
    }

    pub fn see_context(&mut self, vs: &ValueSet) -> Result<(), Failure> {
        let name = vs.contained_as.clone().unwrap_or_else(|| vs.versioned_url());
        if self.contexts.iter().any(|c| **c == *name) {
            let list = format!("[{}]", self.contexts.join(", "));
            return Err(Failure::Refused {
                message: msg!("VALUESET_CIRCULAR_REFERENCE", name, list),
                class: ErrorClass::Processing,
                issue_type: "processing",
                message_id: Some("VALUESET_CIRCULAR_REFERENCE"),
                code: "vs-invalid",
                diagnostics: None,
            });
        }
        if self.contexts.len() >= MAX_IMPORTS {
            return Err(Failure::Abort(too_many_imports(vs)));
        }
        self.contexts.push(name.into());
        Ok(())
    }

    pub fn needs_supplement(&mut self, reference: &str) {
        self.required_supplements.push(reference.to_string());
    }

    pub fn see_supplement(&mut self, reference: &str) {
        self.used_supplements.push(reference.to_string());
        if let Some((url, _)) = reference.split_once('|') {
            self.used_supplements.push(url.to_string());
        }
    }

    /// Notes issues about the status of a resource, unless the resource that refers to it has the
    /// same status.
    pub fn check_canonical(
        &self,
        issues: &mut Vec<Issue>,
        resource: &Canonical,
        referrer: Option<&Canonical>,
    ) -> Result<(), Failure> {
        let referrer = referrer.or(self.source.as_deref());
        let Some(status) = status_note(resource, referrer)? else { return Ok(()) };
        if status == "draft" && referrer.is_some_and(|r| r.status.is_none()) {
            // JAVA-BUG(value-set-without-a-status): the status of a value set that uses a draft code system is written
            // into the message without a look whether there is one. Right would be the message without it.
            let call = "org.hl7.fhir.model.core.Enumerations$PublicationStatus.toCode()";
            let source = "the return value of \"org.hl7.fhir.model.core.CanonicalResource.getStatus()\"";
            return Err(Failure::Other(format!("Cannot invoke \"{call}\" because {source} is null")));
        }
        let id = match (status, referrer) {
            ("draft", Some(_)) => "MSG_DRAFT_SRC_STATUS".to_string(),
            _ => format!("MSG_{}", status.to_uppercase()),
        };
        let text = match (status, referrer) {
            ("draft", Some(r)) => msg!(
                &id,
                resource.versioned_url(),
                r.versioned_url(),
                resource.resource_type,
                r.status.clone(),
                r.resource_type,
            ),
            _ => {
                msg!(&id, resource.versioned_url(), None::<String>, resource.resource_type)
            }
        };
        let issue = Issue::new(Severity::Information, "business-rule", text);
        let same = |i: &Issue| {
            i.severity == issue.severity && i.code == issue.code && i.text == issue.text
        };
        if !issues.iter().any(same) {
            crate::budget::push(issues, issue.tx("status-check").id(&id));
        }
        Ok(())
    }

    /// Whether a version satisfies a rule about it, by the code system's own way of numbering.
    pub fn version_matches(
        &self,
        system: &str,
        candidate: Option<&str>,
        criteria: &str,
    ) -> Result<bool, Failure> {
        let Some(candidate) = candidate else { return Ok(false) };
        let cs = self.tx.fetch_code_system(system, Rule::Default, None, None);
        let algorithm = match cs.map_or(VersionAlgorithm::Unknown, |c| c.version_algorithm) {
            VersionAlgorithm::Unknown => VersionAlgorithm::guess(candidate),
            a => a,
        };
        match algorithm {
            VersionAlgorithm::SemVer if !version::is_semver(candidate) => Ok(false),
            VersionAlgorithm::SemVer => semver_matches(criteria, candidate),
            VersionAlgorithm::Integer => Ok(candidate == criteria),
            _ => Ok(candidate.starts_with(criteria)),
        }
    }

    /// Refuses a value set with implicit rules or modifier extensions, which may change its
    /// meaning. Modifiers in a compose that is not used do not matter.
    pub fn check_value_set(&self, vs: &ValueSet, compose_not_used: bool) -> Result<(), Failure> {
        let name = vs.versioned_url();
        if let Some(rules) = unknown_rules(&vs.node) {
            let id = "VALUESET_IMPLICIT_RULES_UNKNOWN";
            let path = Some("ValueSet.implicitRules".into());
            return Err(refuse("business-rule", Some("vs-invalid"), path, id, msg!(id, name, rules)));
        }
        let rest;
        let found = match vs.modifier() {
            Some(_) if compose_not_used && vs.compose.is_some() => {
                let mut n = (*vs.node).clone();
                crate::terminology::model::remove(&mut n, "compose");
                rest = find_modifier(&n, "ValueSet");
                rest.as_ref()
            }
            m => m,
        };
        let Some(m) = found else { return Ok(()) };
        let id = "VALUESET_MODIFIER_EXTENSION_UNKNOWN";
        let text = msg!(id, name, &m.path, &m.urls);
        Err(refuse("business-rule", Some("vs-invalid"), Some(m.path.clone()), id, text))
    }

    /// As for a value set. Merged supplements are checked as themselves.
    pub fn check_code_system(&self, cs: &CodeSystem) -> Result<(), Failure> {
        let own = cs.base.as_deref().unwrap_or(cs);
        for cs in cs.merged.iter().map(|m| &**m).chain([own]) {
            let name = cs.versioned_url();
            if let Some(rules) = cs.node.as_deref().and_then(unknown_rules) {
                let id = "CODESYSTEM_IMPLICIT_RULES_UNKNOWN";
                let path = Some("CodeSystem.implicitRules".into());
                return Err(refuse("business-rule", None, path, id, msg!(id, name, rules)));
            }
            if let Some(m) = cs.modifier() {
                let id = "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN";
                let text = msg!(id, name, &m.path, &m.urls);
                return Err(refuse("business-rule", None, Some(m.path.clone()), id, text));
            }
        }
        Ok(())
    }

    /// Whether what is in the value set is known from its stored expansion: only if its compose
    /// cannot be used.
    pub fn uses_stored_expansion(&self, vs: &ValueSet, no_server: bool) -> bool {
        if vs.expansion.is_none() {
            return false;
        }
        let Some(compose) = &vs.compose else { return true };
        let modified = || {
            let compose = vs.node.get("compose");
            compose.is_some_and(|c| find_modifier(c, "ValueSet.compose").is_some())
        };
        if vs.modifier().is_some() && modified() {
            return true;
        }
        no_server
            && compose.all().any(|i| {
                let Some(system) = &i.system else { return false };
                let version = i.version.as_deref();
                let cs = self.tx.fetch_code_system(system, i.rule.clone().unwrap_or_default(), version, None);
                !cs.is_some_and(|cs| cs.is_usable())
            })
    }

    /// Notes supplements that claim to be versions of the code system being looked up.
    pub fn note_misnamed_supplements(&mut self, system: &str) -> Result<(), Failure> {
        let system = system.split('|').next().unwrap_or(system);
        if self.misnamed_checked.iter().any(|s| s == system) {
            return Ok(());
        }
        self.misnamed_checked.push(system.to_string());
        for cs in self.tx.supplement_versions(system).unwrap_or_default() {
            let name = cs.versioned_url();
            if cs.is_misnamed_supplement().map_err(Failure::Other)? && !self.misnamed_supplements.contains(&name) {
                self.misnamed_supplements.push(name);
            }
        }
        Ok(())
    }

    pub fn misnamed_supplement_issues(&self) -> Vec<Issue> {
        let id = "CODESYSTEM_CS_SUPP_SAME_URL";
        let issue = |name: &String| {
            Issue::new(Severity::Warning, "invalid", msg!(id, name)).tx("version-error").id(id)
        };
        self.misnamed_supplements.iter().map(issue).collect()
    }

    pub fn add_misnamed_supplement_issues(&self, issues: &mut Vec<Issue>) {
        for i in self.misnamed_supplement_issues() {
            if !issues.iter().any(|t| t.text == i.text) {
                crate::budget::push(issues, i);
            }
        }
    }

    pub fn missing_supplements(&self) -> Vec<String> {
        let used = |s: &&String| !self.used_supplements.contains(s);
        self.required_supplements.iter().filter(used).cloned().collect()
    }

    /// Adds supplements that were asked for by name and are not merged yet.
    pub fn merge_required_supplements(&self, cs: Arc<CodeSystem>) -> Arc<CodeSystem> {
        let extra: Vec<Arc<CodeSystem>> = self
            .required_supplements
            .iter()
            .filter_map(|s| self.tx.fetch_plain_code_system(s, Rule::Default, None, None))
            .filter(|s| s.supplements_system(&cs) && !cs.has_merged(s))
            .collect();
        if extra.is_empty() { cs } else { self.tx.merge(&cs, &extra) }
    }
}

/// The status of a resource that is worth mentioning, given what refers to it.
pub fn status_note(resource: &Canonical, referrer: Option<&Canonical>) -> Result<Option<&'static str>, Failure> {
    let standards = resource.standards_status().map_err(Failure::Other)?;
    match standards {
        Some(StandardsStatus::Deprecated) => return Ok(Some("deprecated")),
        Some(StandardsStatus::Withdrawn) => return Ok(Some("withdrawn")),
        _ if resource.status.as_deref() == Some("retired") => return Ok(Some("retired")),
        _ => {}
    }
    let is_experimental = |r: &Canonical| r.is_experimental().map_err(Failure::Other);
    let differs = is_experimental(resource)? && !referrer.map_or(Ok(false), is_experimental)?;
    let is_draft = resource.status.as_deref() == Some("draft") || standards == Some(StandardsStatus::Draft);
    Ok(if differs {
        Some("experimental")
    } else if is_draft && !referrer.map_or(Ok(false), Canonical::is_draft).map_err(Failure::Other)? {
        Some("draft")
    } else {
        None
    })
}

/// `VersionUtilities.versionMatches`, which rejects criteria that are not semantic versions.
pub fn semver_matches(criteria: &str, candidate: &str) -> Result<bool, Failure> {
    let plain = version::fix_special(criteria);
    let plain = plain.strip_suffix('?').unwrap_or(plain);
    for (role, v, wildcards) in [("criteria", plain, true), ("candidate", candidate, false)] {
        if version::parse(version::fix_special(v), wildcards).is_none() {
            if role == "criteria" && matches!(v, "current" | "dev") {
                return Ok(false);
            }
            let digits = v.bytes().take_while(u8::is_ascii_digit).count();
            let why = format!("Expected '.' after major version at position {digits}");
            let colon = if role == "criteria" { ": " } else { " " };
            return Err(Failure::Other(format!("Invalid {role}: {v}{colon}({why})")));
        }
    }
    Ok(version::matches(criteria, candidate))
}

/// A failure of the whole request, with an issue that says why.
pub fn refuse(
    issue_type: &'static str,
    code: Option<&str>,
    path: Option<String>,
    id: &str,
    message: String,
) -> Failure {
    fail_with_issue(issue_type, code, path, id, message, ErrorClass::InternalError)
}

pub fn fail_with_issue(
    issue_type: &'static str,
    code: Option<&str>,
    path: Option<String>,
    id: &str,
    message: String,
    class: ErrorClass,
) -> Failure {
    let issue = Issue::new(Severity::Error, issue_type, message.clone()).at(path).id(id);
    let issue = match code {
        Some(c) => issue.tx(c),
        None => issue,
    };
    Failure::Checker { message, issues: vec![issue], class: Some(class), warning: false }
}

/// Lists versions as `a, b or c`. Where Java has a list and not a set, a version that is there twice is named twice.
// JAVA-BUG(versions-listed-twice): where there is a list and not a set, a version that is loaded twice is named twice
// (for example those of a code system in an expansion). Right would be each version once.
pub fn present_versions<S: AsRef<str>>(versions: &[S]) -> String {
    // An element for a version without a value is one of them, but Java leaves it out here.
    let mut list: Vec<String> = versions.iter().map(|v| v.as_ref().to_string()).filter(|v| !v.is_empty()).collect();
    list.sort_by(|a, b| crate::terminology::java::compare(a, b));
    crate::terminology::java::join_with_last(&list, ", ", " or ")
}

/// A value set with one include, made up to ask about that include alone.
pub fn wrap_include(
    url: Option<&str>,
    version: Option<&str>,
    include: &crate::json::Node,
    supplements: &[String],
) -> ValueSet {
    use crate::terminology::model::{array, make_extension, set_list, Value};
    let mut n = object([("resourceType", string("ValueSet"))]);
    let needed = |s: &String| {
        make_extension(self::url::SUPPLEMENT_NEEDED, &Value::new("Canonical", string(s)))
    };
    set_list(&mut n, "extension", supplements.iter().map(needed).collect());
    for (name, value) in [("url", url), ("version", version), ("status", Some("active"))] {
        if let Some(v) = value {
            set(&mut n, name, string(v));
        }
    }
    set(&mut n, "compose", object([("include", array(vec![include.clone()]))]));
    ValueSet::from_node(Arc::new(n), None)
}
