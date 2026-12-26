//! Which items of a questionnaire apply, given the answers so far.

use crate::characters::JavaText;
use crate::fhirpath::text::ParseNumber;
use crate::context::Context;
use crate::timezone::TimeZone;
use crate::validator::nulls::null_pointer;
use super::model::{self, Question};
use super::response::Checker;
use crate::fhirpath::decimal::{decimal_error, BigDecimal};
use crate::fhirpath::item::Object;
use crate::fhirpath::node::{Constant, Function, Id, Kind};
use crate::fhirpath::temporal::{self, DateTime};
use crate::fhirpath::{Expression, Focus, Item};
use crate::json::Node;
use crate::terminology::java;
use crate::tree::{self, Choice};
use crate::validator::host::ScopeHost;
use crate::validator::node::El;
use crate::validator::{Failure, Result};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

const FINNISH: &str = "http://phr.kanta.fi/StructureDefinition/fiphr-ext-questionnaire-enablewhen";
const SDC: &str = "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaire-enableWhenExpression";
const VARIABLE: &str = "http://hl7.org/fhir/StructureDefinition/variable";

/// Names that FHIRPath resolves itself.
const SYSTEM_VARIABLES: &[&str] = &["sct", "loinc", "ucum", "resource", "rootResource", "context", "us-zip"];

pub type Variables = Vec<(String, Vec<Item>)>;

fn define(variables: &mut Variables, name: &str, value: Vec<Item>) {
    match variables.iter_mut().find(|(n, _)| n == name) {
        Some((_, old)) => *old = value,
        None => variables.push((name.to_string(), value)),
    }
}

/// The items around the one being checked, each with its question.
#[derive(Clone)]
pub struct Stack<'a> {
    pub response: El,
    pub launch_contexts: Rc<Variables>,
    pub pairs: Vec<(Question<'a>, El)>,
}

impl<'a> Stack<'a> {
    pub fn push(&self, question: Question<'a>, item: &El) -> Stack<'a> {
        let mut inner = self.clone();
        inner.pairs.push((question, item.clone()));
        inner
    }
}

/// The value of a condition, or why it cannot be told.
pub type Outcome = std::result::Result<bool, String>;

impl<'a> Checker<'a> {
    /// Whether an item applies. If that cannot be told, the reason is given, and it is to be treated
    /// as one that does.
    pub fn is_enabled(&self, question: Question<'a>, stack: &Stack<'a>) -> Result<Outcome> {
        if question.extension(FINNISH).is_some() || question.extension(SDC).is_some() {
            return match condition_expression(question)? {
                Err(reason) => Ok(Err(reason)),
                Ok(e) => Ok(self.evaluate(Some(question), stack, &stack.response, e)),
            };
        }
        let conditions = question.0.list("enableWhen");
        if conditions.is_empty() {
            return Ok(Ok(true));
        }
        let results = conditions.iter().map(|c| self.holds(question, stack, c));
        let results = results.collect::<Result<Vec<bool>>>()?;
        Ok(Ok(match question.0.str_at("enableBehavior") {
            Some("any") => results.contains(&true),
            _ if results.len() == 1 => results[0],
            Some("all") => !results.contains(&false),
            _ => true,
        }))
    }

    // ---- expressions

    /// Evaluates a boolean expression of the questionnaire on the response or an item of it, with
    /// the variables that `question`, or the questionnaire itself, can use.
    pub fn evaluate(
        &self,
        question: Option<Question<'a>>,
        stack: &Stack<'a>,
        focus: &El,
        expression: &str,
    ) -> Outcome {
        let mut unresolved = Vec::new();
        let variables = self.variables(question, stack, &mut unresolved);
        let explain = |text: String| match unresolved.is_empty() {
            true => text,
            false => {
                let names = unresolved.join(", ");
                format!("{text} (these variables could not be evaluated either: {names})")
            }
        };
        let parsed = self.v.caught(self.v.parse(expression)).map_err(explain)?;
        let mut defined = Vec::new();
        defined_names(&parsed, Some(parsed.root), &mut defined);
        defined.extend(variables.iter().map(|(n, _)| n.clone()));
        let mut unknown = Vec::new();
        unknown_names(&parsed, Some(parsed.root), &defined, &mut unknown);
        if !unknown.is_empty() {
            return Err(describe_unknown(&unknown, &unresolved));
        }
        let (response, host) = (stack.response.item(), self.host());
        let focus = Focus { variables, ..Focus::new(focus.item(), response.clone(), response) };
        let result = self.v.engine.evaluate_to_bool(&parsed, &focus, &host);
        self.v.caught(result).map(|(holds, _)| holds).map_err(explain)
    }

    fn host(&self) -> ScopeHost<'a> {
        ScopeHost { validator: self.v, scope: self.scope }
    }

    /// The variables that apply to an item. Those declared further in hide others of the same name,
    /// and can use those before them. `unresolved` gets the names of those that fail.
    fn variables(&self, question: Option<Question<'a>>, stack: &Stack<'a>, unresolved: &mut Vec<String>) -> Variables {
        let mut variables = (*stack.launch_contexts).clone();
        let object = |structure| Object::resource_as(self.source.node.clone(), structure);
        if let Some(object) = self.v.current_questionnaire().and_then(object) {
            let whole = Item::Object(object);
            define(&mut variables, "questionnaire", vec![whole.clone()]);
            if let Some(question) = question {
                let found = self.find_item(&whole, question);
                define(&mut variables, "qitem", found.into_iter().collect());
            }
        }
        let around = stack.pairs.iter().map(|(q, _)| q.0);
        let holders = std::iter::once(&*self.source.node).chain(around).chain(question.map(|q| q.0));
        for declared in holders.flat_map(|h| model::extensions(h, VARIABLE)) {
            let Some(e) = model::value(declared).filter(|v| v.type_name == "Expression").and_then(|v| v.value) else {
                continue;
            };
            let text = |name: &str| e.str_at(name).filter(|s| !s.is_empty());
            let (Some(name), Some(expression)) = (text("name"), text("expression")) else { continue };
            if text("language") != Some("text/fhirpath") {
                continue;
            }
            match self.variable(stack, &variables, expression) {
                Ok(items) => {
                    define(&mut variables, name, items);
                    unresolved.retain(|n| n != name);
                }
                Err(_) => {
                    variables.retain(|(n, _)| n != name);
                    if !unresolved.iter().any(|n| n == name) {
                        unresolved.push(name.to_string());
                    }
                }
            }
        }
        variables
    }

    fn variable(&self, stack: &Stack, variables: &Variables, expression: &str) -> std::result::Result<Vec<Item>, String> {
        let parsed = self.v.caught(self.v.parse(expression))?;
        let base = stack.response.item();
        let focus = Focus { variables: variables.clone(), ..Focus::new(base.clone(), base.clone(), base) };
        let found = self.v.engine.evaluate(&parsed, &focus, &self.host());
        self.v.caught(found).map(|o| o.items)
    }

    fn find_item(&self, holder: &Item, question: Question) -> Option<Item> {
        let mut items = Vec::new();
        holder.children(&self.v.engine.model, "item", &mut items);
        items.into_iter().find_map(|item| {
            let is_it = matches!(&item, Item::Object(o) if o.node().is_some_and(|n| std::ptr::eq(n, question.0)));
            if is_it { Some(item) } else { self.find_item(&item, question) }
        })
    }

    // ---- conditions

    /// Whether any answer to the question that a condition is about satisfies it.
    fn holds(&self, question: Question<'a>, stack: &Stack, condition: &Node) -> Result<bool> {
        let all = self.answers_for(question, stack, condition);
        let answers = all.as_ref().and_then(|a| a.get(condition.str_at("question")?));
        let expected = tree::stated_choice(condition, "answer");
        let operator = condition.str_at("operator");
        if operator == Some("exists") {
            let wanted = expected.filter(|e| e.type_name == "boolean");
            let Some(wanted) = wanted else { return Err(exception("Exists-operator requires answerBoolean")) };
            return Ok((wanted.text() == Some("true")) != answers.is_none_or(|a| a.parts.is_empty()));
        }
        let Some(answers) = answers else { return Ok(false) };
        let wanted = expected.as_ref().filter(|_| operator == Some("=")).and_then(answer_key);
        let by_key = wanted.as_ref().and_then(|(t, _)| answers.of_type(t, &self.v.context));
        let Some(((_, key), by_key)) = wanted.as_ref().zip(by_key) else {
            for answer in &answers.parts {
                if self.satisfies(answer, expected, operator)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        };
        for i in by_key.get(&**key).into_iter().flatten() {
            if self.satisfies(&answers.parts[*i], expected, operator)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The answers in the innermost item of the response that can hold both this question and the one that a condition is
    /// about.
    fn answers_for(&self, question: Question<'a>, stack: &Stack, condition: &Node) -> Option<Rc<Answers>> {
        let index = self.index();
        let target = index.find(condition.str_at("question")?)?;
        let holder = match index.common_group(question, target) {
            None => Some(&stack.response),
            Some(group) => stack.pairs.iter().rev().find(|(q, _)| *q == group).map(|(_, item)| item),
        };
        let holder = holder?;
        let known = self.answers.borrow().get(&holder.key()).cloned();
        Some(known.unwrap_or_else(|| {
            let mut found = Answers::new();
            find_answers(holder, &mut found);
            let found = Rc::new(found);
            self.answers.borrow_mut().insert(holder.key(), found.clone());
            found
        }))
    }

    fn satisfies(&self, answer: &El, expected: Option<Choice>, operator: Option<&str>) -> Result<bool> {
        let type_name = answer.fhir_type(&self.v.context);
        if type_name == "Extension" || type_name == "BackboneElement" {
            return Ok(false);
        }
        // Java crashes if the condition lacks the answer, its value or the operator (`condition-without-a-part`).
        let Some(expected) = expected else { return Ok(false) };
        let against_nothing = |is_same: bool| match operator {
            Some("=") => is_same,
            Some("!=") => !is_same,
            _ => false,
        };
        if expected.type_name != type_name {
            // Java stops here. The type of the answer is checked elsewhere.
            return Ok(false);
        }
        let zone = self.v.engine.settings.zone;
        let order = match type_name.as_str() {
            "Coding" => {
                let wanted = expected.value;
                let field = |name: &str| wanted.and_then(|w| w.str_at(name)).filter(|s| !s.is_empty());
                let system = field("system").is_none_or(|s| answer.text("system").as_deref() == Some(s));
                let same = system && answer.text("code").as_deref() == field("code");
                return match operator {
                    Some("=") => Ok(same),
                    Some("!=") => Ok(!same),
                    _ => Err(exception("Bad operator for Coding comparison")),
                };
            }
            "Quantity" => {
                let number = |t: Option<&str>| t.and_then(BigDecimal::parse);
                if let Some(t) = answer.text("value").filter(|t| !t.is_empty() && number(Some(t)).is_none()) {
                    return Err(exception(&decimal_error(&t)));
                }
                let wanted = expected.value.and_then(|v| v.get("value")).and_then(Node::primitive_text);
                let actual = number(answer.text("value").as_deref());
                match (actual, number(wanted)) {
                    (Some(a), Some(b)) => a.compare(&b),
                    (a, b) => return Ok(against_nothing(a.is_none() && b.is_none())),
                }
            }
            _ if !expected.is_primitive() => {
                // Java's text: Class.toString of the Java machine.
                let class = format!("class org.hl7.fhir.model.core.{type_name}");
                return Err(exception(&format!("Unimplemented answer type: {class}")));
            }
            // An empty text is a date without a value.
            _ => match (answer.value.as_deref().filter(|a| !a.is_empty() || !is_date(&type_name)), expected.text()) {
                (Some(a), Some(b)) => compare(&type_name, a, b, zone)?,
                (None, b) => {
                    return match operator {
                        Some("=") => Ok(b.is_none()),
                        Some("!=") => Ok(b.is_some()),
                        _ => Err(exception("Bad operator for PrimitiveType comparison")),
                    }
                }
                (Some(_), None) => return Ok(against_nothing(false)),
            },
        };
        match operator {
            Some("=") => Ok(order.is_eq()),
            Some("!=") => Ok(order.is_ne()),
            Some(">=") => Ok(order.is_ge()),
            Some("<=") => Ok(order.is_le()),
            Some("<") => Ok(order.is_lt()),
            Some(">") => Ok(order.is_gt()),
            _ => Ok(false),
        }
    }
}

fn exception(text: &str) -> Failure {
    Failure::Exception(text.to_string())
}

/// Compares an answer with a value from the questionnaire as the Java classes for their type do.
fn compare(type_name: &str, a: &str, b: &str, zone: TimeZone) -> Result<Ordering> {
    let number = |s: &str| BigDecimal::parse(s).ok_or_else(|| exception(&decimal_error(s)));
    let moment = |kind| -> Result<Ordering> {
        let (x, y) = (DateTime::parse_any(kind, a, zone)?, DateTime::parse(kind, b, zone)?);
        Ok(match (x.starts_before(&y), y.starts_before(&x)) {
            (true, _) => Ordering::Less,
            (_, true) => Ordering::Greater,
            _ => Ordering::Equal,
        })
    };
    match type_name {
        "boolean" => match a.java_trim() {
            "true" | "false" => Ok((a.java_trim() == "true").cmp(&(b == "true"))),
            _ => Err(exception(&format!("Invalid boolean string: '{a}'"))),
        },
        "integer" | "positiveInt" | "unsignedInt" if a.parse_number::<i32>().is_err() => {
            Err(exception(&format!("java.lang.NumberFormatException: For input string: \"{a}\"")))
        }
        "integer" | "decimal" | "positiveInt" | "unsignedInt" | "integer64" => Ok(number(a)?.compare(&number(b)?)),
        "date" => moment(temporal::Kind::Date),
        "dateTime" => moment(temporal::Kind::DateTime),
        "instant" => moment(temporal::Kind::Instant),
        _ => Ok(java::compare(a, b)),
    }
}

fn is_date(type_name: &str) -> bool {
    matches!(type_name, "date" | "dateTime" | "instant")
}

/// Everything inside the answers to each question, by its link id.
pub type Answers = HashMap<String, Given>;

/// What the answers to one question have in them.
#[derive(Default)]
pub struct Given {
    parts: Vec<El>,
    by_key: OnceCell<Option<(String, ByKey)>>,
}

/// Where the values are that have a text or number, or the code of a coding. Those without one are with those that have an empty one.
type ByKey = HashMap<Box<str>, Vec<usize>>;

impl Given {
    /// The values by what decides whether they are equal, if all are of this type, so that no comparison can fail.
    fn of_type(&self, type_name: &str, context: &Context) -> Option<&ByKey> {
        let made = self.by_key.get_or_init(|| {
            let (mut name, mut by_key) = (None, ByKey::new());
            for (i, part) in self.parts.iter().enumerate() {
                let t = part.fhir_type(context);
                if t == "Extension" || t == "BackboneElement" {
                    continue;
                }
                let key = match t.as_str() {
                    "Coding" => part.text("code"),
                    "integer" => Some(part.value.as_deref()?.parse::<i32>().ok()?.to_string()),
                    _ => part.value.as_deref().map(str::to_string),
                };
                if *name.get_or_insert_with(|| t.clone()) != t {
                    return None;
                }
                by_key.entry(key.unwrap_or_default().into()).or_default().push(i);
            }
            Some((name?, by_key))
        });
        made.as_ref().filter(|(name, _)| name == type_name).map(|(_, by_key)| by_key)
    }
}

/// The type and the text or code of an expected answer, for the types of which only those with the same can be equal to it.
fn answer_key<'n>(expected: &Choice<'n>) -> Option<(&'n str, Cow<'n, str>)> {
    let name = expected.type_name;
    if name == "Coding" {
        return Some((name, expected.value.and_then(|v| v.str_at("code")).unwrap_or_default().into()));
    }
    if name == "integer" {
        return Some((name, expected.text()?.parse::<i32>().ok()?.to_string().into()));
    }
    let text = matches!(name, "string" | "uri" | "code" | "time" | "url" | "canonical" | "markdown" | "id");
    expected.text().filter(|_| text).map(|t| (name, t.into()))
}

/// Finds answers at any depth. Java also looks at the item itself, for a question directly inside the one it depends on.
fn find_answers(focus: &El, found: &mut Answers) {
    let add = |item: &El, found: &mut Answers| {
        let Some(link) = item.text("linkId") else { return };
        let answers = item.children_named("answer");
        found.entry(link).or_default().parts.extend(answers.iter().flat_map(|a| a.all_children().collect::<Vec<_>>()));
    };
    for item in focus.children_named("item") {
        add(&item, found);
        find_answers(&item, found);
    }
    for answer in focus.children_named("answer") {
        find_answers(&answer, found);
    }
    add(focus, found);
}

/// The expression that decides whether an item applies, or why it cannot be used.
fn condition_expression(question: Question<'_>) -> Result<std::result::Result<&str, String>> {
    if question.extension(FINNISH).is_some() {
        // Java fails without a value, but not where it takes that for a failure of the expression. An expression that is
        // there twice is one.
        return Ok(tree::stated_extension_text_of_part(question.0, FINNISH).map(Option::unwrap_or_default));
    }
    let value = question.single(SDC)?.and_then(model::value);
    let e = match &value {
        Some(v) if v.type_name == "Expression" => v.value,
        Some(v) => {
            // JAVA-BUG(enable-when-that-is-no-expression): the value of the extension is taken for an Expression without
            // a look, which ends the validation. Right would be the message that the condition cannot be evaluated.
            // Without a value it is the same (below).
            let text = crate::message::cast_error(&v.java_class(), "org.hl7.fhir.model.core.Expression");
            return Err(Failure::Exception(text));
        }
        None => return Err(null_pointer("org.hl7.fhir.model.core.Expression.getLanguage()", "\"expr\"")),
    };
    let language = e.and_then(|e| e.str_at("language"));
    if language != Some("text/fhirpath") {
        let language = language.unwrap_or("null");
        return Ok(Err(format!("Unsupported language '{language}' for enableWhen extension {SDC}")));
    }
    Ok(Ok(e.and_then(|e| e.str_at("expression")).unwrap_or_default()))
}

/// Visits a node and all that hang off it, in Java's order.
fn visit(e: &Expression, id: Option<Id>, f: &mut dyn FnMut(&Expression, Id)) {
    let Some(id) = id else { return };
    f(e, id);
    let node = &e[id];
    for p in node.parameters() {
        visit(e, Some(*p), f);
    }
    visit(e, node.inner, f);
    if let Kind::Group(group) = node.kind {
        visit(e, Some(group), f);
    }
    visit(e, node.next, f);
}

/// Names that an expression defines for itself.
fn defined_names(e: &Expression, root: Option<Id>, names: &mut Vec<String>) {
    visit(e, root, &mut |e, id| {
        let node = &e[id];
        let first = node.parameters().first().filter(|_| node.function() == Some(Function::DefineVariable));
        let is_literal = |n: &&Id| !matches!(e[**n].kind, Kind::Constant(Constant::Named(_)));
        names.extend(first.filter(is_literal).and_then(|n| e[*n].constant_text()));
    });
}

/// Names that an expression uses and that nothing defines.
fn unknown_names(e: &Expression, root: Option<Id>, defined: &[String], unknown: &mut Vec<String>) {
    visit(e, root, &mut |e, id| {
        let Kind::Constant(Constant::Named(name)) = &e[id].kind else { return };
        let Some(name) = name.strip_prefix('%') else { return };
        let known = name.starts_with(['`', '"'])
            || SYSTEM_VARIABLES.contains(&name)
            || defined.iter().chain(unknown.iter()).any(|n| n == name);
        if !known {
            unknown.push(name.to_string());
        }
    });
}

fn describe_unknown(unknown: &[String], unresolved: &[String]) -> String {
    let names: Vec<String> = unknown.iter().map(|n| format!("%{n}")).collect();
    let verb = if unknown.len() == 1 { "is" } else { "are" };
    let mut text = format!(
        "it refers to {}, which {verb} not available when validating a QuestionnaireResponse on its own",
        names.join(", ")
    );
    if !unresolved.is_empty() {
        text += &format!("; these variables could not be evaluated either: {}", unresolved.join(", "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fhirpath::parser::{parse, Options};

    #[test]
    fn tells_which_names_an_expression_needs() {
        let e = parse("%a.where(x = %b).exists() and defineVariable('b', 1).y = (%c | %resource)", Options::default());
        let e = e.unwrap();
        let (mut defined, mut unknown) = (Vec::new(), Vec::new());
        defined_names(&e, Some(e.root), &mut defined);
        unknown_names(&e, Some(e.root), &defined, &mut unknown);
        assert_eq!((defined, unknown), (vec!["b".to_string()], vec!["a".to_string(), "c".to_string()]));
    }

    #[test]
    fn compares_by_type() {
        assert!(compare("integer", "10", "9", TimeZone::default()).unwrap().is_gt());
        assert!(compare("string", "10", "9", TimeZone::default()).unwrap().is_lt());
        assert!(compare("decimal", "1.0", "1.00", TimeZone::default()).unwrap().is_eq());
        assert!(compare("date", "2020", "2020-01-01", TimeZone::default()).unwrap().is_eq());
    }
}
