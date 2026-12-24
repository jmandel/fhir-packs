//! Runs expressions.

use super::engine::{cda_url, fail, Engine, Focus, Outcome};
use super::error::{Error, Result};
use super::host::{ConstantMode, Host};
use super::item::{Class, Data, Item, Value};
use super::model::Model;
use super::node::{Constant, Expression, Function, Id, Kind, Operation};
use super::temporal::{self, DateTime, Precision, Time};
use crate::msg;
use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The most rounds `repeat()` can go.
pub const MAX_REPEAT_ROUNDS: usize = 1000;
const MAX_ITEMS: usize = 10_000_000;
pub const MAX_STRING_LENGTH: usize = 10_000_000;

pub type Items = Vec<Item>;

/// The time an evaluation has used. The clock is only read once per so many units of work.
pub struct Limits {
    allowed: Duration,
    /// The most items in a collection.
    pub items: usize,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    start: Option<Instant>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    work: usize,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    out_of_time: bool,
}

impl Limits {
    pub fn new(allowed: Duration) -> Limits {
        Limits { allowed, items: MAX_ITEMS, start: None, work: 0, out_of_time: false }
    }

    fn is_out_of_time(&mut self, work: usize) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = work;
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.allowed.is_zero() || self.out_of_time {
                return self.out_of_time;
            }
            let start = *self.start.get_or_insert_with(Instant::now);
            self.work += work.max(1);
            if self.work >= 50 {
                self.work = 0;
                self.out_of_time = start.elapsed() > self.allowed;
            }
            self.out_of_time
        }
    }
}

struct Variable {
    name: String,
    value: Items,
    outer: Option<Rc<Variable>>,
}

/// What names stand for at some point of an evaluation.
#[derive(Clone)]
pub struct Env {
    pub this: Option<Item>,
    /// Only there while something is aggregated.
    pub total: Option<Rc<Items>>,
    pub index: i32,
    variables: Option<Rc<Variable>>,
}

impl Env {
    /// The environment for evaluating a parameter on an item.
    pub fn on(&self, item: &Item) -> Env {
        let variables = self.variables.clone();
        Env { this: Some(item.clone()), total: None, index: 0, variables }
    }

    fn variable(&self, name: &str) -> Option<&Items> {
        let mut next = self.variables.as_ref();
        while let Some(variable) = next {
            if variable.name == name {
                return Some(&variable.value);
            }
            next = variable.outer.as_ref();
        }
        None
    }

    pub fn define(&mut self, name: &str, value: Items) -> Result<()> {
        if super::check::is_reserved(name) || self.variable(name).is_some() {
            let id = "FHIRPATH_REDEFINE_VARIABLE";
            return Err(Error::coded(id, msg!(id, name)));
        }
        let outer = self.variables.take();
        self.variables = Some(Rc::new(Variable { name: name.into(), value, outer }));
        Ok(())
    }
}

pub struct Run<'a> {
    pub engine: &'a Engine,
    pub model: &'a Model,
    pub e: &'a Expression,
    pub focus: &'a Focus,
    pub host: &'a dyn Host,
    limits: Limits,
    log: String,
    /// The values of groups that are the same wherever they are evaluated, and `None` for the other groups.
    fixed: HashMap<Id, Option<Rc<Items>>>,
}

/// Joins items as text, as Java does to use a collection as a string.
pub fn join(items: &[Item], model: &Model) -> Result<String> {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        match text(item, model)? {
            Some(s) => out += &s,
            None => out += "null",
        }
        if out.len() > MAX_STRING_LENGTH && utf16_len(&out) > MAX_STRING_LENGTH {
            return Err(too_long());
        }
    }
    Ok(out)
}

fn too_long() -> Error {
    let id = "FHIRPATH_STRING_TOO_LONG";
    Error::coded(id, msg!(id, MAX_STRING_LENGTH.to_string()))
}

pub fn utf16_len(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
}

/// An item as text; `None` for a primitive without a value.
pub fn text(item: &Item, model: &Model) -> Result<Option<String>> {
    if item.is_primitive(model) {
        return Ok(item.text(model).map(|t| t.into_owned()));
    }
    if item.type_name(model) != "Quantity" {
        return Ok(Some(item.describe(model)));
    }
    let Some(q) = item.quantity(model)? else { return Ok(Some(item.describe(model))) };
    let value = q.value.as_ref().map(super::ops::decimal_text).unwrap_or_default();
    let ucum = q.system.as_deref() == Some(super::ops::UCUM);
    let calendar = q.unit.as_deref().filter(|u| super::lexer::TIME_UNITS.contains(u));
    Ok(Some(match calendar {
        Some(unit) if ucum || q.system.is_none() => format!("{value} {unit}"),
        _ if ucum => format!("{value} '{}'", q.code.as_deref().unwrap_or("null")),
        _ => item.describe(model),
    }))
}

/// Whether a node, with what follows it, only depends on the resource. The rule that contained resources are referred to looks
/// through the whole resource for each of them: `contained.where(id in (%resource.descendants().reference | ...))`.
fn is_fixed(e: &Expression, id: Id) -> bool {
    let is_type = |id: &Id| matches!(e[*id].kind, Kind::Name(_));
    let mut inner = std::iter::successors(e[id].inner, |i| e[*i].inner);
    let follows = inner.all(|i| match &e[i].kind {
        Kind::Name(_) => true,
        Kind::Function { function: Function::Descendants | Function::Children, .. } => true,
        Kind::Function { function: Function::As | Function::OfType, parameters, .. } => parameters.iter().all(is_type),
        _ => false,
    });
    let start = matches!(&e[id].kind, Kind::Constant(Constant::Named(name)) if name == "%resource");
    let next = match (e[id].operation, e[id].next) {
        (None, None) => true,
        (Some(Operation::Union), Some(next)) => is_fixed(e, next),
        _ => false,
    };
    start && follows && next
}

impl<'a> Run<'a> {
    pub fn new(
        engine: &'a Engine,
        e: &'a Expression,
        focus: &'a Focus,
        host: &'a dyn Host,
        limits: Limits,
    ) -> Run<'a> {
        Run { engine, model: &engine.model, e, focus, host, limits, log: String::new(), fixed: HashMap::new() }
    }

    pub fn run(mut self) -> Result<Outcome> {
        let this = self.focus.item.clone();
        let mut env = Env { this, total: None, index: 0, variables: None };
        for (name, value) in &self.focus.variables {
            env.define(name, value.clone())?;
        }
        let start: Items = self.focus.item.iter().cloned().collect();
        let items = self.execute(&env, &start, self.e.root, true)?;
        Ok(Outcome { items, log: self.log })
    }

    /// Accounts for some work, and for the size of a collection being made.
    pub fn check_limits(&mut self, id: Id, size: usize, work: usize) -> Result<()> {
        if self.limits.is_out_of_time(work) {
            let millis = self.limits.allowed.as_millis();
            let seconds = if millis % 1000 == 0 {
                (millis / 1000).to_string()
            } else {
                super::decimal::java_double(millis as f64 / 1000.0)
            };
            return Err(fail!(self.engine, self.e, id, "FHIRPATH_TIMEOUT", seconds));
        }
        if size > self.limits.items {
            let limit = self.limits.items.to_string();
            return Err(fail!(self.engine, self.e, id, "FHIRPATH_TOO_MANY_ITEMS", limit));
        }
        Ok(())
    }

    /// Refuses to make a string that would be too long.
    pub fn check_length(&self, id: Id, length: usize) -> Result<()> {
        if length <= MAX_STRING_LENGTH {
            return Ok(());
        }
        let limit = MAX_STRING_LENGTH.to_string();
        Err(fail!(self.engine, self.e, id, "FHIRPATH_STRING_TOO_LONG", limit))
    }

    pub fn text(&self, item: &Item) -> Result<Option<String>> {
        text(item, self.model)
    }

    pub fn join(&self, items: &[Item]) -> Result<String> {
        join(items, self.model)
    }

    /// Evaluates a node, what follows it, and its operators.
    pub fn execute(&mut self, outer: &Env, focus: &[Item], id: Id, at_entry: bool) -> Result<Items> {
        Ok(self.look(outer, focus, id, at_entry)?.into_owned())
    }

    /// The same, without a copy if the result is `$total`, which can have millions of items.
    pub fn look<'t>(&mut self, outer: &'t Env, focus: &[Item], id: Id, at_entry: bool) -> Result<Cow<'t, [Item]>> {
        self.check_limits(id, 0, 1)?;
        let mut defined;
        let mut env = outer;
        let mut work: Cow<'t, [Item]> = Cow::Owned(Items::new());
        let mut next = Some(id);
        while let Some(current) = next {
            let first = current == id;
            let input = if first { focus } else { &work };
            let node = &self.e[current];
            work = match &node.kind {
                Kind::Function { function: Function::DefineVariable, .. } => {
                    // The variable is visible to what follows, but not outside this chain.
                    defined = env.clone();
                    let input = input.to_vec();
                    self.define_variable(&mut defined, &input, current)?;
                    env = &defined;
                    input.into()
                }
                Kind::Name(name) if name == "$total" && first && at_entry => {
                    let null = "Cannot invoke \"java.util.Collection.toArray()\" because \"c\" is null";
                    outer.total.as_deref().ok_or_else(|| Error::new(null))?.into()
                }
                Kind::Name(name) if !(first && at_entry) && self.is_first(node.inner) => match input {
                    [Item::Element(e)] if e.element().children.len() <= self.limits.items => {
                        super::item::first_child(self.model, e, name).into_iter().collect::<Items>().into()
                    }
                    _ => self.step(env, input, current, false)?.into(),
                },
                _ => self.step(env, input, current, first && at_entry)?.into(),
            };
            self.check_limits(current, work.len(), 1)?;
            next = node.inner;
        }
        if self.e[id].proximal && self.e[id].operation.is_some() {
            work = self.operators(outer, focus, id, work.into_owned())?.into();
            self.check_limits(id, work.len(), 1)?;
        }
        Ok(work)
    }

    fn step(&mut self, env: &Env, focus: &[Item], id: Id, at_entry: bool) -> Result<Items> {
        crate::budget::look();
        let e = self.e;
        match &e[id].kind {
            // The sign is applied to it as an operator: -x is 0 - x.
            Kind::Unary => Ok(vec![Item::from(0)]),
            Kind::Name(name) => match name.as_str() {
                "$this" if at_entry => {
                    let this = env.this.clone().ok_or_else(|| Error::new("$this has no value"));
                    this.map(|t| vec![t])
                }
                "$index" if at_entry => Ok(vec![Item::from(env.index)]),
                name => {
                    let mut out = Items::new();
                    for item in focus {
                        self.name(item, name, at_entry, &mut out)?;
                    }
                    Ok(out)
                }
            },
            Kind::Function { function, .. } => self.function(env, focus, id, *function),
            Kind::Constant(constant) => self.constant(env, constant, id),
            Kind::Group(group) => {
                if let Some(Some(known)) = self.fixed.get(group) {
                    return Ok(known.to_vec());
                }
                let value = self.execute(env, focus, *group, at_entry)?;
                if !self.fixed.contains_key(group) {
                    let known = is_fixed(e, *group).then(|| Rc::new(value.clone()));
                    self.fixed.insert(*group, known);
                }
                Ok(value)
            }
        }
    }

    /// Finds children by name, or gives the item itself if the name is its type.
    fn name(&mut self, item: &Item, name: &str, at_entry: bool, out: &mut Items) -> Result<()> {
        let ask_host = at_entry && self.host.has_context();
        if ask_host && self.engine.settings.host_constants_first {
            let found = self.host.constant(name, ConstantMode::ImplicitBefore)?;
            if !found.is_empty() {
                out.extend(found);
                return Ok(());
            }
        }
        let before = out.len();
        if at_entry && name.starts_with(char::is_uppercase) {
            let own = item.type_name(self.model);
            let ancestry = self.model.ancestry(&own);
            let known = ancestry.types.iter().any(|t| t.type_name == name || t.tail == name);
            if known || ancestry.types.is_empty() && own == name {
                out.push(item.clone());
            }
        } else {
            self.children(item, name, out);
        }
        if ask_host && out.len() == before {
            out.extend(self.host.constant(name, ConstantMode::ImplicitAfter)?);
        }
        Ok(())
    }

    /// Whether only the first child is wanted. The invariants of a StructureDefinition ask for the first of its elements once
    /// for each of them.
    fn is_first(&self, next: Option<Id>) -> bool {
        let is_first = |id| matches!(self.e[id].kind, Kind::Function { function: Function::First, .. });
        next.is_some_and(is_first) && !self.engine.settings.allow_polymorphic_names
    }

    fn children(&self, item: &Item, name: &str, out: &mut Items) {
        if self.engine.settings.allow_polymorphic_names {
            let stems = item.choice_stems(self.model);
            if let Some(stem) = stems.iter().find(|s| name.starts_with(s.as_str())) {
                let mut found = Items::new();
                item.children(self.model, stem, &mut found);
                let wanted = &name[stem.len()..];
                found.retain(|i| i.type_name(self.model).eq_ignore_ascii_case(wanted));
                out.extend(found);
                return;
            }
        }
        item.children(self.model, name, out);
    }

    fn constant(&mut self, env: &Env, constant: &Constant, id: Id) -> Result<Items> {
        let name = match constant {
            Constant::Empty => return Ok(Items::new()),
            Constant::Boolean(b) => return Ok(vec![Item::from(*b)]),
            Constant::Integer(n, text) => {
                return Ok(vec![Data::integer(text).unwrap_or(Data::Integer(*n, None)).into()])
            },
            Constant::Decimal(d, text) => {
                return Ok(vec![Data::Decimal(d.clone(), text.clone()).into()]);
            }
            Constant::String(s) => return Ok(vec![Data::Text("string", s.clone()).into()]),
            Constant::Quantity(q) => return Ok(vec![Data::Quantity(q.clone()).into()]),
            Constant::Named(name) => name.as_str(),
        };
        if let Some(date) = name.strip_prefix('@') {
            return Ok(vec![self.date_constant(date, id)?]);
        }
        let variable = &name[1..];
        if let Some(value) = env.variable(variable) {
            return Ok(value.clone());
        }
        let resource = |found: &Option<Item>, reason: &str| match found {
            Some(found) => Ok(vec![found.clone()]),
            None => Err(fail!(self.engine, self.e, id, "FHIRPATH_CANNOT_USE", name, reason)),
        };
        let quoted = |prefix: &str| name.strip_prefix(prefix).map(|n| n.trim_end_matches('`'));
        let text = match name {
            "%sct" => "http://snomed.info/sct".to_string(),
            "%loinc" => "http://loinc.org".to_string(),
            "%ucum" => super::ops::UCUM.to_string(),
            "%us-zip" => "[0-9]{5}(-[0-9]{4}){0,1}".to_string(),
            "%resource" => return resource(&self.focus.resource, "no focus resource"),
            "%rootResource" => return resource(&self.focus.root, "no focus rootResource"),
            "%context" => return Ok(self.focus.item.iter().cloned().collect()),
            _ => {
                if let Some(vs) = quoted("%`vs-") {
                    format!("http://hl7.org/fhir/ValueSet/{vs}")
                } else if let Some(cs) = quoted("%`cs-") {
                    format!("http://hl7.org/fhir/{cs}")
                } else if let Some(extension) = quoted("%`ext-") {
                    super::engine::fhir_url(extension)
                } else {
                    return self.host.constant(variable, ConstantMode::Explicit);
                }
            }
        };
        Ok(vec![Item::from(text)])
    }

    fn date_constant(&self, value: &str, id: Id) -> Result<Item> {
        let (date, time) = match value.split_once('T') {
            Some((date, time)) => (Some(date).filter(|d| !d.is_empty()), Some(time)),
            None => (Some(value), None),
        };
        let kind = temporal::Kind::DateTime;
        let zone_offset = self.engine.settings.zone;
        let Some(time) = time.filter(|t| date.is_none() || !t.is_empty()) else {
            let date = date.unwrap_or("");
            return Ok(DateTime::parse(temporal::Kind::Date, date, zone_offset)?.into());
        };
        let zone_start = time.find('-').or(time.find('+')).or(time.find('Z'));
        let (time, zone) = time.split_at(zone_start.unwrap_or(time.len()));
        let (time, precision) = match time.len() {
            2 => (format!("{time}:00:00"), Precision::Minute),
            5 => (format!("{time}:00"), Precision::Minute),
            _ if time.contains('.') => (time.to_string(), Precision::Milli),
            _ => (time.to_string(), Precision::Second),
        };
        let Some(date) = date else {
            if !zone.is_empty() {
                return Err(fail!(self.engine, self.e, id, "FHIRPATH_UNKNOWN_CONTEXT", value));
            }
            let length = match precision {
                Precision::Minute => 5,
                Precision::Second => 8,
                _ => time.len(),
            };
            let time = time.get(..length).ok_or_else(|| {
                Error::new(format!("begin 0, end {length}, length {}", time.len()))
            })?;
            return Ok(Data::Time(time.into()).into());
        };
        let mut result = DateTime::parse(kind, &format!("{date}T{time}{zone}"), zone_offset)?;
        result.set_precision(precision);
        Ok(result.into())
    }

    fn operators(&mut self, env: &Env, focus: &[Item], id: Id, left: Items) -> Result<Items> {
        let mut result = left;
        let mut last = id;
        while let (Some(operation), Some(next)) = (self.e[last].operation, self.e[last].next) {
            if let Some(decided) = self.decided(&result, operation, id)? {
                result = vec![Item::from(decided)];
            } else if matches!(operation, Operation::Is | Operation::As) {
                let name = super::check::type_text(self.e, next);
                result = if operation == Operation::Is {
                    self.is_operator(&result, &name)
                } else {
                    self.as_operator(result, &name, self.e.text(last))?
                };
            } else {
                let right = self.execute(env, focus, next, true)?;
                result = self.operate(result, operation, right, last)?;
            }
            last = next;
        }
        Ok(result)
    }

    /// The outcome of a logical operator, if the left side alone decides it.
    fn decided(&self, left: &[Item], operation: Operation, id: Id) -> Result<Option<bool>> {
        // Java only looks ahead like this for its own class of boolean, which parsed content never is.
        let known = match left {
            [only] if only.class() == Class::Boolean => {
                only.text(self.model).map(|t| t == "true")
            }
            _ => None,
        };
        Ok(match operation {
            Operation::And if known == Some(false) => Some(false),
            Operation::Or if known == Some(true) => Some(true),
            Operation::Implies if !left.is_empty() => {
                (self.truth(left, id)? == Some(false)).then_some(true)
            }
            _ => None,
        })
    }

    /// A collection as a condition: empty is unknown, and one item that is not a boolean is true.
    pub fn truth(&self, items: &[Item], id: Id) -> Result<Option<bool>> {
        match items {
            [] => Ok(None),
            [only] if only.is_boolean(self.model) => Ok(self.truth_of(only)),
            [_] => Ok(Some(true)),
            _ => {
                let found = self.join(items)?;
                Err(fail!(self.engine, self.e, id, "FHIRPATH_UNABLE_BOOLEAN", found))
            }
        }
    }

    /// The truth of a boolean; anything else is false.
    pub fn truth_of(&self, item: &Item) -> Option<bool> {
        if !item.is_boolean(self.model) {
            return Some(false);
        }
        match item.text(self.model).as_deref() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        }
    }

    fn is_operator(&self, left: &[Item], name: &str) -> Items {
        let is = match left {
            [] => return Items::new(),
            [only] => self.is_type(only, name),
            _ => false,
        };
        vec![Item::from(is)]
    }

    fn is_type(&self, item: &Item, name: &str) -> bool {
        let Some(resolved) = self.engine.resolve_type_name(name) else { return false };
        match resolved.strip_prefix("System.") {
            Some(name) => item.is_system() && self.system_name(item) == name,
            None => !item.is_system() && self.is_of_type(item, &resolved, true),
        }
    }

    /// The name of a System value's type.
    pub fn system_name(&self, item: &Item) -> String {
        super::text::capitalize(&item.type_name(self.model))
    }

    fn as_operator(&self, left: Items, name: &str, shown: String) -> Result<Items> {
        let resolved = self.known_type(name)?;
        self.check_single_as(left.len(), shown)?;
        Ok(left.into_iter().filter(|i| self.is_of_type(i, &resolved, false)).collect())
    }

    pub fn known_type(&self, name: &str) -> Result<String> {
        let id = "FHIRPATH_INVALID_TYPE";
        self.engine.resolve_type_name(name).ok_or_else(|| Error::coded(id, msg!(id, name)))
    }

    pub fn check_single_as(&self, count: usize, shown: String) -> Result<()> {
        if count > 1 && !self.engine.settings.as_on_collections {
            let id = "FHIRPATH_AS_COLLECTION";
            return Err(Error::coded(id, msg!(id, count, shown)));
        }
        Ok(())
    }

    /// Whether an item is of a qualified type, as `ofType()` and `as` decide it.
    pub fn is_of_type(&self, item: &Item, resolved: &str, through_primitives: bool) -> bool {
        if let Some(name) = resolved.strip_prefix("System.") {
            return item.is_system() && item.has_type(self.model, &[name]);
        }
        if item.is_system() {
            return false;
        }
        let own = item.type_name(self.model);
        if let Some(name) = resolved.strip_prefix("FHIR.") {
            return self.model.is_derived(&own, name, through_primitives);
        }
        resolved.strip_prefix("CDA.").is_some_and(|name| {
            self.model.is_derived(&own, &cda_url(name), through_primitives)
        })
    }

    fn define_variable(&mut self, env: &mut Env, focus: &[Item], id: Id) -> Result<()> {
        let parameters = self.e[id].parameters();
        let name = self.execute(env, focus, parameters[0], true)?;
        let first = name.first().ok_or_else(|| Error::new("Index 0 out of bounds for length 0"))?;
        let value = match parameters.get(1) {
            Some(p) => self.execute(env, focus, *p, true)?,
            None => focus.to_vec(),
        };
        let name = first.text(self.model);
        let null = "Cannot invoke \"String.equals(Object)\" because \"name\" is null";
        env.define(&name.ok_or_else(|| Error::new(null))?, value)
    }

    /// The text of the first item, which has to be there.
    pub fn first_text(&self, items: &[Item]) -> Result<String> {
        let first = items
            .first()
            .ok_or_else(|| Error::new("Index 0 out of bounds for length 0"))?;
        Ok(first.text(self.model).map_or("null".into(), |t| t.into_owned()))
    }

    /// Records what `trace()` was given, up to the limit on strings.
    pub fn trace(&mut self, name: &str, items: &[Item]) -> Result<()> {
        if self.host.log(name, items) || self.log_is_full() {
            return Ok(());
        }
        if !self.log.is_empty() {
            self.log += "; ";
        }
        self.log += name;
        self.log += ": ";
        for (i, item) in items.iter().enumerate() {
            if self.log_is_full() {
                return Ok(());
            }
            if i > 0 {
                self.log.push(',');
            }
            let text = self.text(item)?;
            self.log += text.as_deref().unwrap_or("null");
        }
        self.log_is_full();
        Ok(())
    }

    fn log_is_full(&mut self) -> bool {
        if self.log.len() < MAX_STRING_LENGTH {
            return false;
        }
        if !self.log.ends_with('…') {
            let end = (0..MAX_STRING_LENGTH).rev().find(|i| self.log.is_char_boundary(*i));
            self.log.truncate(end.unwrap_or(0));
            self.log.push('…');
        }
        true
    }

    pub fn time(&self, item: &Item) -> Result<Time> {
        match item {
            Item::Value(Value { data: Data::Time(t), .. }) => Ok(Time(t.to_string())),
            _ => {
                let text = item.text(self.model);
                Ok(Time(text.ok_or_else(|| Error::new("The time has no value"))?.into_owned()))
            }
        }
    }
}
