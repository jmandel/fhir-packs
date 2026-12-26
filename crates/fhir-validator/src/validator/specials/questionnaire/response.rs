//! Checks of a response against its questionnaire: which items it has, and where.

use super::enable_when::{Answers, Stack};
use super::model::{self, Index, Question, Source};
use crate::timezone::TimeZone;
use crate::fhirpath::temporal::{self, DateTime, Precision};
use crate::json::Node;
use crate::message::Severity;
use crate::characters::JavaText;
use crate::terminology::model::ValueSet;
use crate::validator::node::{El, Key};
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::scope::Scope;
use crate::validator::settings::QuestionnaireMode;
use crate::validator::{Failure, Result, Validator};
use crate::{hint, msg, rule, rule_plural, tree, warning};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const TRANSLATION: &str = "http://hl7.org/fhir/StructureDefinition/translation";
const TARGET_CONSTRAINT: &str = "http://hl7.org/fhir/StructureDefinition/targetConstraint";
const MAX_OCCURS: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-maxOccurs";
const MIN_OCCURS: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-minOccurs";

/// Checks one response.
pub struct Checker<'a> {
    pub v: &'a Validator,
    pub scope: &'a Scope,
    pub source: &'a Source,
    /// Required answers can still be missing.
    pub unfinished: bool,
    pub index: OnceCell<Index<'a>>,
    /// The resource around the questionnaire, once an answer has needed it.
    pub container: OnceCell<Arc<Node>>,
    /// The value sets in it that answers have been looked for in, by their ids.
    pub contained_sets: RefCell<HashMap<String, Arc<ValueSet>>>,
    /// The answers in the response, or in an item of it.
    pub answers: RefCell<HashMap<Key, Rc<Answers>>>,
}

/// An item of the response with its position among all items of its parent.
type Placed = (El, usize);

impl Validator {
    pub(in crate::validator::specials) fn check_questionnaire_response(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let mode = self.settings.questionnaire_mode;
        if mode == QuestionnaireMode::Off {
            return Ok(true);
        }
        let required = mode == QuestionnaireMode::Required;
        let severity = if required { Severity::Error } else { Severity::Information };
        let literal = path.literal();
        let q = el.child("questionnaire");
        // Before R4 this is a Reference.
        let url = q.as_ref().and_then(|q| {
            q.value.clone().filter(|v| !v.is_blank()).or_else(|| q.text("reference").filter(|v| !v.is_blank()))
        });
        let (Some(q), Some(url)) = (q, url) else {
            m.report(severity, "required", (el, literal).into(), "Questionnaire_QR_Q_None", &[]);
            return Ok(!required);
        };
        let source = match url.strip_prefix('#') {
            Some(id) => {
                let node = self.load_contained(m, &literal, el, id, "Questionnaire")?;
                node.map(|node| Source { node, package: None, container: Some((el.clone(), literal.to_string())) })
            }
            None => {
                let found = self.context.fetch_resource("Questionnaire", &url, None);
                found.map(|r| Source { node: r.node, package: r.package, container: None })
            }
        };
        let Some(source) = source else {
            let is_example = url.starts_with("http://example.org") || url.starts_with("https://example.org");
            let severity = match (required, is_example) {
                (true, _) => Severity::Error,
                (_, true) => Severity::Information,
                _ => Severity::Warning,
            };
            m.report(severity, "required", (&q, literal).into(), "Questionnaire_QR_Q_NotFound", &[url.into()]);
            return Ok(!required);
        };
        let unfinished = !matches!(el.text("status").as_deref(), Some("completed" | "amended"));
        // Own text: part of the message about a check that broke off, of which Java has none.
        let period = || "the effective period of its questionnaire".into();
        self.go_on_after(m, path, period, |m| self.check_authored(m, el, path, &source.node).map(|_| true))?;
        let launch_contexts = Rc::new(self.launch_contexts(m, (el, &literal), &source.node)?);
        let stack = Stack { response: el.clone(), launch_contexts, pairs: Vec::new() };
        let (container, contained_sets) = (OnceCell::new(), RefCell::default());
        let checker = Checker { v: self, scope, source: &source, unfinished, index: OnceCell::new(), container, contained_sets, answers: RefCell::default() };
        let mut ok = checker.check_items(m, &source.node, el, path, &stack)?;
        ok &= checker.check_constraints(m, &source.node, None, el, path, &stack)?;
        Ok(ok)
    }

    /// Whether the response was written while the questionnaire was in use.
    fn check_authored(&self, m: &mut Messages, el: &El, path: &Rc<Path>, questionnaire: &Node) -> Result<()> {
        let Some(period) = questionnaire.get("effectivePeriod").filter(|p| !tree::is_empty(p)) else { return Ok(()) };
        let Some(authored) = el.child("authored") else { return Ok(()) };
        let at = path.push(&self.context, authored.clone(), None, None, None);
        let read = |text: &str| DateTime::parse(temporal::Kind::DateTime, text, self.engine.settings.zone);
        // In Java the lack of a date ends the validation. The same goes for a limit.
        let Some(value) = authored.value.as_deref().filter(|t| !temporal::is_blank(t)).map(read).transpose()? else { return Ok(()) };
        for (name, id) in [("end", "QUESTIONNAIRE_QR_AUTHOR_END"), ("start", "QUESTIONNAIRE_QR_AUTHOR_START")] {
            let Some(limit) = period.str_at(name).filter(|t| !temporal::is_blank(t)).map(read).transpose()? else { continue };
            let fits = if name == "end" { !limit.starts_before(&value) } else { !value.starts_before(&limit) };
            let zone = self.engine.settings.zone;
            warning!(m, "business-rule", &at, fits, id, show_time(&value, zone), show_time(&limit, zone));
        }
        Ok(())
    }
}

/// A date and time as Java shows it to people, in the zone it runs in.
fn show_time(t: &DateTime, zone: TimeZone) -> String {
    if t.precision() <= Precision::Day {
        return t.text().to_string();
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let text = t.text_in(zone);
    let number = |from: usize, to: usize| text[from..to].parse::<usize>().unwrap_or(0);
    let hour = number(11, 13);
    let (half, hour) = (if hour < 12 { "AM" } else { "PM" }, if hour % 12 == 0 { 12 } else { hour % 12 });
    let month = MONTHS[(number(5, 7) - 1) % 12];
    format!("{month} {}, {}, {hour}:{}:{} {half}", number(8, 10), number(0, 4), &text[14..16], &text[17..19])
}

impl<'a> Checker<'a> {
    pub fn enter(&self, path: &Rc<Path>, el: &El, count: Option<usize>) -> Rc<Path> {
        path.push(&self.v.context, el.clone(), count, None, None)
    }

    pub fn index(&self) -> &Index<'a> {
        self.index.get_or_init(|| Index::new(&self.source.node))
    }

    /// Checks the items in `holder` against those that `definition` has.
    pub fn check_items(
        &self,
        m: &mut Messages,
        definition: &'a Node,
        holder: &El,
        path: &Rc<Path>,
        stack: &Stack<'a>,
    ) -> Result<bool> {
        let mut ok = true;
        let mut known: HashMap<String, Vec<Placed>> = HashMap::new();
        let mut last = 0;
        // The first of those with the same id counts.
        let mut places: HashMap<&str, usize> = HashMap::new();
        for (index, question) in model::items(definition).enumerate() {
            question.link_id().map(|link| places.entry(link).or_insert(index));
        }
        for (counter, item) in holder.children_named("item").into_iter().enumerate() {
            let at = (&item, path.literal());
            let link = item.text("linkId").filter(|l| !l.is_empty());
            ok &= rule!(m, "required", at.clone(), link.is_some(), "Questionnaire_QR_Item_NoLinkId");
            let Some(link) = link else { continue };
            if let Some(&index) = places.get(link.as_str()) {
                ok &= rule!(m, "structure", at, index >= last, "Questionnaire_QR_Item_Order");
                last = index;
                known.entry(link).or_default().push((item, counter));
            } else if let Some(question) = self.index().find(&link) {
                let text = format!("Structural Error: item with linkid {link} is in the wrong place");
                ok &= rule!(m, "structure", at, false, &text);
                let inner = self.enter(path, &item, Some(counter));
                self.check_item(m, question, &item, &inner, &stack.push(question, &item), true)?;
            } else {
                ok &= rule!(m, "not-found", at, false, "Questionnaire_QR_Item_NotFound", link);
            }
        }
        for question in model::items(definition) {
            let found = question.link_id().and_then(|l| known.get(l));
            ok &= self.check_question(m, question, found.map(Vec::as_slice), holder, path, stack)?;
        }
        Ok(ok)
    }

    /// Checks everything the response has for one question: whether it should be there at all, and
    /// how often.
    fn check_question(
        &self,
        m: &mut Messages,
        question: Question<'a>,
        found: Option<&[Placed]>,
        holder: &El,
        path: &Rc<Path>,
        stack: &Stack<'a>,
    ) -> Result<bool> {
        let mut ok = true;
        let as_enabled = |el: &El| path.enter(&self.v.context, el.clone(), el.index);
        let (first, at) = match found.and_then(|f| f.first()) {
            Some((el, _)) => (el, as_enabled(el).literal()),
            None => (holder, path.literal()),
        };
        let mut enabled = None;
        let find = |_: &mut Messages| {
            enabled = Some(self.is_enabled(question, stack)?);
            Ok(true)
        };
        ok &= self.v.go_on_after(m, (first, at.clone()), || name_of(question), find)?;
        if let Some(Err(reason)) = &enabled {
            let id = "Questionnaire_QR_Item_EnableWhen_Uncheckable";
            warning!(m, "incomplete", (first, at), false, id, question.link_id(), reason);
        }
        // Without an answer to that, nothing is said about what depends on it.
        let enabled = enabled.map(|e| e.unwrap_or(true));
        let Some(found) = found else {
            if enabled == Some(true) && question.required() {
                let text = msg!("Questionnaire_QR_Item_Missing", question.link_id());
                let severity = if self.unfinished { Severity::Warning } else { Severity::Error };
                m.report(severity, "required", (holder, path.literal()).into(), &text, &[]);
                ok &= self.unfinished;
            }
            return Ok(ok);
        };
        for (el, _) in found.iter().filter(|_| enabled == Some(false)) {
            // An item without content counts as absent.
            if !el.children_named("answer").is_empty() || !el.children_named("item").is_empty() {
                let id = "Questionnaire_QR_Item_NotEnabled2";
                ok &= rule!(m, "invalid", &as_enabled(el), false, id, question.link_id());
            }
        }
        if let [_, second, ..] = found {
            let at = (&second.0, path.literal());
            let id = "Questionnaire_QR_Item_OnlyOneI";
            ok &= rule_plural!(m, "invalid", at, question.repeats(), found.len(), id, question.link_id());
        }
        for (el, counter) in found {
            let inner = self.enter(path, el, Some(*counter));
            ok &= self.check_item(m, question, el, &inner, &stack.push(question, el), enabled.is_some())?;
        }
        Ok(ok)
    }

    /// Checks one item: its text, its answers and what is nested in it. `is_known`: whether it is enabled can be found out.
    fn check_item(
        &self,
        m: &mut Messages,
        question: Question<'a>,
        el: &El,
        path: &Rc<Path>,
        stack: &Stack<'a>,
        is_known: bool,
    ) -> Result<bool> {
        let at = || (el, path.literal());
        let link = question.link_id();
        let name = || name_of(question);
        let same_text = has_text(question, el.text("text").as_deref());
        let mut ok = rule!(m, "invalid", at(), same_text, "Questionnaire_QR_Item_Text", link);
        let answers = el.children_named("answer");
        let complete = !answers.is_empty() || !question.required() || question.is_group();
        if self.unfinished {
            warning!(m, "required", at(), complete, "Questionnaire_QR_Item_Missing", link);
        } else if is_known {
            let check = |m: &mut Messages| {
                let complete = !self.is_enabled(question, stack)?.unwrap_or(true) || complete;
                Ok(rule!(m, "required", at(), complete, "Questionnaire_QR_Item_Missing", link))
            };
            ok &= self.v.go_on_after(m, at(), name, check)?;
        }
        if let [_, second, ..] = answers.as_slice() {
            let id = "Questionnaire_QR_Item_OnlyOneA";
            ok &= rule!(m, "invalid", (second, path.literal()), question.repeats(), id);
        }
        let count = answers.len();
        ok &= self.v.go_on_after(m, path, name, |m| check_count(m, question, count, path))?;
        for (i, answer) in answers.iter().enumerate() {
            let inner = self.enter(path, answer, Some(i));
            ok &= self.v.go_on_after(m, &inner, name, |m| self.check_answer(m, question, answer, path, &inner, count))?;
            if !question.is_group() {
                ok &= self.check_items(m, question.0, answer, path, stack)?;
            }
        }
        ok &= self.check_nested(m, question, el, path, stack)?;
        ok &= self.check_constraints(m, question.0, Some(question), el, path, stack)?;
        Ok(ok)
    }

    /// Only groups have items directly in them.
    fn check_nested(
        &self,
        m: &mut Messages,
        question: Question<'a>,
        el: &El,
        path: &Rc<Path>,
        stack: &Stack<'a>,
    ) -> Result<bool> {
        let none = el.children_named("item").is_empty();
        let at = || (el, path.literal());
        let link = question.link_id();
        match question.kind() {
            None => {
                m.report(Severity::Fatal, "required", at().into(), "Questionnaire_QR_Item_NoType", &[link.into()]);
                Ok(false)
            }
            Some("display") => Ok(rule!(m, "structure", at(), none, "Questionnaire_QR_Item_Display", link)),
            Some("group") => {
                let complete = !question.required() || !none;
                let ok = rule!(m, "invariant", path, complete, "QUESTIONNAIRE_QR_ITEM_GROUP_REQUIRED");
                Ok(self.check_items(m, question.0, el, path, stack)? && ok)
            }
            Some(_) => Ok(rule!(m, "structure", at(), none, "Questionnaire_QR_Item_GroupAnswer", link)),
        }
    }

    /// Checks the constraints of an item, or of the questionnaire, on what is there for it.
    fn check_constraints(
        &self,
        m: &mut Messages,
        definition: &'a Node,
        question: Option<Question<'a>>,
        focus: &El,
        path: &Rc<Path>,
        stack: &Stack<'a>,
    ) -> Result<bool> {
        let mut ok = true;
        // Own text: part of the message about a check that broke off, of which Java has none.
        let name = || question.map_or_else(|| "its questionnaire".into(), name_of);
        for constraint in model::extensions(definition, TARGET_CONSTRAINT) {
            let check = |m: &mut Messages| self.check_constraint(m, constraint, question, focus, path, stack);
            ok &= self.v.go_on_after(m, (focus, path.literal()), name, check)?;
        }
        Ok(ok)
    }

    fn check_constraint(
        &self,
        m: &mut Messages,
        constraint: &Node,
        question: Option<Question<'a>>,
        focus: &El,
        path: &Rc<Path>,
        stack: &Stack<'a>,
    ) -> Result<bool> {
        let text = |name: &str| tree::stated_extension_text(constraint, name).map_err(Failure::Exception);
        let (key, human, severity) = (text("key")?, text("human")?, text("severity")?);
        let value = tree::only_extension(constraint, "expression").map_err(Failure::Exception)?.and_then(model::value);
        let value = value.filter(|v| v.type_name == "Expression").and_then(|v| v.value);
        let field = |name: &str| value.and_then(|v| v.str_at(name)).filter(|s| !s.is_empty());
        let Some(expression) = field("expression") else { return Ok(true) };
        let label = key.unwrap_or("?");
        let at = || (focus, path.literal());
        if let Some(language) = field("language").filter(|l| *l != "text/fhirpath") {
            let id = "QUESTIONNAIRE_QR_TARGET_CONSTRAINT_LANGUAGE";
            hint!(m, "informational", at(), false, id, label, language);
            return Ok(true);
        }
        match self.evaluate(question, stack, focus, expression) {
            Err(reason) => {
                let id = "QUESTIONNAIRE_QR_TARGET_CONSTRAINT_UNCHECKABLE";
                warning!(m, "incomplete", at(), false, id, label, reason);
            }
            Ok(true) => {}
            Ok(false) => {
                let id = "QUESTIONNAIRE_QR_TARGET_CONSTRAINT_FAILED";
                let human = human.unwrap_or(expression);
                if severity == Some("error") && !self.unfinished {
                    return Ok(rule!(m, "invariant", at(), false, id, label, human));
                } else {
                    warning!(m, "invariant", at(), false, id, label, human);
                }
            }
        }
        Ok(true)
    }

    /// The resource that the questionnaire's contained resources are in.
    pub fn container(&self) -> Result<Arc<Node>> {
        match &self.source.container {
            None => Ok(self.source.node.clone()),
            Some(_) if self.container.get().is_some() => Ok(self.container.get().unwrap().clone()),
            Some((el, _)) => {
                let release = crate::convert::Release::of(&self.v.context.version).unwrap_or(crate::convert::Release::R6);
                let node = el.to_node(&self.v.context, Some(release));
                let node = Arc::new(crate::convert::to_current(node, &self.v.context.version)?);
                Ok(self.container.get_or_init(|| node).clone())
            }
        }
    }
}

fn name_of(question: Question) -> String {
    format!("the question {}", question.link_id().unwrap_or("without a linkId"))
}

/// Checks how often an item is answered.
fn check_count(m: &mut Messages, question: Question, count: usize, path: &Rc<Path>) -> Result<bool> {
    let mut ok = true;
    if question.extension(MAX_OCCURS).is_some() {
        let most = question.integer(MAX_OCCURS)?;
        let fits = most < 0 || count as i64 <= i64::from(most);
        ok &= rule!(m, "invalid", path, fits, "QUESTIONNAIRE_QR_ITEM_MAX_OCCURS", most, count);
    }
    if question.extension(MIN_OCCURS).is_some() {
        let least = question.integer(MIN_OCCURS)?;
        let fits = least < 0 || count as i64 >= i64::from(least);
        ok &= rule!(m, "invalid", path, fits, "QUESTIONNAIRE_QR_ITEM_MIN_OCCURS", least, count);
    }
    Ok(ok)
}

/// Whether an item has the text of its question, or a translation of it.
fn has_text(question: Question, text: Option<&str>) -> bool {
    let Some(text) = text.filter(|t| !t.is_empty()) else { return true };
    let translations = tree::extra(question.0, "text").into_iter().flat_map(|e| model::extensions(e, TRANSLATION));
    let mut translations = translations.filter_map(|t| tree::extension_text(t, "content"));
    question.0.str_at("text") == Some(text) || translations.any(|t| t == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_times_as_java_does() {
        let show = |s| show_time(&DateTime::parse(temporal::Kind::DateTime, s, TimeZone::default()).unwrap(), TimeZone::Fixed(-360));
        assert_eq!(show("2021-12"), "2021-12");
        assert_eq!(show("2021-12-01T00:05:09Z"), "Nov 30, 2021, 6:05:09 PM");
        assert_eq!(show("2021-02-11T13:45:00.123+05:00"), "Feb 11, 2021, 2:45:00 AM");
    }
}
