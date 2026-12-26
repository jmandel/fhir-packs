//! The static type checker: works out what an expression can result in, and reports names, types and
//! cardinalities that cannot work.

use super::engine::{cda_url, fail, fail_plural, fhir_url, Checked, Engine, Warning};
use super::error::{Error, Result};
use super::host::{ConstantMode, Host};
use super::model::{code_url, Structure};
use super::node::{Constant, Expression, Function, Id, Kind, Operation};
use super::text::{hash_order, is_absolute_url, uncapitalize};
use super::types::{self as names, ProfiledType, Status, TypeDetails, FHIR_NS, FP_NS};
use crate::chain::chain;
use crate::definitions::{parse_max, ElementDefinition, SdKind, TypeRef};
use crate::msg;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

type Types = Rc<TypeDetails>;

/// What names and variables stand for at some point of an expression.
#[derive(Clone)]
struct Context {
    context: Option<Types>,
    this: Option<Types>,
    variables: Vec<(String, Types)>,
}

impl Context {
    fn variable(&self, name: &str) -> Option<&Types> {
        self.variables.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    fn with_this(&self, this: Types) -> Context {
        Context { this: Some(this), ..self.clone() }
    }
}

/// The types `$this` can have when a condition is true, and when it is false.
///
/// In `$this is dateTime implies x`, the types that fail the test cannot be affected by `x`, so it is
/// only checked against the others. The same goes for `and`, `or` and the branches of `iif()`.
#[derive(Clone)]
struct Guard {
    when_true: Vec<String>,
    when_false: Vec<String>,
}

impl Guard {
    fn negated(self) -> Guard {
        Guard { when_true: self.when_false, when_false: self.when_true }
    }
}

/// An element found by path.
struct Match {
    definition: Arc<ElementDefinition>,
    /// The type a name such as `valueString` selects from a choice.
    fixed_type: Option<String>,
    /// The element that referred to this one, if it was found through a content reference.
    source: Option<Arc<ElementDefinition>>,
}

pub struct Checker<'a> {
    engine: &'a Engine,
    e: &'a Expression,
    host: &'a dyn Host,
    root: Option<String>,
    resource: Option<String>,
    warnings: Vec<Warning>,
    /// Types that the descendants being collected are known to include.
    included: HashSet<String>,
    /// The extensions whose first element was asked for. Java adds an empty one to those without a snapshot.
    extensions: RefCell<HashSet<String>>,
}

fn boolean() -> TypeDetails {
    TypeDetails::singleton(names::BOOLEAN)
}

fn string() -> TypeDetails {
    TypeDetails::singleton(names::STRING)
}

fn integer() -> TypeDetails {
    TypeDetails::singleton(names::INTEGER)
}

fn decimal() -> TypeDetails {
    TypeDetails::singleton(names::DECIMAL)
}

/// What Java makes of a function that comes first in an expression without a context. Some do not ask for its types.
fn without_context(function: Function) -> Result<()> {
    use Function::*;
    let call = match function {
        Empty | Not | IsDistinct | Count => return Ok(()),
        Where | Select | Exists | All | AllTrue | AnyTrue | AllFalse | AnyFalse => "toSingleton",
        First | Last | Tail | Skip | Take => "getCollectionStatus",
        _ => "hasNoTypes",
    };
    let text = format!("Cannot invoke \"org.hl7.fhir.services.fhirpath.TypeDetails.{call}()\" because \"focus\" is null");
    Err(Error::new(text))
}

fn date_time() -> TypeDetails {
    TypeDetails::singleton(names::DATE_TIME)
}

fn intersect(a: &[String], b: &[String]) -> Vec<String> {
    a.iter().filter(|t| b.contains(t)).cloned().collect()
}

fn union(a: &[String], b: &[String]) -> Vec<String> {
    a.iter().chain(b.iter().filter(|t| !a.contains(t))).cloned().collect()
}

fn same_types(a: Option<&Types>, b: Option<&Types>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            Rc::ptr_eq(a, b)
                || a.types.iter().all(|t| b.contains_uri(&t.uri))
                    && b.types.iter().all(|t| a.contains_uri(&t.uri))
        }
        _ => false,
    }
}

impl<'a> Checker<'a> {
    pub fn new(
        engine: &'a Engine,
        e: &'a Expression,
        host: &'a dyn Host,
        root: Option<&str>,
        resource: Option<&str>,
    ) -> Checker<'a> {
        let (root, resource) = (root.map(str::to_string), resource.map(str::to_string));
        Checker { engine, e, host, root, resource, warnings: Vec::new(), included: HashSet::new(), extensions: RefCell::default() }
    }

    pub fn run(mut self, types: Option<TypeDetails>, can_be_none: bool) -> Result<Checked> {
        let types = types.map(Rc::new);
        let context =
            Context { context: types.clone(), this: types.clone(), variables: Vec::new() };
        let root = self.e.root;
        let types = self.execute(&context, types.as_ref(), root, true, can_be_none, root)?;
        Ok(Checked { types, warnings: self.warnings })
    }

    fn warn(&mut self, id: &'static str, message: String) {
        self.warnings.push(Warning { id, message });
    }

    /// The types of a context given as a type name or an element path.
    pub fn context_types(&mut self, context: &str, resource: Option<&str>) -> Result<TypeDetails> {
        let root = self.e.root;
        let Some((prefix, _)) = context.split_once('.') else {
            let sd = self.engine.model.fetch_type(context).ok_or_else(|| {
                fail!(self.engine, self.e, root, "FHIRPATH_UNKNOWN_CONTEXT", context)
            })?;
            return Ok(TypeDetails::singleton(&sd.url));
        };
        let name = resource.filter(|r| is_absolute_url(r)).unwrap_or(prefix);
        let sd = self.engine.model.find_type(name).ok_or_else(|| {
            fail!(self.engine, self.e, root, "FHIRPATH_UNKNOWN_CONTEXT", context)
        })?;
        let mut types = TypeDetails::new(Status::Singleton, &[]);
        self.add_element(&sd, context, context, &format!("{name}#{context}"), &mut types)?;
        Ok(types)
    }

    pub fn structure_types(&mut self, sd: &Structure, context: &str) -> Result<TypeDetails> {
        if !context.contains('.') {
            return Ok(TypeDetails::singleton(&sd.url));
        }
        let mut types = TypeDetails::new(Status::Singleton, &[]);
        let own = format!("{}#{context}", sd.url);
        self.add_element(sd, context, context, &own, &mut types)?;
        Ok(types)
    }

    /// Adds a type given by name, URL, element path, or `type#path`.
    pub fn add_type(&mut self, name: &str, types: &mut TypeDetails) -> Result<()> {
        let root = self.e.root;
        let unknown =
            |t: &str| fail!(self.engine, self.e, root, "FHIRPATH_UNKNOWN_CONTEXT", t);
        if !name.contains('.') {
            let sd = self.engine.model.fetch_named_type(name).ok_or_else(|| unknown(name))?;
            types.add_name(&sd.url);
            return Ok(());
        }
        let (owner, path, whole) = if let Some((owner, path)) = name.split_once('#') {
            (owner, path, false)
        } else if is_absolute_url(name) {
            (name, name.rsplit('/').next().unwrap_or(name), true)
        } else {
            (name.split('.').next().unwrap_or(name), name, false)
        };
        let sd = self.engine.model.find_type(owner).ok_or_else(|| unknown(path))?;
        let element = match sd.root_or_none() {
            Some(first) if whole => first.path.clone(),
            _ => path.to_string(),
        };
        let own = format!("{}#{path}", sd.type_name);
        self.add_element(&sd, &element, path, &own, types)
    }

    /// Adds the types of the element at a path. `own` stands for an element that has no type of its
    /// own.
    fn add_element(
        &mut self,
        sd: &Structure,
        path: &str,
        shown: &str,
        own: &str,
        types: &mut TypeDetails,
    ) -> Result<()> {
        let root = self.e.root;
        let found = self.elements(sd, path, true, root)?;
        let found = match found.as_slice() {
            [] => {
                let id = "FHIRPATH_UNKNOWN_CONTEXT_ELEMENT";
                let error = Error::at(id, self.engine.locate(msg!(id, shown)), self.e[root].start);
                return Err(error);
            }
            [only] => only,
            _ => return Err(Error::new("Not handled here yet")),
        };
        let declared = &found.definition.types;
        if let Some(fixed) = &found.fixed_type {
            types.add_name(fixed);
        } else if declared.is_empty() || self.is_abstract(declared) {
            types.add_name(own);
        } else {
            // Java makes a name of nothing, too.
            let names = declared.iter().map(|t| if t.raw_code.is_empty() { "null" } else { &t.raw_code });
            names.for_each(|name| {
                types.add_name(name);
            });
        }
        Ok(())
    }

    fn execute(
        &mut self,
        outer: &Context,
        focus: Option<&Types>,
        id: Id,
        at_entry: bool,
        can_be_none: bool,
        container: Id,
    ) -> Result<TypeDetails> {
        let mut context = outer.clone();
        let node = &self.e[id];
        let mut result = TypeDetails::default();
        match &node.kind {
            Kind::Name(name) => {
                self.name(&context, focus, id, name, (at_entry, can_be_none), &mut result)?;
            }
            Kind::Function { function, .. } => {
                let nothing = Rc::default();
                let focus = focus.map_or_else(|| without_context(*function).map(|()| &nothing), Ok)?;
                let found = self.function(&mut context, focus, id, container)?;
                result.update(&found);
            }
            Kind::Unary => {
                for name in [names::INTEGER, names::DECIMAL, names::QUANTITY] {
                    result.add_name(name);
                }
            }
            Kind::Constant(constant) => {
                let found = self.constant(&context, constant, id)?;
                result.update(&found);
            }
            Kind::Group(group) => {
                let found = self.execute(&context, focus, *group, at_entry, can_be_none, id)?;
                result.update(&found);
            }
        }
        if let Some(inner) = node.inner {
            let found = Rc::new(result);
            result = self.execute(&context, Some(&found), inner, false, false, id)?;
        }
        if node.proximal && node.operation.is_some() {
            result = self.operators(outer, focus, id, (at_entry, can_be_none), result)?;
        }
        Ok(result)
    }

    fn name(
        &mut self,
        context: &Context,
        focus: Option<&Types>,
        id: Id,
        name: &str,
        (at_entry, can_be_none): (bool, bool),
        result: &mut TypeDetails,
    ) -> Result<()> {
        // Java does not check whether there is an answer.
        let absent = || Error::new("Cannot read field \"types\" because \"source\" is null");
        match (name, focus) {
            ("$this", _) if at_entry => {
                result.update(context.this.as_ref().ok_or_else(absent)?);
            }
            ("$total", _) if at_entry => result.update(&self.engine.anything(Status::Unordered)),
            ("$index", _) if at_entry => {
                result.add_name(names::INTEGER);
            }
            (_, None) => {
                let found = self.host.constant_type(name, ConstantMode::NoContext)?;
                result.update(&found.ok_or_else(absent)?);
            }
            (_, Some(focus)) => {
                for uri in focus.uris() {
                    let found = self.child(uri, id, name, at_entry, focus)?;
                    result.update(&found);
                }
                if result.is_empty() && !can_be_none {
                    let id_ = "FHIRPATH_UNKNOWN_NAME";
                    let message = msg!(id_, name, focus.describe());
                    return Err(self.engine.error(id_, message, self.e, id));
                }
            }
        }
        self.check_choice(result, id);
        Ok(())
    }

    /// The type of a child, or of the item itself if the name is its type.
    fn child(
        &mut self,
        uri: &str,
        id: Id,
        name: &str,
        at_entry: bool,
        focus: &Types,
    ) -> Result<TypeDetails> {
        let ask_host = at_entry && self.host.has_context();
        let from_host = |mode| {
            Ok::<_, Error>(self.host.constant_type(name, mode)?.filter(|t| !t.is_empty()))
        };
        if ask_host && self.engine.settings.host_constants_first {
            if let Some(found) = from_host(ConstantMode::ImplicitBefore)? {
                return Ok(found);
            }
        }
        if at_entry && name.starts_with(char::is_uppercase) {
            let tail = if uri.contains('#') { "" } else { uri.rsplit('/').next().unwrap_or(uri) };
            if tail == name || self.is_ancestor(uri, name) {
                return Ok(TypeDetails::singleton(uri));
            }
        }
        let mut result = TypeDetails { status: focus.status, ..TypeDetails::default() };
        self.child_types(uri, name, &mut result, id, Some(focus))?;
        if ask_host && result.is_empty() {
            if let Some(found) = from_host(ConstantMode::ImplicitAfter)? {
                return Ok(found);
            }
        }
        Ok(result)
    }

    fn is_ancestor(&self, uri: &str, name: &str) -> bool {
        let ancestry = self.engine.model.ancestry(uri);
        ancestry.types.iter().any(|t| t.simple == name)
    }

    fn check_choice(&mut self, types: &TypeDetails, id: Id) {
        if !self.engine.settings.sql_on_fhir_warnings {
            return;
        }
        let inner = self.e[id].inner.map(|i| self.e[i].function());
        let has_type = inner == Some(Some(Function::OfType));
        let text = || self.e.text(id);
        if types.choice && !has_type {
            let message = msg!("FHIRPATH_CHOICE_NO_TYPE_SPECIFIER", text());
            self.warn("FHIRPATH_CHOICE_NO_TYPE_SPECIFIER", message);
        } else if !types.choice && has_type {
            let message = msg!("FHIRPATH_CHOICE_SPURIOUS_TYPE_SPECIFIER", text());
            self.warn("FHIRPATH_CHOICE_SPURIOUS_TYPE_SPECIFIER", message);
        }
    }

    fn operators(
        &mut self,
        outer: &Context,
        focus: Option<&Types>,
        id: Id,
        (at_entry, can_be_none): (bool, bool),
        mut result: TypeDetails,
    ) -> Result<TypeDetails> {
        let logical = self.e[id].operation.is_some_and(Operation::is_logical);
        let subject = if logical { guard_subject(outer) } else { None };
        let mut guard = subject.as_ref().and_then(|s| self.guard_of_operand(id, s, focus));
        let mut last = id;
        while let (Some(operation), Some(next)) = (self.e[last].operation, self.e[last].next) {
            let right = if matches!(operation, Operation::Is | Operation::As) {
                TypeDetails::singleton(self.e[next].name().unwrap_or("null"))
            } else {
                match guard.as_ref().and_then(|g| narrowed(operation, g)) {
                    None => self.execute(outer, focus, next, at_entry, can_be_none, id)?,
                    // It cannot affect the outcome for any type that $this might have.
                    Some([]) => boolean(),
                    Some(kept) => {
                        let this = Rc::new(narrow(outer.this.as_ref(), kept));
                        let focus =
                            if same_types(focus, outer.this.as_ref()) { Some(&this) } else { focus };
                        let context = outer.with_this(this.clone());
                        self.execute(&context, focus, next, at_entry, can_be_none, id)?
                    }
                }
            };
            result = self.operate(&result, operation, &right, last)?;
            if let Some(subject) = &subject {
                let right = self.guard_of_operand(next, subject, focus);
                guard = combine(operation, guard, right, subject);
            }
            last = next;
        }
        Ok(result)
    }

    /// What an expression says about the type of `$this`, with its operators.
    fn guard_of(&self, id: Id, subject: &[String], focus: Option<&Types>) -> Option<Guard> {
        let node = &self.e[id];
        let (Some(operation), Some(next), true) = (node.operation, node.next, node.proximal) else {
            return self.guard_of_operand(id, subject, focus);
        };
        if operation == Operation::Is {
            let is_this = node.is_name("$this") && node.inner.is_none();
            if is_this && self.e[next].operation.is_none() {
                return self.guard_of_type(next, subject);
            }
            return None;
        }
        let mut guard = self.guard_of_operand(id, subject, focus);
        let mut last = id;
        while let (Some(operation), Some(next)) = (self.e[last].operation, self.e[last].next) {
            if !operation.is_logical() {
                return None;
            }
            guard =
                combine(operation, guard, self.guard_of_operand(next, subject, focus), subject);
            last = next;
        }
        guard
    }

    /// As `guard_of`, leaving out any operators that follow.
    fn guard_of_operand(&self, id: Id, subject: &[String], focus: Option<&Types>) -> Option<Guard> {
        let node = &self.e[id];
        // Without a guard yet, the value so far is $this itself.
        let mut guard = match &node.kind {
            Kind::Group(group) => Some(self.guard_of(*group, subject, focus)?),
            Kind::Name(name) if name == "$this" => None,
            Kind::Function { function: Function::Is, parameters, .. } => {
                let on_this = focus.is_some_and(|f| {
                    f.types.iter().all(|t| subject.contains(&t.uri))
                        && subject.iter().all(|s| f.contains_uri(s))
                });
                if !on_this {
                    return None;
                }
                Some(self.guard_of_type(parameters[0], subject)?)
            }
            _ => return None,
        };
        let mut next = node.inner;
        while let Some(inner) = next {
            let inner = &self.e[inner];
            guard = match (guard, inner.function()) {
                (None, Some(Function::Is)) => {
                    Some(self.guard_of_type(inner.parameters()[0], subject)?)
                }
                (Some(guard), Some(Function::Not)) => Some(guard.negated()),
                _ => return None,
            };
            next = inner.inner;
        }
        guard
    }

    fn guard_of_type(&self, id: Id, subject: &[String]) -> Option<Guard> {
        let node = &self.e[id];
        let Kind::Name(name) = &node.kind else { return None };
        let wanted = match node.inner.map(|i| &self.e[i]) {
            None => name.as_str(),
            Some(inner) if name == "FHIR" && inner.inner.is_none() => inner.name()?,
            _ => return None,
        };
        let mut guard = Guard { when_true: Vec::new(), when_false: Vec::new() };
        for uri in subject {
            let name = uri.strip_prefix(FHIR_NS).filter(|n| !n.contains('#'))?;
            let model = &self.engine.model;
            if name != wanted {
                model.fetch_type(name)?;
                model.fetch_type(wanted)?;
            }
            if model.is_derived(name, wanted, true) {
                guard.when_true.push(uri.clone());
            } else if model.is_derived(wanted, name, true) {
                guard.when_true.push(names::type_uri(wanted));
                guard.when_false.push(uri.clone());
            } else {
                guard.when_false.push(uri.clone());
            }
        }
        Some(guard)
    }

    fn constant(&self, context: &Context, constant: &Constant, id: Id) -> Result<TypeDetails> {
        let name = match constant {
            Constant::Empty => return Ok(TypeDetails::new(Status::Singleton, &[])),
            Constant::Boolean(_) => return Ok(boolean()),
            Constant::Integer(..) => return Ok(integer()),
            Constant::Decimal(..) => return Ok(decimal()),
            Constant::String(_) => return Ok(string()),
            Constant::Quantity(_) => return Ok(TypeDetails::singleton(names::QUANTITY)),
            Constant::Named(name) => name.as_str(),
        };
        let resource = |found: &Option<String>, reason: &str| match found {
            Some(found) => Ok(TypeDetails::singleton(found)),
            None => Err(fail!(self.engine, self.e, id, "FHIRPATH_CANNOT_USE", name, reason)),
        };
        match name {
            _ if name.starts_with("@T") => return Ok(TypeDetails::singleton(names::TIME)),
            _ if name.starts_with('@') => return Ok(date_time()),
            "%sct" | "%loinc" | "%ucum" | "%map-codes" | "%us-zip" => return Ok(string()),
            "%resource" => return resource(&self.resource, "no focus resource"),
            "%rootResource" => return resource(&self.root, "no focus rootResource"),
            "%context" => {
                let types = context.context.as_ref().map(|t| (**t).clone());
                return types.ok_or_else(|| Error::new("Cannot read field \"types\" because \"source\" is null"));
            }
            _ if ["%`vs-", "%`cs-", "%`ext-"].iter().any(|p| name.starts_with(p)) => {
                return Ok(string());
            }
            _ => {}
        }
        let variable = &name[1..];
        if let Some(types) = context.variable(variable) {
            return Ok((**types).clone());
        }
        let found = self.host.constant_type(variable, ConstantMode::Explicit)?;
        found.ok_or_else(|| fail!(self.engine, self.e, id, "FHIRPATH_UNKNOWN_CONSTANT", name))
    }

    fn warn_lists(&mut self, left: bool, right: bool, id: Id) {
        if left {
            let message = msg!("FHIRPATH_COLLECTION_STATUS_OPERATION_LEFT", self.e.text(id));
            self.warn("FHIRPATH_COLLECTION_STATUS_OPERATION_LEFT", message);
        }
        if right {
            let message = msg!("FHIRPATH_COLLECTION_STATUS_OPERATION_RIGHT", self.e.text(id));
            self.warn("FHIRPATH_COLLECTION_STATUS_OPERATION_RIGHT", message);
        }
    }

    fn operate(
        &mut self,
        left: &TypeDetails,
        operation: Operation,
        right: &TypeDetails,
        id: Id,
    ) -> Result<TypeDetails> {
        use Operation::*;
        let lists = (left.is_list(), right.is_list());
        match operation {
            Equals | Equivalent | NotEquals | NotEquivalent => {
                self.warn_lists(lists.0 && !lists.1, lists.1 && !lists.0, id);
            }
            LessThan | Greater | LessOrEqual | GreaterOrEqual | Is => {
                self.warn_lists(lists.0, lists.1, id);
            }
            As => {
                self.warn_lists(lists.0, lists.1, id);
                let mut types = TypeDetails::new(Status::Singleton, &right.uris());
                if types.can_have_targets() {
                    types.add_targets(left);
                }
                return Ok(types);
            }
            Times | DivideBy | Concatenate | Plus | Minus | Div | Mod => {
                self.warn_lists(lists.0, lists.1, id);
                return self.arithmetic(left, operation, right, id);
            }
            Union => return Ok(left.union(right)),
            Or | And | Xor | Implies | In | MemberOf | Contains => {}
        }
        Ok(boolean())
    }

    /// The result of an arithmetic operator: whatever the possible pairs of operand types give. It is
    /// an error if no pair can work.
    fn arithmetic(
        &self,
        left: &TypeDetails,
        operation: Operation,
        right: &TypeDetails,
        id: Id,
    ) -> Result<TypeDetails> {
        let mut result = TypeDetails::new(Status::Singleton, &[]);
        if matches!(self.e[id].kind, Kind::Unary) {
            return Ok(TypeDetails::new(Status::Singleton, &right.uris()));
        }
        if left.is_empty() || right.is_empty() {
            return Ok(if operation == Operation::Concatenate { string() } else { result });
        }
        let mut unknown = false;
        let mut dates = true;
        for l in left.uris() {
            let a = self.category(l);
            dates &= matches!(a, Category::Date | Category::DateTime);
            for r in right.uris() {
                let b = self.category(r);
                if a == Category::Unknown || b == Category::Unknown {
                    unknown = true;
                } else if let Some(name) = arithmetic_result(operation, a, b, l) {
                    result.add_name(name);
                }
            }
        }
        if result.is_empty() && !unknown {
            let at = self.e[id].operator_start;
            let (l, r) = (left.first_uri(), right.first_uri());
            return Err(match operation {
                Operation::Plus if dates => {
                    let id = "FHIRPATH_ARITHMETIC_PLUS";
                    Error::at(id, msg!(id, r, l), at)
                }
                Operation::Minus if dates => {
                    let id = "FHIRPATH_ARITHMETIC_MINUS";
                    Error::at(id, msg!(id, r, l), at)
                }
                _ => {
                    let id = "FHIRPATH_OP_INCOMPATIBLE";
                    let message = msg!(id, operation.code(), left.describe(), right.describe());
                    Error::at(id, message, at)
                }
            });
        }
        Ok(if operation == Operation::Concatenate { string() } else { result })
    }

    fn category(&self, uri: &str) -> Category {
        if let Some(name) = uri.strip_prefix(FP_NS) {
            return match name.strip_prefix("System.").unwrap_or(name) {
                "Integer" => Category::Integer,
                "Decimal" => Category::Decimal,
                "String" => Category::String,
                "Date" => Category::Date,
                "DateTime" => Category::DateTime,
                "Time" => Category::Time,
                "Quantity" => Category::Quantity,
                "Long" => Category::Unknown,
                _ => Category::Other,
            };
        }
        if uri.contains('#') {
            return Category::Other;
        }
        let found = self.engine.model.fetch_type(uri);
        let Some(sd) = found.filter(|sd| sd.kind != SdKind::Logical && !sd.is_abstract) else {
            return Category::Unknown;
        };
        match sd.type_name.as_str() {
            "" | "integer64" => Category::Unknown,
            "integer" | "positiveInt" | "unsignedInt" => Category::Integer,
            "decimal" => Category::Decimal,
            "date" => Category::Date,
            "dateTime" | "instant" => Category::DateTime,
            "time" => Category::Time,
            name if super::item::STRING_TYPES.contains(&name) => Category::String,
            name if super::item::QUANTITY_TYPES.contains(&name) => Category::Quantity,
            _ => Category::Other,
        }
    }

    /// Whether parameters of a function are evaluated on each item of its focus.
    fn has_item_parameters(function: Function) -> bool {
        use Function::*;
        matches!(
            function,
            Sort | Iif | Where | Exists | All | Select | Repeat | Aggregate | Trace | DefineVariable
        )
    }

    fn parameters(
        &mut self,
        context: &Context,
        focus: &Types,
        id: Id,
        can_be_none: bool,
    ) -> Result<Vec<TypeDetails>> {
        let node = &self.e[id];
        let on_items = node.function().is_some_and(Self::has_item_parameters);
        let inner = if on_items { context.with_this(focus.clone()) } else { context.clone() };
        let this = inner.this.clone();
        node.parameters()
            .iter()
            .map(|p| self.execute(&inner, this.as_ref(), *p, true, can_be_none, id))
            .collect()
    }

    fn iif_parameters(&mut self, context: &Context, focus: &Types, id: Id) -> Result<Vec<TypeDetails>> {
        let context = context.with_this(focus.clone());
        let parameters = self.e[id].parameters();
        let mut result = vec![self.execute(&context, Some(focus), parameters[0], true, false, id)?];
        let guard = guard_subject(&context).and_then(|s| self.guard_of(parameters[0], &s, Some(focus)));
        for (i, p) in parameters.iter().enumerate().skip(1) {
            let kept = guard.as_ref().map(|g| if i == 1 { &g.when_true } else { &g.when_false });
            result.push(match kept.map(Vec::as_slice) {
                None => self.execute(&context, Some(focus), *p, true, false, id)?,
                // This branch cannot be taken.
                Some([]) => TypeDetails::new(Status::Singleton, &[]),
                Some(kept) => {
                    let this = Rc::new(narrow(Some(focus), kept));
                    let context = context.with_this(this.clone());
                    self.execute(&context, Some(&this), *p, true, false, id)?
                }
            });
        }
        Ok(result)
    }

    fn repeat_types(&mut self, context: &Context, focus: &Types, id: Id) -> Result<TypeDetails> {
        // Java only ever looks at the first round's types, so the rest of its rounds only matter for
        // the errors they find. If it does not recognise these types again, it goes on for ever.
        let mut base = TypeDetails::new(Status::Singleton, &[]);
        let first = self.parameters(context, focus, id, true)?.remove(0);
        if !base.covers(&first) {
            base.accumulate(&first);
            let focus = Rc::new(base.clone());
            self.parameters(context, &focus, id, true)?;
        }
        Ok(base)
    }

    fn check_parameters(&mut self, id: Id, found: &[TypeDetails], wanted: &[TypeDetails]) -> Result<()> {
        let function = self.e[id].function().map_or("", Function::code);
        for (i, (found, wanted)) in found.iter().zip(wanted).enumerate() {
            for uri in found.uris() {
                if !wanted.has_type(&self.engine.model, uri)? {
                    let wanted = wanted.to_string();
                    let name = "FHIRPATH_WRONG_PARAM_TYPE";
                    let message = msg!(name, function, i + 1, uri, wanted);
                    return Err(self.engine.error(name, message, self.e, id));
                }
            }
            if !found.is_singleton() && wanted.is_singleton() {
                let text = self.e.text(id);
                let message = msg!("FHIRPATH_COLLECTION_STATUS_PARAMETER", function, i + 1, text);
                self.warn("FHIRPATH_COLLECTION_STATUS_PARAMETER", message);
            }
        }
        Ok(())
    }

    fn check_ordered(&self, focus: &TypeDetails, id: Id) -> Result<()> {
        if focus.status != Some(Status::Unordered) {
            return Ok(());
        }
        let name = self.e[id].function().map_or("", Function::code);
        Err(fail!(self.engine, self.e, id, "FHIRPATH_ORDERED_ONLY", name))
    }

    fn has_any(&self, focus: &TypeDetails, wanted: &[&str]) -> Result<bool> {
        for name in wanted {
            if focus.has_type(&self.engine.model, name)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn check_string(&self, focus: &TypeDetails, name: &str, id: Id) -> Result<()> {
        let wanted = ["string", "code", "uri", "url", "canonical", "id"];
        if focus.is_empty() || self.has_any(focus, &wanted)? {
            return Ok(());
        }
        Err(fail!(self.engine, self.e, id, "FHIRPATH_STRING_SING_ONLY", name, focus.describe()))
    }

    fn check_primitive(&self, focus: &TypeDetails, name: &str, quantity: bool, id: Id) -> Result<()> {
        let primitives = self.engine.model.primitive_names();
        let ok = focus.is_empty()
            || primitives.iter().any(|t| t != "date" && focus.has_name(t))
            || focus.contains_uri(&fhir_url("date"))
            || quantity && focus.has_name("Quantity");
        if ok {
            return Ok(());
        }
        let count = focus.uris().len();
        let found = focus.describe();
        Err(fail_plural!(self.engine, self.e, id, count, "FHIRPATH_PRIMITIVE_ONLY", name, found))
    }

    fn check_names(&self, focus: &TypeDetails, wanted: &[&str], error: Error) -> Result<()> {
        let ok = focus.is_empty() || wanted.iter().any(|n| focus.has_name(n));
        if ok { Ok(()) } else { Err(error) }
    }

    fn check_numerical(&self, focus: &TypeDetails, name: &str, id: Id) -> Result<()> {
        let found = focus.describe();
        let error = fail!(self.engine, self.e, id, "FHIRPATH_NUMERICAL_ONLY", name, found);
        self.check_names(focus, &["integer", "decimal", "Quantity"], error)
    }

    fn check_decimal(&self, focus: &TypeDetails, name: &str, id: Id) -> Result<()> {
        let error =
            fail!(self.engine, self.e, id, "FHIRPATH_DECIMAL_ONLY", name, focus.describe());
        self.check_names(focus, &["integer", "decimal"], error)
    }

    fn check_continuous(&self, focus: &TypeDetails, name: &str, integers: bool, id: Id) -> Result<()> {
        let found = focus.describe();
        let error = fail!(self.engine, self.e, id, "FHIRPATH_CONTINUOUS_ONLY", name, found);
        let wanted = ["decimal", "date", "dateTime", "time", "Quantity", "integer"];
        self.check_names(focus, &wanted[..if integers { 6 } else { 5 }], error)
    }

    fn function(
        &mut self,
        context: &mut Context,
        focus: &Types,
        id: Id,
        container: Id,
    ) -> Result<TypeDetails> {
        use Function::*;
        let node = &self.e[id];
        let function = node.function().unwrap_or(Custom);
        let own_name = node.name().unwrap_or("");
        let found = match function {
            Is | As | OfType => vec![string()],
            Custom if self.host.is_type_parameter(own_name, 0) => vec![string()],
            Repeat => vec![self.repeat_types(context, focus, id)?],
            Iif => self.iif_parameters(context, focus, id)?,
            Where | Select | Exists | All => {
                let each = Rc::new(focus.with_status(Status::Singleton));
                self.parameters(context, &each, id, false)?
            }
            _ => self.parameters(context, focus, id, false)?,
        };
        let on_list = matches!(function, First | Last | Tail | Skip | Take);
        if on_list && focus.is_singleton() {
            let message = msg!("FHIRPATH_NOT_A_COLLECTION", self.e.text(container));
            self.warn("FHIRPATH_NOT_A_COLLECTION", message);
        }
        let name = function.code();
        Ok(match function {
            Empty | Not | IsDistinct | AnyTrue | AllTrue | AnyFalse | AllFalse | HasValue
            | HtmlChecks | HtmlChecks2 | Comparable | SameSubject | IsKnown | HasData => boolean(),
            Exists | All => {
                self.check_parameters(id, &found, &[boolean()])?;
                boolean()
            }
            SubsetOf | SupersetOf => {
                let wanted = self.comparable(focus, function == SubsetOf)?;
                self.check_parameters(id, &found, &[wanted])?;
                boolean()
            }
            Distinct | Exclude | Debug => (**focus).clone(),
            Count => integer(),
            Where => {
                self.check_parameters(id, &found, &[boolean()])?;
                self.restrict_targets(focus, id)
            }
            Select | Repeat => found[0].clone(),
            Aggregate => self.engine.anything(focus.status.unwrap_or(Status::Singleton)),
            Item => {
                self.check_ordered(focus, id)?;
                self.check_parameters(id, &found, &[integer()])?;
                focus.with_status(Status::Singleton)
            }
            As | OfType => {
                self.check_parameters(id, &found, &[string()])?;
                let target = self.type_parameter(focus, id)?;
                let mut types = TypeDetails::singleton(&target);
                if types.can_have_targets() {
                    types.add_targets(focus);
                }
                types
            }
            Type => {
                let system = focus.types.iter().any(ProfiledType::is_system);
                let other = focus.types.iter().any(|t| !t.is_system());
                let info: &[&str] = match (system, other) {
                    (true, true) => &[names::SIMPLE_TYPE_INFO, names::CLASS_INFO],
                    (true, false) => &[names::SIMPLE_TYPE_INFO],
                    _ => &[names::CLASS_INFO],
                };
                TypeDetails::new(Status::Singleton, info)
            }
            Is => {
                self.check_parameters(id, &found, &[string()])?;
                boolean()
            }
            Single => focus.with_status(Status::Singleton),
            First | Last => {
                self.check_ordered(focus, id)?;
                focus.with_status(Status::Singleton)
            }
            Tail => {
                self.check_ordered(focus, id)?;
                (**focus).clone()
            }
            Skip | Take => {
                self.check_ordered(focus, id)?;
                self.check_parameters(id, &found, &[integer()])?;
                (**focus).clone()
            }
            Union | Combine => focus.union(&found[0]),
            Intersect => focus.intersect(&found[0]),
            Iif => {
                if !focus.is_singleton() {
                    let text = self.e.text(id);
                    let message = msg!("FHIRPATH_COLLECTION_STATUS_CONTEXT", "iif", text);
                    self.warn("FHIRPATH_COLLECTION_STATUS_CONTEXT", message);
                }
                self.check_parameters(id, &found, &[boolean()])?;
                let mut types = TypeDetails::default();
                found[1..].iter().for_each(|t| types.update(t));
                types
            }
            Lower | Upper => {
                self.check_string(focus, name, id)?;
                string()
            }
            ToChars => {
                self.check_string(focus, name, id)?;
                TypeDetails::new(Status::Ordered, &[names::STRING])
            }
            IndexOf => {
                self.check_string(focus, name, id)?;
                self.check_parameters(id, &found, &[string()])?;
                integer()
            }
            Substring => {
                self.check_string(focus, "subString", id)?;
                self.check_parameters(id, &found, &[integer(), integer()])?;
                string()
            }
            StartsWith | EndsWith | Matches | Contains => {
                self.check_string(focus, name, id)?;
                self.check_parameters(id, &found, &[string()])?;
                boolean()
            }
            MatchesFull => {
                self.check_string(focus, "matches", id)?;
                self.check_parameters(id, &found, &[string()])?;
                boolean()
            }
            ReplaceMatches | Replace => {
                self.check_string(focus, name, id)?;
                self.check_parameters(id, &found, &[string(), string()])?;
                string()
            }
            Length => {
                self.check_primitive(focus, name, false, id)?;
                integer()
            }
            Children => self.all_child_types(focus, "*", id)?,
            Descendants => self.all_child_types(focus, "**", id)?,
            MemberOf => {
                let wanted = ["string", "code", "uri", "Coding", "CodeableConcept"];
                if !self.has_any(focus, &wanted)? {
                    let found = focus.describe();
                    return Err(fail!(self.engine, self.e, id, "FHIRPATH_CODED_ONLY", name, found));
                }
                self.check_parameters(id, &found, &[string()])?;
                boolean()
            }
            Trace | Check => {
                self.check_parameters(id, &found, &[string()])?;
                (**focus).clone()
            }
            DefineVariable => {
                let wanted = TypeDetails::new(Status::Unordered, &[names::STRING]);
                self.check_parameters(id, &found, &[wanted])?;
                let types = found.get(1).cloned().map_or(focus.clone(), Rc::new);
                self.define_variable(context, id, types)?;
                (**focus).clone()
            }
            Today | Now | ToDate | ToDateTime => {
                let shown = if function == ToDateTime { "ToDateTime" } else { name };
                if matches!(function, ToDate | ToDateTime) {
                    self.check_primitive(focus, shown, false, id)?;
                }
                date_time()
            }
            Resolve => {
                let wanted = ["string", "uri", "url", "Reference", "canonical"];
                if !self.has_any(focus, &wanted)? {
                    let found = focus.describe();
                    return Err(fail!(self.engine, self.e, id, "FHIRPATH_REFERENCE_ONLY", name, found));
                }
                let mut types = TypeDetails::singleton("Resource");
                types.status = focus.status;
                types
            }
            Extension => {
                self.check_parameters(id, &found, &[string()])?;
                self.extension(focus, id)
            }
            Encode | Decode | Escape | Unescape | Join => {
                self.check_parameters(id, &found, &[string()])?;
                string()
            }
            Trim => string(),
            Split => {
                self.check_parameters(id, &found, &[string()])?;
                TypeDetails::new(Status::Ordered, &[names::STRING])
            }
            ToInteger => {
                self.check_primitive(focus, name, true, id)?;
                integer()
            }
            ToDecimal => {
                self.check_primitive(focus, name, true, id)?;
                decimal()
            }
            ToString => {
                self.check_primitive(focus, name, true, id)?;
                string()
            }
            ToQuantity => {
                self.check_primitive(focus, name, true, id)?;
                TypeDetails::singleton(names::QUANTITY)
            }
            ToBoolean => {
                self.check_primitive(focus, name, false, id)?;
                boolean()
            }
            ToTime => {
                self.check_primitive(focus, "ToTime", false, id)?;
                TypeDetails::singleton(names::TIME)
            }
            ConvertsToString | ConvertsToQuantity => {
                self.check_primitive(focus, name, true, id)?;
                boolean()
            }
            ConvertsToInteger | ConvertsToDecimal | ConvertsToDateTime | ConvertsToDate
            | ConvertsToTime | ConvertsToBoolean => {
                self.check_primitive(focus, name, false, id)?;
                boolean()
            }
            ConformsTo | HasTemplateIdOf => {
                self.check_parameters(id, &found, &[string()])?;
                boolean()
            }
            Abs => {
                self.check_numerical(focus, name, id)?;
                TypeDetails::new(Status::Singleton, &focus.uris())
            }
            Sort => TypeDetails::new(Status::Ordered, &focus.uris()),
            Coalesce => {
                let mut types = TypeDetails::default();
                found.iter().for_each(|t| types.update(t));
                types
            }
            Truncate | Floor | Ceiling => {
                self.check_decimal(focus, name, id)?;
                integer()
            }
            Round => {
                self.check_decimal(focus, name, id)?;
                self.check_parameters(id, &found, &[integer()])?;
                decimal()
            }
            Exp | Ln | Sqrt => {
                self.check_numerical(focus, name, id)?;
                decimal()
            }
            Log | Power => {
                self.check_numerical(focus, name, id)?;
                let numbers = hash_order(vec![names::INTEGER, names::DECIMAL]);
                let wanted = TypeDetails::new(Status::Singleton, &numbers);
                self.check_parameters(id, &found, &[wanted])?;
                if function == Log {
                    decimal()
                } else {
                    TypeDetails::new(Status::Singleton, &focus.uris())
                }
            }
            LowBoundary | HighBoundary => {
                self.check_continuous(focus, name, true, id)?;
                self.check_parameters(id, &found, &[integer()])?;
                let has = |names: &[&str]| names.iter().any(|n| focus.has_name(n));
                // The odd results and the spelling of `datetime` are Java's.
                if has(&["date", "datetime", "instant"]) {
                    TypeDetails::new(Status::Singleton, &[names::DECIMAL, names::DATE_TIME])
                } else if has(&["time"]) {
                    TypeDetails::new(Status::Singleton, &[names::TIME, names::TIME])
                } else if has(&["decimal", "integer"]) {
                    decimal()
                } else {
                    date_time()
                }
            }
            Precision => {
                self.check_continuous(focus, name, false, id)?;
                integer()
            }
            Section | Entry | EntryIn => {
                let count = TypeDetails::new(Status::Singleton, &[names::INTEGER, names::STRING]);
                let wanted = [string(), string(), integer(), count];
                let skip = usize::from(function == EntryIn);
                self.check_parameters(id, &found, &wanted[skip..])?;
                let section = format!("{FHIR_NS}Composition#Composition.section");
                let result = if function == Section { section.as_str() } else { "Resource" };
                TypeDetails::new(Status::Ordered, &[result])
            }
            Resources | ResourcesIn => {
                self.check_parameters(id, &found, &[string(), string(), string()])?;
                let index = if function == Resources { 2 } else { 1 };
                TypeDetails::new(Status::Ordered, &[&self.document_type(id, index)])
            }
            HasCoding => {
                self.check_parameters(id, &found, &[string(), string(), string()])?;
                if !focus.is_empty() && !self.has_any(focus, &["Coding", "CodeableConcept"])? {
                    let found = focus.describe();
                    let id_ = "FHIRPATH_DOC_CODING_ONLY";
                    return Err(self.engine.error(id_, msg!(id_, name, found), self.e, id));
                }
                boolean()
            }
            Custom => self.host.check_function(own_name, focus, &found)?,
        })
    }

    /// `where(resolve() is X)` on a reference leaves X as its only target.
    fn restrict_targets(&self, focus: &TypeDetails, id: Id) -> TypeDetails {
        let mut types = focus.clone();
        let condition = &self.e[self.e[id].parameters()[0]];
        let is_resolve = condition.function() == Some(Function::Resolve);
        if focus.has_name("Reference") && is_resolve && condition.operation == Some(Operation::Is) {
            types.choice = false;
            types.targets = None;
            if let Some(name) = condition.next.and_then(|n| self.e[n].name()) {
                types.add_target(name);
            }
        }
        types
    }

    /// The focus of `subsetOf()` or `supersetOf()` with the System types its types stand for, since
    /// items are compared by value.
    fn comparable(&self, focus: &TypeDetails, unordered: bool) -> Result<TypeDetails> {
        let mut result = focus.clone();
        if unordered {
            result = focus.with_status(Status::Unordered);
        }
        for uri in focus.uris() {
            for system in [
                names::STRING,
                names::BOOLEAN,
                names::INTEGER,
                names::DECIMAL,
                names::DATE_TIME,
                names::TIME,
                names::QUANTITY,
            ] {
                if TypeDetails::singleton(system).has_type(&self.engine.model, uri)? {
                    result.add_name(system);
                }
            }
        }
        Ok(result)
    }

    fn define_variable(&self, context: &mut Context, id: Id, types: Types) -> Result<()> {
        let Some(name) = self.e[self.e[id].parameters()[0]].constant_text() else {
            return Ok(());
        };
        if is_reserved(&name) || context.variable(&name).is_some() {
            let id = "FHIRPATH_REDEFINE_VARIABLE";
            return Err(Error::coded(id, format!("Redefine of variable {name}")));
        }
        context.variables.push((name, types));
        Ok(())
    }

    /// The type given to `as()` or `ofType()`, as a URL.
    fn type_parameter(&mut self, focus: &TypeDetails, id: Id) -> Result<String> {
        let parameter = self.e[id].parameters()[0];
        if self.e[parameter].inner.is_none() && self.e[parameter].name().is_none() {
            return Err(Error::new("Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"tn\" is null"));
        }
        let written = type_text(self.e, parameter);
        let resolved = self.engine.resolve_type_name(&written);
        let name = resolved.unwrap_or(if written.contains('.') {
            written
        } else {
            format!("FHIR.{written}")
        });
        let target = if name.starts_with("System.") {
            format!("{FP_NS}{name}")
        } else if let Some(name) = name.strip_prefix("FHIR.") {
            fhir_url(name)
        } else if let Some(name) = name.strip_prefix("CDA.") {
            cda_url(name)
        } else {
            name
        };
        if self.is_impossible(focus, &target) {
            let text = self.e.text(id);
            let found = focus.describe_short();
            let message = msg!("FHIRPATH_OFTYPE_IMPOSSIBLE", found, &target, text);
            self.warn("FHIRPATH_OFTYPE_IMPOSSIBLE", message);
        }
        Ok(target)
    }

    fn is_impossible(&self, focus: &TypeDetails, target: &str) -> bool {
        let base_of = |url: &String| {
            let base = self.engine.model.find_profile(url, None)?.base.clone()?;
            Some(base.split('|').next().unwrap_or(&base).to_string())
        };
        let is_type = |url: String| focus.types.iter().any(|t| t.profiles.is_empty() && t.uri == url);
        !chain(Some(target.to_string()), base_of).any(is_type) && !focus.has_name(target)
    }

    fn extension(&mut self, focus: &TypeDetails, id: Id) -> TypeDetails {
        let any = TypeDetails::new(Status::Ordered, &["Extension"]);
        let Some(url) = self.e[self.e[id].parameters()[0]].constant_text() else { return any };
        let nested = !is_absolute_url(&url) && focus.has_name("Extension");
        if nested {
            let mut types = TypeDetails::new(Status::Ordered, &[]);
            for profile in focus.profiles_of("Extension") {
                let (extension, inside) = match profile.split_once('#') {
                    // Java looks for the nested extension under the URL here, so it finds nothing.
                    Some((url, _)) => (url, Some(url)),
                    None => (profile.as_str(), None),
                };
                let Some(sd) = self.engine.model.find_profile(extension, None) else { continue };
                let element = match inside {
                    None => format!("Extension.extension:{url}"),
                    Some(inside) => format!("{inside}.extension:{url}"),
                };
                if sd.elements_or_none().iter().any(|ed| ed.id == element) {
                    let mut found = ProfiledType::new("Extension");
                    found.profiles.push(format!("{}#{element}", sd.url));
                    types.add(found);
                }
            }
            if !types.is_empty() {
                return types;
            }
        } else if let Some(found) = self.extension_definition(focus, &url) {
            return TypeDetails::new(Status::Ordered, &[&found]);
        }
        self.warn("FHIRPATH_UNKNOWN_EXTENSION", msg!("FHIRPATH_UNKNOWN_EXTENSION", &url));
        any
    }

    fn extension_definition(&self, focus: &TypeDetails, url: &str) -> Option<String> {
        if is_absolute_url(url) {
            let found = self.engine.model.find_profile(url, None).map(|sd| sd.url.clone());
            self.extensions.borrow_mut().extend(found.clone());
            return found;
        }
        let sd = self.engine.model.find_profile(focus.first_uri()?, None)?;
        let fixes = |ed: &ElementDefinition| {
            let props = ed.source.as_object().map_or(&[][..], |o| &o.props);
            props.iter().any(|p| p.name.starts_with("fixed") && p.value.primitive_text() == Some(url))
        };
        sd.elements_or_none().iter().any(|ed| fixes(ed)).then(|| sd.url.clone())
    }

    /// The type that `resources()` and `resourcesIn()` give, if it is written as a literal.
    fn document_type(&self, id: Id, index: usize) -> String {
        let parameter = self.e[id].parameters().get(index).map(|p| &self.e[*p]);
        let name = parameter.filter(|p| p.inner.is_none()).and_then(|p| p.constant_text());
        let known = |n: &String| self.engine.model.resource_names().contains(n);
        name.filter(known).unwrap_or("Resource".into())
    }

    fn all_child_types(&mut self, focus: &TypeDetails, mask: &str, id: Id) -> Result<TypeDetails> {
        let mut result = TypeDetails::new(Status::Unordered, &[]);
        self.included.clear();
        for uri in focus.uris() {
            self.child_types(uri, mask, &mut result, id, None)?;
        }
        Ok(result)
    }

    fn is_abstract(&self, types: &[TypeRef]) -> bool {
        matches!(types, [only] if self.engine.model.is_abstract_type(&only.raw_code))
    }

    fn unknown_type(&self, name: &str, place: &str, id: Id) -> Error {
        fail!(self.engine, self.e, id, "FHIRPATH_UNKNOWN_TYPE", name, place)
    }

    /// Adds the types of the children with a name; `*` stands for all children and `**` for all
    /// descendants.
    fn child_types(
        &mut self,
        uri: &str,
        name: &str,
        result: &mut TypeDetails,
        id: Id,
        focus: Option<&Types>,
    ) -> Result<()> {
        if uri == format!("{FHIR_NS}xhtml") {
            return Ok(());
        }
        if uri == names::QUANTITY {
            match name {
                "value" => result.add_name(names::DECIMAL),
                "unit" => result.add_name(names::STRING),
                _ => return Ok(()),
            };
            return Ok(());
        }
        if uri == names::SIMPLE_TYPE_INFO || uri == names::CLASS_INFO {
            if matches!(name, "name" | "namespace") {
                result.add_name(names::STRING);
            }
            return Ok(());
        }
        if uri.starts_with("http://hl7.org/fhirpath/System.") {
            return Ok(());
        }
        let (url, path) = match uri.split_once('#') {
            Some((url, path)) => (url, Some(path)),
            None => (uri, None),
        };
        let model = &self.engine.model;
        let Some(sd) = model.fetch_type(url).or_else(|| model.find_profile(url, None)) else {
            if url.starts_with(FP_NS) {
                return Ok(());
            }
            return Err(self.unknown_type(url, "getChildTypesByName#1", id));
        };
        let (structures, tail) = self.structures_of(&sd, path, id)?;
        for structure in structures {
            let root = structure.root_or_fail().map_err(|error| self.without_elements(&structure, name, error))?;
            let path = format!("{}{tail}", root.path);
            match name {
                "**" => self.descendant_types(&structure, &path, result, id)?,
                "*" => self.any_child_types(&structure, &path, result, focus),
                _ => {
                    let path = format!("{path}.{name}");
                    self.named_child_types(&structure, &path, result, id, focus)?;
                }
            }
        }
        Ok(())
    }

    /// What Java fails with for the children of a structure without a snapshot: an empty element may have been added to it.
    fn without_elements(&self, sd: &Structure, name: &str, error: String) -> Error {
        // It is gone again where making the snapshot fails late, which Java tries at each use.
        let is_removed = sd.generated.as_ref().is_some_and(|g| g.is_removed);
        let was_added = self.extensions.borrow().contains(&sd.url) || self.engine.model.context.has_empty_element(sd);
        if is_removed || !was_added {
            return error.into();
        }
        let call = if matches!(name, "*" | "**") { "startsWith(String)" } else { "equals(Object)" };
        let of = "org.hl7.fhir.model.core.ElementDefinition.getPath()";
        Error::new(format!("Cannot invoke \"String.{call}\" because the return value of \"{of}\" is null"))
    }

    /// The structures to look for children in, and the path within them to add to the root's.
    fn structures_of(
        &self,
        sd: &Structure,
        path: Option<&str>,
        id: Id,
    ) -> Result<(Vec<Structure>, String)> {
        let model = &self.engine.model;
        let Some(path) = path else { return Ok((model.with_descendants(sd), String::new())) };
        let mut found = self.elements(sd, path, false, id)?;
        let found = if found.len() == 1 { found.pop() } else { None };
        let Some(found) = found.filter(|m| self.has_data_type(&m.definition)) else {
            let tail = path.find('.').map_or("", |i| &path[i..]);
            return Ok((model.with_descendants(sd), tail.to_string()));
        };
        if let Some(fixed) = &found.fixed_type {
            let url = code_url(fixed);
            let known = model.find_profile(&url, Some(sd));
            let known = known.ok_or_else(|| self.unknown_type(&url, "getChildTypesByName#2", id))?;
            return Ok((vec![known], String::new()));
        }
        let mut structures = Vec::new();
        for t in &found.definition.types {
            let url = code_url(&t.raw_code);
            let known = model.find_profile(&url, None);
            let known = known.ok_or_else(|| self.unknown_type(&url, "getChildTypesByName#3", id))?;
            structures.extend(model.with_descendants(&known));
        }
        Ok((structures, String::new()))
    }

    fn has_data_type(&self, element: &ElementDefinition) -> bool {
        element.types.first().is_some_and(|t| {
            let code = t.raw_code.as_str();
            !matches!(code, "Element" | "BackboneElement")
                && !self.engine.model.is_abstract_type(code)
        })
    }

    fn descendant_types(
        &mut self,
        structure: &Structure,
        path: &str,
        result: &mut TypeDetails,
        id: Id,
    ) -> Result<()> {
        let inside = |ed: &ElementDefinition| {
            ed.path.strip_prefix(path).is_some_and(|rest| rest.starts_with('.'))
        };
        let model = &self.engine.model;
        let mut found: Vec<String> = Vec::new();
        for ed in structure.elements_or_none().iter().filter(|ed| inside(ed)) {
            crate::budget::look();
            if let Some(reference) = &ed.content_reference {
                let element = reference.find('#').map(|i| &reference[i..]).ok_or_else(|| {
                    Error::new(format!("ContentReference doesn't contain a #: {reference}"))
                })?;
                found.push(format!("{}{element}", structure.type_name));
                continue;
            }
            for t in ed.types.iter().filter(|t| !t.raw_code.is_empty()) {
                let code = t.raw_code.as_str();
                if code == "Resource" {
                    found.extend(model.resource_names().iter().cloned());
                } else if matches!(code, "Element" | "BackboneElement" | "Base") || model.is_abstract(code)
                {
                    found.push(format!("{}#{}", structure.type_name, ed.path));
                } else {
                    found.push(code.to_string());
                }
            }
        }
        for name in found {
            if !self.included.insert(name.clone()) {
                continue;
            }
            if !result.has_type(&self.engine.model, &name)? {
                let uri = result.add_name(&name);
                self.child_types(&uri, "**", result, id, None)?;
            }
        }
        Ok(())
    }

    fn any_child_types(
        &self,
        structure: &Structure,
        path: &str,
        result: &mut TypeDetails,
        focus: Option<&Types>,
    ) {
        for ed in structure.elements_or_none().iter() {
            crate::budget::look();
            let rest = ed.path.strip_prefix(path).and_then(|rest| rest.strip_prefix('.'));
            if !rest.is_some_and(|rest| !rest.contains('.')) {
                continue;
            }
            for t in &ed.types {
                match t.raw_code.as_str() {
                    "" => {
                        result.add_name(names::STRING);
                    }
                    "Element" | "BackboneElement" => {
                        result.add_name(&format!("{}#{}", structure.type_name, ed.path));
                    }
                    "Resource" => self.engine.model.resource_names().iter().for_each(|n| {
                        result.add_name(n);
                    }),
                    code => {
                        result.add_name(code);
                        copy_targets(ed, t, focus, result);
                    }
                }
            }
        }
    }

    fn named_child_types(
        &self,
        structure: &Structure,
        path: &str,
        result: &mut TypeDetails,
        id: Id,
        focus: Option<&Types>,
    ) -> Result<()> {
        let polymorphic = self.engine.settings.allow_polymorphic_names;
        for found in self.elements(structure, path, polymorphic, id)? {
            let ed = &found.definition;
            result.choice |= ed.path.ends_with("[x]");
            if let Some(fixed) = found.fixed_type.filter(|f| !f.is_empty()) {
                result.add_name(&fixed);
                continue;
            }
            if let Some(source) = &found.source {
                let own = ProfiledType::new(&format!("{}#{}", structure.type_name, ed.path));
                result.add_with_status(element_status(source)?, own);
                continue;
            }
            for t in &ed.types {
                let mut added = match t.raw_code.as_str() {
                    "" => {
                        let ids = ["Element.id", "Extension.url"];
                        let base = ed.base_path.as_deref().unwrap_or("");
                        if ids.contains(&ed.id.as_str()) || ids.contains(&base) || base == "Resource.id" {
                            result.add_name(names::STRING);
                        }
                        break;
                    }
                    code if matches!(code, "Element" | "BackboneElement")
                        || self.engine.model.is_abstract_type(code) =>
                    {
                        ProfiledType::new(&format!("{}#{path}", structure.url))
                    }
                    "Resource" => {
                        self.engine.model.resource_names().iter().for_each(|n| {
                            result.add_name(n);
                        });
                        continue;
                    }
                    _ => ProfiledType::new(&t.code),
                };
                added.profiles.extend(t.profiles.iter().cloned());
                added.bindings.extend(ed.source.get("binding").cloned());
                result.add_with_status(element_status(ed)?, added);
                copy_targets(ed, t, focus, result);
            }
        }
        Ok(())
    }

    /// Finds the elements at a path, going into the definitions of data types. With `typed_names`,
    /// `valueString` finds `value[x]`.
    fn elements(&self, sd: &Structure, path: &str, typed_names: bool, id: Id) -> Result<Vec<Match>> {
        self.elements_after(sd, path, typed_names, id, &mut Vec::new())
    }

    /// The same after references to content have led here from other paths of the structure.
    fn elements_after(&self, sd: &Structure, path: &str, typed_names: bool, id: Id, before: &mut Vec<String>) -> Result<Vec<Match>> {
        let plain = |definition: &Arc<ElementDefinition>, fixed_type| {
            vec![Match { definition: definition.clone(), fixed_type, source: None }]
        };
        for ed in sd.elements_or_none().iter() {
            crate::budget::look();
            if ed.path == path {
                let Some(reference) = &ed.content_reference else { return Ok(plain(ed, None)) };
                let target = self.element_by_reference(sd, reference);
                let missing = || Error::new(format!("Unable to find {reference}"));
                let mut found = plain(&target.ok_or_else(missing)?, None);
                found[0].source = Some(ed.clone());
                return Ok(found);
            }
            let choice = ed.path.strip_suffix("[x]").and_then(|stem| path.strip_prefix(stem));
            match choice {
                Some("") => return Ok(plain(ed, None)),
                Some(suffix) if typed_names => {
                    let lower = uncapitalize(suffix);
                    let primitive = self.engine.model.primitive_names().contains(&lower);
                    let fixed = if primitive { lower } else { suffix.to_string() };
                    return Ok(plain(ed, Some(fixed)));
                }
                _ => {}
            }
            let Some(rest) = path.strip_prefix(&ed.path).filter(|rest| rest.starts_with('.')) else {
                continue;
            };
            if ed.path.contains('.') && !ed.types.is_empty() && !self.is_abstract(&ed.types) {
                return self.elements_in_types(sd, ed, rest, typed_names, id);
            }
            if let Some(reference) = &ed.content_reference {
                let missing = || {
                    Error::new(format!(
                        "Unable to find path {path} with a content reference of {reference}"
                    ))
                };
                let target = self.element_by_reference(sd, reference).ok_or_else(missing)?;
                let path = format!("{}{rest}", target.path);
                if before.contains(&path) {
                    // Own text: Java follows them until its stack is full.
                    return Err(Error::new(format!("The content reference {reference} leads back to itself")));
                }
                before.push(path.clone());
                let mut found = self.elements_after(sd, &path, typed_names, id, before)?;
                found.iter_mut().for_each(|m| m.source = Some(ed.clone()));
                return Ok(found);
            }
        }
        Ok(Vec::new())
    }

    fn elements_in_types(
        &self,
        sd: &Structure,
        ed: &ElementDefinition,
        rest: &str,
        typed_names: bool,
        id: Id,
    ) -> Result<Vec<Match>> {
        let mut found = Vec::new();
        for t in &ed.types {
            let Some(inner) = self.engine.model.find_profile(&code_url(&t.raw_code), Some(sd)) else {
                let code = &ed.types[0].raw_code;
                let place = "getElementDefinition";
                return Err(fail!(self.engine, self.e, id, "FHIRPATH_NO_TYPE", code, place));
            };
            let path = format!("{}{rest}", inner.id.as_deref().unwrap_or("null"));
            found.extend(self.elements(&inner, &path, typed_names, id)?);
        }
        Ok(found)
    }

    fn element_by_reference(&self, sd: &Structure, reference: &str) -> Option<Arc<ElementDefinition>> {
        let own = |sd: Structure| reference.strip_prefix(&sd.url).filter(|rest| rest.starts_with('#'));
        let wanted = chain(Some(sd.clone()), |sd| self.engine.model.base_of(sd).ok()?).find_map(own);
        let id = wanted.unwrap_or(reference).strip_prefix('#')?;
        sd.elements_or_none().iter().find(|ed| ed.id == id).cloned()
    }
}

/// Names that cannot be used for variables.
pub(super) fn is_reserved(name: &str) -> bool {
    matches!(name, "sct" | "loinc" | "ucum" | "resource" | "rootResource" | "context")
}

/// A type name written as a parameter, with its namespace if it has one.
pub(super) fn type_text(e: &Expression, id: Id) -> String {
    let node = &e[id];
    let name = node.name().unwrap_or("null");
    match node.inner {
        Some(inner) => format!("{name}.{}", e[inner].name().unwrap_or("null")),
        None => name.to_string(),
    }
}

/// Java throws an `Error` for an element that does not say how often it may be there, which ends the run (`element-without-a-max`).
fn element_status(ed: &ElementDefinition) -> Result<Status> {
    match ed.max.as_deref() {
        None => Ok(Status::Singleton),
        max => match parse_max(max).map_err(Error::new)? {
            i32::MIN..=1 => Ok(Status::Singleton),
            _ => Ok(Status::Ordered),
        },
    }
}

fn copy_targets(ed: &ElementDefinition, t: &TypeRef, focus: Option<&Types>, result: &mut TypeDetails) {
    if !t.target_profiles.is_empty() {
        t.target_profiles.iter().for_each(|url| result.add_target(url));
    } else if let Some(focus) = focus.filter(|f| f.has_name("CodeableReference")) {
        // Here the targets are given on the parent.
        if ed.path.ends_with(".reference") {
            result.add_targets(focus);
        }
    }
}

/// The types of `$this` that a guard can narrow. For a list, `is` can fail because of the number of
/// items, which says nothing about the type.
fn guard_subject(context: &Context) -> Option<Vec<String>> {
    let this = context.this.as_ref().filter(|t| !t.is_empty() && t.is_singleton())?;
    Some(this.uris().into_iter().map(str::to_string).collect())
}

/// The types to check the operand after an operator against, or nothing if they are not narrowed.
fn narrowed(operation: Operation, guard: &Guard) -> Option<&[String]> {
    match operation {
        Operation::And | Operation::Implies => Some(&guard.when_true),
        Operation::Or => Some(&guard.when_false),
        _ => None,
    }
}

fn combine(
    operation: Operation,
    left: Option<Guard>,
    right: Option<Guard>,
    subject: &[String],
) -> Option<Guard> {
    if left.is_none() && right.is_none() {
        return None;
    }
    let any = || Guard { when_true: subject.to_vec(), when_false: subject.to_vec() };
    let (l, r) = (left.unwrap_or_else(any), right.unwrap_or_else(any));
    match operation {
        Operation::And => Some(Guard {
            when_true: intersect(&l.when_true, &r.when_true),
            when_false: union(&l.when_false, &r.when_false),
        }),
        Operation::Or => Some(Guard {
            when_true: union(&l.when_true, &r.when_true),
            when_false: intersect(&l.when_false, &r.when_false),
        }),
        Operation::Implies => Some(Guard {
            when_true: union(&l.when_false, &r.when_true),
            when_false: intersect(&l.when_true, &r.when_false),
        }),
        _ => None,
    }
}

/// Keeps the types that a guard leaves, with their profiles, and adds the more specific ones that it
/// introduced.
fn narrow(types: Option<&Types>, kept: &[String]) -> TypeDetails {
    let Some(types) = types else { return TypeDetails::default() };
    let mut result = TypeDetails { status: types.status, ..TypeDetails::default() };
    types.types.iter().filter(|t| kept.contains(&t.uri)).for_each(|t| result.add(t.clone()));
    for uri in hash_order(kept.to_vec()) {
        if !result.contains_uri(&uri) {
            result.add_name(&uri);
        }
    }
    result.add_targets(types);
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    Integer,
    Decimal,
    String,
    Date,
    DateTime,
    Time,
    Quantity,
    Other,
    /// It could be anything, so it is never an error.
    Unknown,
}

/// The type a pair of operands gives, or nothing if they cannot go together.
fn arithmetic_result(operation: Operation, l: Category, r: Category, left: &str) -> Option<&str> {
    use Category::*;
    let number = |c| matches!(c, Integer | Decimal);
    let measure = |c| number(c) || c == Quantity;
    let numbers = if (l, r) == (Integer, Integer) {
        Some(names::INTEGER)
    } else if number(l) && number(r) {
        Some(names::DECIMAL)
    } else {
        None
    };
    let quantity =
        (measure(l) && measure(r) && (l == Quantity || r == Quantity)).then_some(names::QUANTITY);
    let moved = (matches!(l, Date | DateTime | Time) && r == Quantity).then_some(left);
    let text = (l == String && r == String).then_some(names::STRING);
    match operation {
        Operation::Plus => text.or(numbers).or(quantity).or(moved),
        Operation::Minus => numbers.or(quantity).or(moved),
        Operation::Times => numbers.or(quantity),
        Operation::DivideBy => numbers.map(|_| names::DECIMAL).or(quantity),
        Operation::Div | Operation::Mod => numbers,
        Operation::Concatenate => text,
        _ => None,
    }
}
