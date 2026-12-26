//! Checks of a report against its measure.

use crate::fhirpath::text::ParseNumber;
use crate::validator::nulls::null_pointer;
use crate::convert::Release;
use crate::validator::specials::contained::contained_with;
use crate::fhirpath::decimal::BigDecimal;
use crate::i18n::Arg;
use crate::json::Node;
use crate::message::Severity;
use crate::characters::JavaText;
use crate::terminology::model::{CodeableConcept, Coding};
use crate::terminology::ValidationOptions;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::{Messages, Place};
use crate::validator::scope::Scope;
use crate::validator::{Failure, Result, Validator};
use crate::definitions::NULL;
use crate::{hint, msg, rule, tree, warning};
use std::rc::Rc;
use std::sync::Arc;

const POPULATIONS: &str = "http://terminology.hl7.org/CodeSystem/measure-population";
const CQM_SCORING: &str = "http://hl7.org/fhir/uv/cqm/StructureDefinition/cqm-scoring";
/// Where the scoring of a whole measure goes, which R6 does not have.
const SCORING: [&str; 3] = [
    "http://hl7.org/fhir/4.0/StructureDefinition/extension-Measure.scoring",
    "http://hl7.org/fhir/4.3/StructureDefinition/extension-Measure.scoring",
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-Measure.scoring",
];
const ALTERNATE_SCORES: [&str; 2] = [
    "http://hl7.org/fhir/us/davinci-deqm/StructureDefinition/extension-alternateScoreType",
    "http://hl7.org/fhir/uv/deqm/StructureDefinition/deqm-alternateScoreType",
];
const UNIT: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-unit";
/// Kinds of resource that a report counts as one subject each.
const SUBJECTS: [&str; 8] = [
    "Patient", "Practitioner", "Person", "PractitionerRole", "RelatedPerson", "Device", "Location", "Organization",
];

/// What is checked, with what the report's type says.
struct Report<'a> {
    scope: &'a Scope,
    measure: &'a Node,
    kind: Option<String>,
}

/// Part of a report that stands for a part of the measure, and how it says which.
struct Part {
    el: El,
    code: Option<CodeableConcept>,
    link: Option<String>,
    id: Option<String>,
}

impl Part {
    fn read(v: &Validator, el: &El) -> Part {
        let code = el.child("code").map(|c| CodeableConcept::read(&c.to_node(&v.context, Some(Release::R6))));
        Part { el: el.clone(), code, link: el.text("linkId"), id: el.id_text() }
    }
}

/// Messages about populations or stratifiers.
struct Wording {
    no_code: &'static str,
    unknown_link: &'static str,
    unknown_code: &'static str,
    duplicate: &'static str,
}

const POPULATION: Wording = Wording {
    no_code: "MEASURE_MR_GRP_POP_NO_CODE",
    unknown_link: "MEASURE_MR_GRP_POP_UNK_LINKID",
    unknown_code: "MEASURE_MR_GRP_POP_UNK_CODE",
    duplicate: "MEASURE_MR_GRP_POP_DUPL_CODE",
};

const STRATIFIER: Wording = Wording {
    no_code: "MEASURE_MR_GRP_STRAT_NO_CODE",
    unknown_link: "MEASURE_MR_GRP_STRAT_UNK_LINKID",
    unknown_code: "MEASURE_MR_GRP_STRAT_UNK_CODE",
    duplicate: "MEASURE_MR_GRP_STRAT_DUPL_CODE",
};

/// The code of a part of the measure. Java makes an empty one if it is absent.
fn code_of(part: &Node) -> CodeableConcept {
    let Some(node) = part.get("code") else { return CodeableConcept::default() };
    let mut code = CodeableConcept::read(node);
    // An empty text is a system or a code that none is equal to, but not one that is missing.
    for (coding, node) in code.codings.iter_mut().zip(node.list("coding")) {
        let empty = |name: &str| node.str_at(name).filter(|t| t.is_empty()).map(str::to_string);
        coding.system = coding.system.take().or_else(|| empty("system"));
        coding.code = coding.code.take().or_else(|| empty("code"));
    }
    if code.text.is_none() && tree::has(node, "text") {
        code.text = Some(NULL.into());
    }
    code
}

fn has_code(part: &Node) -> bool {
    part.get("code").is_some_and(|c| !tree::is_empty(c))
}

/// Java cannot look for a coding without a system, or without a code in the same system.
fn has_coding(concept: &CodeableConcept, system: Option<&str>, code: Option<&str>) -> Result<bool> {
    for c in &concept.codings {
        let system = system.ok_or_else(|| null_pointer("String.equals(Object)", "\"system\""))?;
        if c.system.as_deref() == Some(system) {
            let code = code.ok_or_else(|| null_pointer("String.equals(Object)", "\"code\""))?;
            if c.code.as_deref() == Some(code) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether any coding of one is in the other.
fn codes_match(a: Option<&CodeableConcept>, b: &CodeableConcept) -> Result<bool> {
    let Some(a) = a else { return Ok(true) };
    for c in &a.codings {
        if has_coding(b, c.system.as_deref(), c.code.as_deref())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn describe(concept: Option<&CodeableConcept>) -> String {
    let Some(concept) = concept else { return String::new() };
    let null = |s: &Option<String>| s.clone().unwrap_or_else(|| "null".into());
    let one = |c: &Coding| {
        let version = c.version.as_ref().map(|v| format!("|{v}")).unwrap_or_default();
        format!("{}{version}#{}", null(&c.system), null(&c.code))
    };
    let mut parts = Vec::new();
    if concept.codings.iter().any(|c| !c.is_empty()) {
        let codings: Vec<String> = concept.codings.iter().map(one).collect();
        let codings = codings.join(", ");
        parts.push(if concept.codings.len() > 1 { format!("[{codings}]") } else { codings });
    }
    if let Some(text) = concept.text.as_ref().filter(|t| !t.is_empty()) {
        parts.push(format!("'{text}'"));
    }
    parts.join(": ")
}

fn find_by<'n>(parts: &'n [Node], field: &str, value: &str) -> Option<&'n Node> {
    parts.iter().find(|p| p.str_at(field) == Some(value))
}

/// The part with a code in common. Stratifiers can also be found by the text of their code.
fn find_by_code<'n>(parts: &'n [Node], wanted: &CodeableConcept, by_text: bool) -> Result<Option<&'n Node>> {
    for part in parts.iter().filter(|p| has_code(p)) {
        let code = code_of(part);
        for c in &code.codings {
            if has_coding(wanted, c.system.as_deref(), c.code.as_deref())? {
                return Ok(Some(part));
            }
        }
        let no_codings = wanted.codings.is_empty() && code.codings.is_empty();
        if by_text && no_codings && wanted.text.is_some() && wanted.text == code.text {
            return Ok(Some(part));
        }
    }
    Ok(None)
}

fn is_among(parts: &[&Node], part: &Node) -> bool {
    parts.iter().any(|p| std::ptr::eq(*p, part))
}

/// Names what a group is checked against.
fn rules(group: &El) -> String {
    let link = group.text("linkId").map(|l| format!(" {l}")).unwrap_or_default();
    format!("the measure's group{link}")
}

impl Validator {
    pub(in crate::validator::specials) fn check_measure_report(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let measure = el.child("measure");
        // Before R4 this is a Reference.
        let url = measure.as_ref().and_then(|e| {
            e.value.clone().filter(|v| !v.is_blank()).or_else(|| e.text("reference").filter(|v| !v.is_blank()))
        });
        hint!(m, "required", (el, path.literal()), url.is_some(), "Measure_MR_M_None");
        let (Some(reference), Some(url)) = (measure, url) else { return Ok(true) };
        let found = match url.strip_prefix('#') {
            Some(id) => self.load_contained_measure(el, id)?,
            None => self.context.fetch_resource("Measure", &url, None).map(|r| r.node),
        };
        let at = || (&reference, path.literal());
        warning!(m, "required", at(), found.is_some(), "Measure_MR_M_NotFound", &url);
        if let Some(measure) = found {
            let report = Report { scope, measure: &measure, kind: el.text("type") };
            return self.check_report_groups(&report, m, el, path);
        }
        if let Some((unversioned, _)) = url.split_once('|') {
            let known = self.context.known_versions("Measure", unversioned);
            // One without a version counts, and the message does not name it.
            let is_known = !known.is_empty() || self.context.fetch_resource("Measure", unversioned, None).is_some();
            let version = &url[unversioned.len() + 1..];
            let id = "CANONICAL_MULTIPLE_VERSIONS_KNOWN";
            hint!(m, "informational", at(), !is_known, id, "Measure", &url, version, known.join(", "));
        }
        Ok(true)
    }

    /// Java only reads contained measures of some versions, and those of R5 without converting them,
    /// so that they have no scoring.
    fn load_contained_measure(&self, el: &El, id: &str) -> Result<Option<Arc<Node>>> {
        let release = Release::of(&self.context.version);
        if matches!(release, Some(Release::R4B | Release::R6)) {
            // JAVA-BUG(contained-measure-in-r4b-and-r6): there is no case for R4B and R6, so the measure is passed over.
            // Right would be to read it, R4B as R4.
            return Ok(None);
        }
        let Some(found) = contained_with(el, id) else { return Ok(None) };
        let node = match release {
            Some(Release::R2) => return Err(msg!("Unsupported_version_R2").into()),
            Some(Release::R2B) => return Err(msg!("Unsupported_version_R2B").into()),
            Some(Release::R3 | Release::R4) => self.read_contained(&found, release.expect("known"))?,
            Some(Release::R5) => self.read_contained(&found, Release::R6)?,
            _ => return Ok(None),
        };
        Ok((node.str_at("resourceType") == Some("Measure")).then(|| Arc::new(node)))
    }

    fn enter_report(&self, path: &Rc<Path>, el: &El, count: Option<usize>) -> Rc<Path> {
        path.enter(&self.context, el.clone(), count)
    }

    // ---- groups

    fn check_report_groups(&self, r: &Report, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let defined = r.measure.list("group");
        let groups = el.children_named("group");
        if defined.is_empty() {
            return Ok(true);
        }
        if let ([definition], [group]) = (defined, groups.as_slice()) {
            // A group that is alone does not need a code.
            let at = self.enter_report(path, group, Some(0));
            let part = Part::read(self, group);
            let mut ok = true;
            if part.code.is_some() && has_code(definition) {
                ok &= self.go_on_after(m, &at, || rules(group), |m| self.check_only_group(m, &part, definition, &at))?;
            }
            return Ok(self.go_on_after(m, &at, || rules(group), |m| self.check_report_group(r, m, definition, group, &at))? && ok);
        }
        let mut ok = true;
        let faults = self.state.borrow().caught.len();
        let mut seen: Vec<&Node> = Vec::new();
        for (i, group) in groups.iter().enumerate() {
            let at = self.enter_report(path, group, Some(i));
            let part = Part::read(self, group);
            let mut definition = None;
            let find = |m: &mut Messages| {
                let mut ok = true;
                definition = self.find_group(m, &part, defined, &at, &mut ok)?;
                Ok(ok)
            };
            ok &= self.go_on_after(m, &at, || rules(group), find)?;
            let Some(definition) = definition else {
                ok = false;
                continue;
            };
            let is_new = !is_among(&seen, definition);
            ok &= rule!(m, "business-rule", &at, is_new, "MEASURE_MR_GRP_DUPL_CODE");
            if is_new {
                seen.push(definition);
                ok &= self.go_on_after(m, &at, || rules(group), |m| self.check_report_group(r, m, definition, group, &at))?;
            }
        }
        let is_collection = r.kind.as_deref() == Some("data-collection");
        // It is not known which are missing if one could not be checked.
        let is_known = self.state.borrow().caught.len() == faults;
        for definition in defined.iter().filter(|d| is_known && !is_among(&seen, d)) {
            let id = self.by_version("MEASURE_MR_GRP_MISSING_BY_CODE");
            let link = if tree::has(definition, "linkId") { definition.str_at("linkId") } else { Some("") };
            let code = describe(Some(&code_of(definition)));
            ok &= rule!(m, "business-rule", (el, path.literal()), is_collection, &id, code, link);
        }
        Ok(ok)
    }

    /// R5 has link ids, which its wording mentions.
    fn by_version(&self, id: &str) -> String {
        if self.is_r5_plus() { format!("{id}_R5") } else { id.to_string() }
    }

    /// Checks that the only group of a report has the code and ids of the only one of the measure.
    fn check_only_group(&self, m: &mut Messages, part: &Part, definition: &Node, at: &Rc<Path>) -> Result<bool> {
        let code = part.code.clone().unwrap_or_default();
        let usable = code.codings.iter().any(|c| c.system.is_some() && c.code.is_some());
        if !rule!(m, "business-rule", at, usable, "MEASURE_MR_GRP_NO_USABLE_CODE") {
            return Ok(false);
        }
        let wanted = code_of(definition);
        let same_code = codes_match(Some(&code), &wanted)?;
        let mut ok = true;
        // Before R5, Java looks up the names for the message also if there is none. The first code of a system that nobody
        // knows is the one with the server's error, so this is seen where the codes themselves are checked.
        let (actual, wanted) = match self.is_r5_plus() {
            true => (Some(describe(Some(&code))), Some(describe(Some(&wanted)))),
            false => (self.display_concept(&code)?, self.display_concept(&wanted)?),
        };
        ok &= rule!(m, "business-rule", at, same_code, "MEASURE_MR_GRP_NO_WRONG_CODE", actual, wanted);
        let (link, id) = (definition.str_at("linkId"), definition.str_at("id"));
        let same = |a: &Option<String>, b: Option<&str>| a.is_none() || b.is_none() || a.as_deref() == b;
        let same_link = same(&part.link, link);
        let own = part.link.as_deref();
        ok &= rule!(m, "business-rule", at, same_link, "MEASURE_MR_GRP_NO_WRONG_LINKID", own, link);
        let same_id = link.is_some() || same(&part.id, id);
        ok &= rule!(m, "business-rule", at, same_id, "MEASURE_MR_GRP_NO_WRONG_ID", part.id.as_deref(), id);
        Ok(ok)
    }

    fn find_group<'n>(
        &self,
        m: &mut Messages,
        part: &Part,
        defined: &'n [Node],
        at: &Rc<Path>,
        ok: &mut bool,
    ) -> Result<Option<&'n Node>> {
        let (code, link) = (part.code.as_ref(), part.link.as_deref());
        let named = code.is_some() || link.is_some();
        let id = self.by_version("MEASURE_MR_GRP_NO_CODE");
        if !rule!(m, "business-rule", at, named, &id) {
            return Ok(None);
        }
        let found = match (link, part.id.as_deref()) {
            (Some(link), _) => find_by(defined, "linkId", link),
            (None, Some(id)) => find_by(defined, "id", id),
            (None, None) => {
                let code = code.cloned().unwrap_or_default();
                let found = find_by_code(defined, &code, false)?;
                let id = "MEASURE_MR_GRP_UNK_CODE";
                *ok &= rule!(m, "business-rule", at, found.is_some(), id, describe(Some(&code)));
                return Ok(found);
            }
        };
        // Java names the link id here even if it looked for the id.
        *ok &= rule!(m, "business-rule", at, found.is_some(), "MEASURE_MR_GRP_UNK_LINKID", link);
        if let Some(definition) = found {
            let wanted = code_of(definition);
            let same = codes_match(code, &wanted)?;
            let id = "MEASURE_MR_GRP_CODE_MISMATCH";
            *ok &= rule!(m, "business-rule", at, same, id, describe(code), describe(Some(&wanted)));
        }
        Ok(found)
    }

    fn check_report_group(
        &self,
        r: &Report,
        m: &mut Messages,
        definition: &Node,
        group: &El,
        at: &Rc<Path>,
    ) -> Result<bool> {
        let mut ok = self.check_populations(r, m, definition, group, at)?;
        ok &= self.check_score(r, m, definition, group, at)?;
        self.check_stratifiers(m, definition, group, at)?;
        Ok(ok)
    }

    // ---- parts of groups

    /// Finds the population or stratifier that part of a report is about.
    #[allow(clippy::too_many_arguments)]
    fn find_part<'n>(
        &self,
        m: &mut Messages,
        part: &Part,
        defined: &'n [Node],
        group: &El,
        at: &Rc<Path>,
        w: &Wording,
        by_text: bool,
        ok: &mut bool,
    ) -> Result<Option<&'n Node>> {
        let (code, link, id) = (part.code.as_ref(), part.link.as_deref(), part.id.as_deref());
        let no_code = self.by_version(w.no_code);
        if !rule!(m, "business-rule", at, code.is_some() || link.is_some() || id.is_some(), &no_code) {
            return Ok(None);
        }
        // Messages are at the position of the group from here.
        let place = || Place::from((group, at.literal()));
        // JAVA-BUG(measure-report-by-ids): an id only has a meaning within its resource. Right would be to look for the
        // code first.
        let known = match (link, id) {
            (Some(link), _) => Some((find_by(defined, "linkId", link), link)),
            (None, Some(id)) => Some((find_by(defined, "id", id), id)),
            (None, None) => None,
        };
        if let Some((found, name)) = known {
            *ok &= rule!(m, "business-rule", place(), found.is_some(), w.unknown_link, name);
            return Ok(found);
        }
        let code = code.cloned().unwrap_or_default();
        let found = find_by_code(defined, &code, by_text)?;
        *ok &= rule!(m, "business-rule", place(), found.is_some(), w.unknown_code, describe(Some(&code)));
        Ok(found)
    }

    fn check_populations(
        &self,
        r: &Report,
        m: &mut Messages,
        definition: &Node,
        group: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let mut ok = true;
        let defined = definition.list("population");
        let mut seen: Vec<&Node> = Vec::new();
        for (i, population) in group.children_named("population").iter().enumerate() {
            let at = self.enter_report(path, population, Some(i));
            let place = || Place::from((group, at.literal()));
            let part = Part::read(self, population);
            let Some(found) = self.find_part(m, &part, defined, group, &at, &POPULATION, false, &mut ok)? else {
                ok = false;
                continue;
            };
            if part.link.is_some() || part.id.is_some() {
                let wanted = code_of(found);
                let same = codes_match(part.code.as_ref(), &wanted)?;
                let id = "MEASURE_MR_GRP_POP_CODE_MISMATCH";
                let (own, wanted) = (describe(part.code.as_ref()), describe(Some(&wanted)));
                ok &= rule!(m, "business-rule", place(), same, id, part.link.as_deref(), own, wanted);
            }
            let is_new = !is_among(&seen, found);
            ok &= rule!(m, "business-rule", place(), is_new, POPULATION.duplicate);
            if is_new {
                seen.push(found);
                ok &= self.check_count(r, m, &part.el, &at)?;
            }
        }
        for missing in defined.iter().filter(|d| !is_among(&seen, d)) {
            let code = code_of(missing);
            if has_coding(&code, Some(POPULATIONS), Some("measure-observation"))? {
                continue;
            }
            let own = if tree::has(missing, "linkId") { "linkId" } else { "id" };
            let name = missing.str_at(own);
            let id = "MEASURE_MR_GRP_POP_MISSING_BY_CODE";
            let code = self.display_concept(&code)?;
            ok &= rule!(m, "business-rule", (group, path.literal()), false, id, name, code);
        }
        Ok(ok)
    }

    /// Checks the size of a population against its list of subjects.
    fn check_count(&self, r: &Report, m: &mut Messages, population: &El, at: &Rc<Path>) -> Result<bool> {
        let results = population.children_named("subjectResults");
        if r.kind.as_deref() != Some("subject-list") {
            let ok = rule!(m, "business-rule", at, results.is_empty(), "MEASURE_MR_GRP_POP_NO_SUBJECTS");
            let has_count = population.has_child("count");
            warning!(m, "business-rule", at, has_count, "MEASURE_MR_GRP_POP_NO_COUNT");
            return Ok(ok);
        }
        let before = m.list.len();
        let mut subjects = Ok(0);
        for result in &results {
            let Ok(sum) = subjects else { break };
            // Java ignores failures here.
            let Ok(more) = self.caught(self.count_subjects(r, m, result, at)) else { return Ok(true) };
            subjects = more.map(|n| sum + n);
        }
        let count = population.text("count").and_then(|c| c.parse_number::<i32>().ok());
        let Some(count) = count else { return Ok(true) };
        let ok = match subjects {
            Ok(n) => {
                rule!(m, "business-rule", at, i64::from(count) == n, "MEASURE_MR_GRP_POP_COUNT_MISMATCH", count, n)
            }
            Err(reason) => {
                hint!(m, "business-rule", at, false, "MEASURE_MR_GRP_POP_COUNT_CANT_CHECK", count, reason);
                true
            }
        };
        // JAVA-BUG(messages-left-out-at-the-limit): as in `guide.rs`: the exception for the limit on messages is caught,
        // and nobody is told.
        m.forget_excess(before);
        Ok(ok)
    }

    /// How many subjects a reference stands for, or why that cannot be told.
    fn count_subjects(
        &self,
        r: &Report,
        m: &Messages,
        result: &El,
        at: &Rc<Path>,
    ) -> Result<std::result::Result<i64, String>> {
        let Some(reference) = result.text("reference") else {
            return Ok(Err(msg!("MEASURE_MR_GRP_POP_COUNT_NO_REF")));
        };
        let (mut ignored, mut ok) = (m.fork(), true);
        let local = self.resolve_locally(r.scope, &mut ignored, &reference, at, &at.literal(), Some(result), &mut ok);
        let target = match local {
            // JAVA-BUG(contained-list-of-subjects): for a contained List this is the MeasureReport around it, not the List.
            Some(found) => Some(found.resource),
            // Own text: the validator always has one.
            None if self.fetcher.is_none() => return Err(Failure::Exception("There is no fetcher".into())),
            None => self.fetch(&reference)?,
        };
        let Some(target) = target else {
            let parts = crate::terminology::java::split(&reference, '/');
            let [name, _] = parts.as_slice() else {
                return Ok(Err(msg!("MEASURE_MR_GRP_POP_COUNT_NO_REF_RES", &reference)));
            };
            if SUBJECTS.contains(name) {
                return Ok(Ok(1));
            }
            let id = match self.context.is_resource_name(name) {
                true => "MEASURE_MR_GRP_POP_COUNT_UNRESOLVED",
                false => return Ok(Err(msg!("MEASURE_MR_GRP_POP_COUNT_NO_REF_RES", &reference))),
            };
            // The message has these the other way round.
            return Ok(Err(msg!(id, *name, &reference)));
        };
        let name = target.fhir_type(&self.context);
        Ok(match name.as_str() {
            n if SUBJECTS.contains(&n) => Ok(1),
            "List" => Ok(target.children_named("entry").len() as i64),
            _ => Err(msg!("MEASURE_MR_GRP_POP_COUNT_REF_UNPROCESSIBLE", name, &reference)),
        })
    }

    /// Checks which stratifiers there are. What is in them is not checked, and Java does not let
    /// problems with them make the report invalid.
    fn check_stratifiers(&self, m: &mut Messages, definition: &Node, group: &El, path: &Rc<Path>) -> Result<()> {
        let defined = definition.list("stratifier");
        let mut seen: Vec<&Node> = Vec::new();
        let mut ok = true;
        for (i, stratifier) in group.children_named("stratifier").iter().enumerate() {
            let at = self.enter_report(path, stratifier, Some(i));
            let place = || Place::from((group, at.literal()));
            let part = Part::read(self, stratifier);
            let named = part.code.is_some() || part.link.is_some() || part.id.is_some();
            let found = self.find_part(m, &part, defined, group, &at, &STRATIFIER, true, &mut ok)?;
            if let (Some(found), true) = (found, part.link.is_some() || part.id.is_none()) {
                let wanted = code_of(found);
                let same = codes_match(part.code.as_ref(), &wanted)?;
                let id = "MEASURE_MR_GRP_STRAT_CODE_MISMATCH";
                let (own, wanted) = (describe(part.code.as_ref()), describe(Some(&wanted)));
                rule!(m, "business-rule", place(), same, id, own, wanted);
            }
            if named {
                rule!(m, "business-rule", place(), found.is_some(), STRATIFIER.unknown_code);
            }
            let Some(found) = found else { continue };
            if rule!(m, "business-rule", place(), !is_among(&seen, found), STRATIFIER.duplicate) {
                seen.push(found);
            }
        }
        for missing in defined.iter().filter(|d| !is_among(&seen, d)) {
            let id = self.by_version("MEASURE_MR_GRP_STRAT_MISSING_BY_CODE");
            // Java shows these if the group has them.
            let of_group = |name: &str| match tree::has(definition, name) {
                true => Arg::from(missing.str_at(name)),
                false => Arg::from(""),
            };
            let code = describe(Some(&code_of(missing)));
            rule!(m, "business-rule", (group, path.literal()), false, &id, code, of_group("linkId"), of_group("id"));
        }
        Ok(())
    }

    // ---- scores

    fn check_score(
        &self,
        r: &Report,
        m: &mut Messages,
        definition: &Node,
        group: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let score = group.child("measureScore");
        if r.kind.as_deref() == Some("data-collection") {
            return Ok(self.is_absent(m, path, score, "MEASURE_MR_SCORE_PROHIBITED_RT", &[]));
        }
        let scoring = scoring(r.measure, definition);
        let Some(scoring) = scoring.filter(|s| ["cohort", "proportion", "ratio", "continuous-variable"].contains(s))
        else {
            return Ok(true);
        };
        let at = (group, path.literal());
        rule!(m, "required", at, score.is_some(), "MEASURE_MR_SCORE_REQUIRED", scoring);
        let Some(score) = score else { return Ok(false) };
        let at = self.enter_report(path, &score, None);
        let alternate = || ALTERNATE_SCORES.iter().find_map(|url| score.extension(url)?.child("value"));
        let value = score.child("value").or_else(alternate);
        let mut ok = true;
        if matches!(scoring, "cohort" | "proportion") {
            for name in ["unit", "system", "code"] {
                let id = "MEASURE_MR_SCORE_UNIT_PROHIBITED";
                ok &= self.is_absent(m, &at, score.child(name), id, &[scoring.into()]);
            }
        }
        let has_value = rule!(m, "required", &at, value.is_some(), "MEASURE_MR_SCORE_VALUE_REQUIRED", scoring);
        let Some(value) = value else {
            // JAVA-BUG(errors-that-do-not-count): a missing value does not count for ratios and continuous variables.
            // Right would be that it does, as for the others.
            return Ok(ok && (has_value || !matches!(scoring, "cohort" | "proportion")));
        };
        if !matches!(scoring, "cohort" | "proportion") {
            return Ok(self.check_unit(r, m, &score, &at, scoring)? && ok);
        }
        if let Some(number) = value.value.as_deref().and_then(BigDecimal::parse) {
            let at = self.enter_report(&at, &value, None);
            let too_small = number.compare(&BigDecimal::zero()).is_lt();
            let before = m.list.len();
            ok &= match scoring {
                "cohort" => rule!(m, "required", &at, !too_small, "MEASURE_MR_SCORE_VALUE_INVALID_02"),
                _ => {
                    let fits = !too_small && number.compare(&BigDecimal::one()).is_le();
                    rule!(m, "required", &at, fits, "MEASURE_MR_SCORE_VALUE_INVALID_01")
                }
            };
            // JAVA-BUG(messages-left-out-at-the-limit): as in `guide.rs`: the exception for the limit on messages is
            // caught, and nobody is told.
            m.forget_excess(before);
        }
        Ok(ok)
    }

    /// Checks the unit of a score against the one the measure asks for.
    fn check_unit(&self, r: &Report, m: &mut Messages, score: &El, at: &Rc<Path>, scoring: &str) -> Result<bool> {
        let wanted = tree::extension(r.measure, UNIT).and_then(|e| tree::choice(e, "value"));
        let wanted = wanted.filter(|v| v.type_name == "Coding").and_then(|v| v.value).map(Coding::read);
        let id = "MEASURE_MR_SCORE_FIXED";
        let Some(unit) = score.child("code") else {
            return Ok(match wanted {
                Some(c) => rule!(m, "not-found", at, false, id, self.display_coding(&c)?),
                None => {
                    if scoring == "ratio" {
                        warning!(m, "not-found", at, false, "MEASURE_MR_SCORE_UNIT_REQUIRED", "ratio");
                    }
                    true
                }
            });
        };
        let Some(wanted) = wanted else { return Ok(true) };
        let same_code = wanted.code == unit.value;
        let same_system = score.child("system").is_some_and(|s| s.value == wanted.system);
        let place = self.enter_report(at, &unit, None);
        let ok = rule!(m, "code-invalid", &place, same_code, id, wanted.code);
        Ok(rule!(m, "code-invalid", at, same_system, id, wanted.system) && ok)
    }

    /// Reports an element that should not be there.
    fn is_absent(&self, m: &mut Messages, path: &Rc<Path>, el: Option<El>, id: &str, args: &[Arg]) -> bool {
        let Some(el) = el else { return true };
        let at = self.enter_report(path, &el, None);
        m.report(Severity::Error, "business-rule", Place::from(&at), id, args);
        false
    }

    // ---- names of codes, as Java's renderer gives them

    fn display_concept(&self, concept: &CodeableConcept) -> Result<Option<String>> {
        let text = concept.text.iter().chain(concept.codings.iter().filter_map(|c| c.display.as_ref()).take(1));
        if let Some(text) = text.into_iter().find(|t| !t.is_empty()) {
            return Ok(Some(text.clone()));
        }
        for c in concept.codings.iter().filter(|c| c.code.is_some() && c.system.is_some()) {
            if let Some(found) = self.look_up(c)?.filter(|t| !t.is_empty()) {
                return Ok(Some(found));
            }
        }
        Ok(match concept.codings.first() {
            Some(c) => c.code.clone(),
            None => Some(String::new()),
        })
    }

    fn display_coding(&self, c: &Coding) -> Result<Option<String>> {
        if c.display.is_some() {
            return Ok(c.display.clone());
        }
        Ok(self.look_up(c)?.filter(|t| !t.is_empty()).or_else(|| c.code.clone()))
    }

    fn look_up(&self, c: &Coding) -> Result<Option<String>> {
        let system = c.system.as_deref().unwrap_or("null");
        if let Some(name) = crate::jurisdictions::display(system, c.code.as_deref().unwrap_or("null")) {
            return Ok(Some(name));
        }
        let options = ValidationOptions::default().with_language("en-US");
        let answer = self.terminology.validate_coding(&options, &Coding { node: None, ..c.clone() }, None)?;
        Ok(answer.display().map(str::to_string).or_else(|| c.code.clone()))
    }
}

/// How a group is scored: its own way, or that of the measure.
fn scoring<'n>(measure: &'n Node, group: &'n Node) -> Option<&'n str> {
    fn code(concept: &Node) -> Option<&str> {
        concept.list("coding").first()?.str_at("code")
    }
    if let Some(own) = group.get("scoring").filter(|s| !tree::is_empty(s)) {
        return code(own);
    }
    fn concept(extension: &Node) -> Option<&Node> {
        let value = tree::choice(extension, "value")?;
        value.value.filter(|_| value.type_name == "CodeableConcept")
    }
    let own = tree::extension_of_part(group, CQM_SCORING).and_then(concept);
    match own.or_else(|| SCORING.iter().find_map(|url| tree::extension(measure, url).and_then(concept))) {
        Some(found) => code(found),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn describes_codes() {
        let read = |s| CodeableConcept::read(&parse(s).unwrap());
        let one = read(r#"{"coding":[{"system":"s","version":"1","code":"c"}],"text":"t"}"#);
        assert_eq!(describe(Some(&one)), "s|1#c: 't'");
        let two = read(r#"{"coding":[{"system":"s","code":"c"},{"code":"d"}]}"#);
        assert_eq!(describe(Some(&two)), "[s#c, null#d]");
        assert_eq!(describe(None), "");
    }

    #[test]
    fn finds_the_scoring_of_a_group() {
        let measure = parse(
            r#"{"extension":[{"url":"http://hl7.org/fhir/4.0/StructureDefinition/extension-Measure.scoring","valueCodeableConcept":{"coding":[{"code":"ratio"}]}}],
                "group":[{},{"scoring":{"coding":[{"code":"cohort"}]}}]}"#,
        )
        .unwrap();
        let groups = measure.list("group");
        assert_eq!(scoring(&measure, &groups[0]), Some("ratio"));
        assert_eq!(scoring(&measure, &groups[1]), Some("cohort"));
    }
}
