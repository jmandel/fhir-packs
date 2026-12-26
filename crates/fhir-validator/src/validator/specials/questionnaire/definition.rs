//! Checks of a questionnaire itself.

use crate::fhirpath::text::{is_integer, ParseNumber};
use crate::validator::specials::resolution_rule;
use super::model::{self, Question};
use crate::json::Node;
use crate::terminology::model::Coding;
use crate::tree;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};
use crate::{hint, rule, warning};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const DERIVATION_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-derivationType";
const DERIVATION_TYPES: &str = "http://hl7.org/fhir/questionnaire-derivationType";
const VALUE_SET_PARAMETER: &str = "http://hl7.org/fhir/tools/StructureDefinition/valueset-parameter";
const BINDING_PARAMETER: &str = "http://hl7.org/fhir/tools/StructureDefinition/binding-parameter";

/// Parameters of value set operations, which can be set without the value set declaring them.
#[rustfmt::skip]
const KNOWN_PARAMETERS: &[&str] = &[
    "abstract", "activeOnly", "check-system-version", "check-valueset-version", "context", "contextDirection",
    "count", "date", "default-valueset-version", "designation", "displayLanguage", "exclude-system",
    "excludeNested", "excludeNotForUI", "excludePostCoordinated", "filter", "filterProperty",
    "force-system-version", "force-valueset-version", "includeDefinition", "includeDesignations", "inferSystem",
    "lenient-display-validation", "manifest", "offset", "property", "system-version", "useSupplement",
    "valueset-membership-only",
];

/// A questionnaire that this one is based on.
struct Base {
    node: Arc<Node>,
    /// Whether items can be added.
    extends: bool,
}

impl Validator {
    pub(in crate::validator::specials) fn check_questionnaire(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let bases = self.questionnaire_bases(m, el, path)?;
        let mut questions = Questions::new();
        index_questions(&mut questions, el);
        self.check_question_list(m, el, &questions, path, &[el.clone()], &bases)
    }

    /// The questionnaires this one is derived from, where it says how.
    fn questionnaire_bases(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<Vec<Base>> {
        let mut bases = Vec::new();
        for (i, e) in el.children_named("derivedFrom").into_iter().enumerate() {
            let at = path.enter(&self.context, e.clone(), Some(i));
            let url = e.value.as_deref();
            resolution_rule(Some(&e))?;
            let found = url.and_then(|u| self.context.fetch_resource("Questionnaire", u, None));
            warning!(m, "business-rule", &at, found.is_some(), "QUESTIONNAIRE_Q_UNKNOWN_DERIVATION", url);
            let Some(found) = found else { continue };
            let ext = e.extension(DERIVATION_TYPE);
            warning!(m, "business-rule", &at, ext.is_some(), "QUESTIONNAIRE_Q_NO_DERIVATION_TYPE", url);
            let Some(ext) = ext else { continue };
            let at = at.enter(&self.context, ext.clone(), None);
            let value = ext.child("value");
            warning!(m, "business-rule", &at, value.is_some(), "QUESTIONNAIRE_Q_NO_DERIVATION_TYPE_VALUE");
            let Some(value) = value else { continue };
            let at = at.enter(&self.context, value.clone(), None);
            let (system, code) = (value.text("system"), value.text("code"));
            let known = code.as_deref().filter(|_| system.as_deref() == Some(DERIVATION_TYPES));
            let null = |s: &Option<String>| s.clone().unwrap_or_else(|| "null".into());
            let full = format!("{}#{}", null(&system), null(&code));
            match known {
                Some("extends") => bases.push(Base { node: found.node, extends: true }),
                Some("compliesWith") => bases.push(Base { node: found.node, extends: false }),
                Some("inspiredBy") => {
                    hint!(m, "business-rule", &at, false, "QUESTIONNAIRE_Q_DERIVATION_TYPE_IGNORED", full);
                }
                _ => {
                    warning!(m, "business-rule", &at, false, "QUESTIONNAIRE_Q_DERIVATION_TYPE_UNKNOWN", full);
                }
            }
        }
        Ok(bases)
    }

    /// `parents` are the elements around the items, nearest first.
    fn check_question_list(
        &self,
        m: &mut Messages,
        holder: &El,
        questions: &Questions,
        path: &Rc<Path>,
        parents: &[El],
        bases: &[Base],
    ) -> Result<bool> {
        let mut ok = true;
        for (i, item) in holder.children_named("item").into_iter().enumerate() {
            let at = path.enter(&self.context, item.clone(), Some(i));
            if self.is_r4_plus() {
                ok &= self.check_conditions(m, &item, questions, &at, parents);
                ok &= self.check_binding_parameters(m, &item, &at)?;
            }
            for base in bases {
                ok &= self.check_against_base(m, &item, &at, base)?;
            }
            let around: Vec<El> = std::iter::once(item.clone()).chain(parents.iter().cloned()).collect();
            ok &= self.check_question_list(m, &item, questions, &at, &around, bases)?;
        }
        Ok(ok)
    }

    /// Whether the questions that decide if an item applies are there, and come before it.
    fn check_conditions(&self, m: &mut Messages, item: &El, questions: &Questions, at: &Rc<Path>, parents: &[El]) -> bool {
        let mut ok = true;
        let code = "business-rule";
        for condition in item.children_named("enableWhen") {
            let link = condition.text("question");
            ok &= rule!(m, code, at, link.is_some(), "Questionnaire_Q_EnableWhen_NoLink");
            let Some(link) = link else { continue };
            let is_outer = question_by_id(item, &link).is_none();
            if !rule!(m, code, at, is_outer, "Questionnaire_Q_EnableWhen_IsInner") {
                ok = false;
                continue;
            }
            let target = questions.get(&link).cloned();
            let id = "Questionnaire_Q_EnableWhen_NoTarget";
            ok &= rule!(m, code, at, target.is_some(), id, &link, item.text("linkId"));
            let Some(target) = target else { continue };
            if !rule!(m, code, at, target != *item, "Questionnaire_Q_EnableWhen_Self") {
                ok = false;
            } else {
                let before = is_before(item, &target, parents);
                warning!(m, code, at, before, "Questionnaire_Q_EnableWhen_After", &link);
            }
        }
        ok
    }

    /// Whether an item gives the parameters that its value set needs.
    fn check_binding_parameters(&self, m: &mut Messages, item: &El, at: &Rc<Path>) -> Result<bool> {
        let Some(answers) = item.child("answerValueSet") else { return Ok(true) };
        let Some(url) = &answers.value else { return Ok(true) };
        let Some(vs) = self.terminology.find_value_set_for(url, resolution_rule(Some(&answers))?, None, None)? else { return Ok(true) };
        let is_declared = |e: &&Node| e.str_at("url") == Some(VALUE_SET_PARAMETER);
        let declared: Vec<&Node> = vs.meta.extensions.iter().filter(is_declared).collect();
        // One that modifies the value set is no parameter for Java, but shows that there are some.
        if declared.is_empty() && !vs.meta.modifier_extensions.iter().any(|e| is_declared(&e)) {
            return Ok(true);
        }
        let mut ok = true;
        let mut matched = Vec::new();
        let given = answers.extensions(BINDING_PARAMETER);
        let name_of = |e: &El| e.extension_text("name");
        for parameter in declared.into_iter().filter(|p| tree::has_extension(p, "name")) {
            let name = tree::extension_text(parameter, "name");
            let found = given.iter().find(|e| name_of(e).as_deref() == name);
            let id = "VALUESET_PARAMETER_MISSING_BINDING_PARAMETER";
            ok &= rule!(m, "business-rule", at, found.is_some(), id, vs.versioned_url(), name);
            matched.extend(found.cloned());
        }
        for e in given.iter().filter(|e| !matched.contains(e)) {
            let name = name_of(e);
            let known = name.as_deref().is_some_and(|n| KNOWN_PARAMETERS.contains(&n));
            let id = "VALUESET_PARAMETER_UNRECOGNISED_BINDING_PARAMETER";
            warning!(m, "business-rule", at, known, id, name, vs.versioned_url());
        }
        Ok(ok)
    }

    /// Compares an item with the one it is derived from.
    fn check_against_base(&self, m: &mut Messages, item: &El, at: &Rc<Path>, base: &Base) -> Result<bool> {
        let code = "business-rule";
        let link = item.text("linkId");
        let link = link.as_deref();
        let url = base.node.str_at("url");
        let Some(q) = link.and_then(|l| model::find(&base.node, l)) else {
            let id = "QUESTIONNAIRE_Q_ITEM_NOT_DERIVED";
            return Ok(rule!(m, "not-found", &*at.literal(), base.extends, id, url, link));
        };
        let mut ok = true;
        let enter = |e: &El| at.enter(&self.context, e.clone(), None);
        if let (Some(kind), Some(e)) = (q.kind(), item.child("type")) {
            let original = q.0.get("_type").and_then(|t| tree::extension_text(t, model::ITEM_TYPE));
            // JAVA-BUG(choice-in-a-derived-questionnaire): the base is converted to R5, and the derived one is not.
            // Right would be to compare the types of one release.
            let same = e.value.as_deref() == Some(original.unwrap_or(kind));
            let id = "QUESTIONNAIRE_Q_ITEM_DERIVED_NC_TYPE";
            ok &= rule!(m, code, &enter(&e), same, id, url, link, kind, e.value.as_deref());
        }
        if let (false, Some(e)) = (q.repeats(), item.child("repeats")) {
            let same = e.value.as_deref() != Some("true");
            ok &= rule!(m, code, &enter(&e), same, "QUESTIONNAIRE_Q_ITEM_DERIVED_NC_REPEATS", url, link);
        }
        if let (true, Some(e)) = (q.required(), item.child("required")) {
            let same = e.value.as_deref() == Some("true");
            ok &= rule!(m, code, &enter(&e), same, "QUESTIONNAIRE_Q_ITEM_DERIVED_NC_REQUIRED", url, link);
        }
        if let Some(first) = tree::primitives(q.0, "definition").first() {
            // Java shows the object that holds the value.
            let first = format!("UriType[{}]", first.text().unwrap_or("null"));
            match item.child("definition") {
                Some(e) => {
                    // JAVA-BUG(definition-of-a-derived-question): the definition is compared with "true", so the hint
                    // is always given. Right would be to compare it with that of the other questionnaire.
                    let same = e.value.as_deref() == Some("true");
                    hint!(m, code, &enter(&e), same, "QUESTIONNAIRE_Q_ITEM_DERIVED_NC_DEFINITION", url, link, first);
                }
                None => {
                    hint!(m, code, at, false, "QUESTIONNAIRE_Q_ITEM_DERIVED_DEFINITION", url, link, first);
                }
            }
        }
        if let Some(most) = q.max_length() {
            match item.child("maxLength") {
                Some(e) => {
                    let length = e.value.as_deref().filter(|v| is_integer(v)).and_then(|v| v.parse_number::<i32>().ok()).unwrap_or(0);
                    let id = "QUESTIONNAIRE_Q_ITEM_DERIVED_NC_MAXLENGTH";
                    ok &= rule!(m, code, &enter(&e), length <= most, id, url, link, most);
                }
                None => ok &= rule!(m, code, at, false, "QUESTIONNAIRE_Q_ITEM_DERIVED_MAXLENGTH", url, link, most),
            }
        }
        Ok(ok & self.check_base_answers(m, item, at, q, url, link)?)
    }

    fn check_base_answers(
        &self,
        m: &mut Messages,
        item: &El,
        at: &Rc<Path>,
        q: Question,
        url: Option<&str>,
        link: Option<&str>,
    ) -> Result<bool> {
        let code = "business-rule";
        let wrong_type = "QUESTIONNAIRE_Q_ITEM_DERIVED_NC_ANSWER_TYPE";
        let mut ok = true;
        if q.options().iter().any(|o| !tree::is_empty(o)) {
            let no_set = !item.has_child("answerValueSet");
            let options = item.children_named("answerOption");
            if !rule!(m, code, at, no_set, wrong_type, url, link, "Option", "ValueSet") {
                ok = false;
            } else {
                let id = "QUESTIONNAIRE_Q_ITEM_DERIVED_ANSWER_OPTIONS";
                ok &= rule!(m, code, at, !options.is_empty(), id, url, link, q.options().len());
            }
            for (i, option) in options.iter().enumerate().filter(|_| no_set) {
                let Some(value) = option.child("value") else { continue };
                let at = at.enter(&self.context, option.clone(), Some(i));
                let type_name = value.fhir_type(&self.context);
                let mut known = false;
                for option in q.options() {
                    known = is_option(option, &value, &type_name)?;
                    if known {
                        break;
                    }
                }
                ok &= rule!(m, code, &at, known, "QUESTIONNAIRE_Q_ITEM_DERIVED_ANSWER_OPTIONS_NEW", url, link);
            }
        }
        if q.value_set().is_some() {
            // Java looks for a single option here, and fails if there are more.
            let no_options = !item.has_child("answerOption");
            ok &= rule!(m, code, at, no_options, wrong_type, url, link, "ValueSet", "Option");
        }
        Ok(ok)
    }
}

/// Whether an answer option of a base questionnaire has this value.
fn is_option(option: &Node, value: &El, type_name: &str) -> Result<bool> {
    let Some(own) = tree::stated_choice(option, "value").filter(|v| v.type_name == type_name) else { return Ok(false) };
    let present = |s: Option<String>| s.filter(|s| !s.is_empty());
    let field = |name: &str| own.value.and_then(|v| v.str_at(name)).filter(|s| !s.is_empty());
    Ok(match type_name {
        "integer" | "date" | "time" | "string" => {
            // `option-without-a-value` in docs/adjudications.json: Java ends at an option without one.
            own.text().is_some_and(|own| Some(own) == value.value.as_deref())
        }
        "Coding" => {
            let own = own.value.map(Coding::read).unwrap_or_default();
            let (system, code) = (present(value.text("system")), present(value.text("code")));
            system.is_some() && code.is_some() && own.system == system && own.code == code
        }
        "Reference" => {
            let identifier = |name: &str| own.value.and_then(|v| v.get("identifier")?.str_at(name)).filter(|s| !s.is_empty());
            let theirs = value.child("identifier");
            let their = |name: &str| present(theirs.as_ref().and_then(|i| i.text(name)));
            let (own_id, their_id) = (
                (identifier("system"), identifier("value")),
                (their("system"), their("value")),
            );
            let reference = field("reference");
            let has_own_id = own.value.and_then(|v| v.get("identifier")).is_some_and(|i| !tree::is_empty(i));
            if reference.is_none() && !has_own_id {
                return Ok(false);
            }
            let same_reference = reference == present(value.text("reference")).as_deref();
            // JAVA-BUG(option-with-part-of-an-identifier): of the identifier in the derived questionnaire only the system and the value are
            // read, so an option whose identifier has neither is not the one that it is derived from.
            let neither = !has_own_id && their_id == (None, None);
            let same_id = own_id.0.is_some()
                && own_id.1.is_some()
                && own_id == (their_id.0.as_deref(), their_id.1.as_deref());
            same_reference && (neither || same_id)
        }
        _ => false,
    })
}

/// The first question with each link id, in the order of the questionnaire.
type Questions = HashMap<String, El>;

fn index_questions(questions: &mut Questions, focus: &El) {
    for item in focus.children_named("item") {
        if let Some(link) = item.text("linkId") {
            questions.entry(link).or_insert_with(|| item.clone());
        }
        index_questions(questions, &item);
    }
}

fn question_by_id(focus: &El, link_id: &str) -> Option<El> {
    focus.children_named("item").into_iter().find_map(|item| {
        if item.text("linkId").as_deref() == Some(link_id) { Some(item) } else { question_by_id(&item, link_id) }
    })
}

/// Whether a question comes before an item, or around it.
fn is_before(item: &El, target: &El, parents: &[El]) -> bool {
    if parents.contains(target) {
        return true;
    }
    let place = |parent: &El, wanted: &El| {
        let mut around = std::iter::once(wanted.clone()).chain(wanted.ancestors());
        let child = around.find(|a| a.parent().as_ref() == Some(parent))?;
        parent.children.iter().position(|c| *c == child.id)
    };
    let places = parents.iter().find_map(|p| Some((place(p, item)?, place(p, target)?)));
    places.is_some_and(|(own, other)| own > other)
}
