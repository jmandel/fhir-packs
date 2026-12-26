//! ViewDefinitions as the first versions of SQL on FHIR defined them, with a logical model. Java's
//! `org.hl7.fhir.services.sql.Validator` checks the JSON itself, and words its messages differently.

use super::super::definition::Checking;
use super::columns::{difference, families, family, is_simple, stated_name, Column};
use super::is_condition;
use crate::fhirpath::node::{Constant, Expression, Kind as Part};
use crate::fhirpath::temporal::{self, DateTime};
use crate::fhirpath::text::ParseNumber;
use crate::fhirpath::types::Status;
use crate::fhirpath::{Checked, TypeDetails};
use crate::json::{Kind, Node};
use crate::message::{Severity, ValidationMessage};
use crate::timezone::TimeZone;
use crate::validator::node::El;
use crate::validator::report::Messages;
use crate::validator::Validator;

const HOST: Checking = Checking { has_context: true };

// No text: names of properties.
const VIEW: &str = "resourceType resourceDefinition id meta implicitRules language text contained modifierExtension \
    url identifier version versionAlgorithmString versionAlgorithmCoding name title status experimental date \
    publisher contact description useContext jurisdiction purpose copyright copyrightLabel approvalDate \
    lastReviewDate effectivePeriod topic author editor reviewer endorser relatedArtifact resource profile \
    fhirVersion constant select where";
// No text: names of properties.
const SELECT: &str = "id modifierExtension column select forEach forEachOrNull repeat unionAll";
// No text: names of properties.
const COLUMN: &str = "id modifierExtension path name description collection type tag";
// No text: names of properties.
const WHERE: &str = "id modifierExtension path description";
// No text: names of properties.
const CONSTANT: &str = "id modifierExtension name valueBase64Binary valueBoolean valueCanonical valueCode valueDate \
    valueDateTime valueDecimal valueId valueInstant valueInteger valueInteger64 valueOid valueString \
    valuePositiveInt valueTime valueUnsignedInt valueUri valueUrl valueUuid";
/// The values of constants, in the order in which Java looks for them.
const VALUES: [&str; 19] = [
    "valueBase64Binary", "valueBoolean", "valueCanonical", "valueCode", "valueDate", "valueDateTime", "valueDecimal",
    "valueId", "valueInstant", "valueInteger", "valueInteger64", "valueOid", "valueString", "valuePositiveInt",
    "valueTime", "valueUnsignedInt", "valueUri", "valueUrl", "valueUuid",
];

type Columns = Vec<Option<Column>>;

fn is_valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn string(n: &Node) -> Option<&str> {
    match &n.kind {
        Kind::String(s) => Some(s),
        _ => None,
    }
}

/// Why a value cannot be read as its type.
fn value_problem(name: &str, text: &str) -> Option<String> {
    let date = |kind| DateTime::parse(kind, text, TimeZone::default()).err();
    match name {
        "valueDate" => date(temporal::Kind::Date),
        "valueDateTime" => date(temporal::Kind::DateTime),
        "valueInstant" => date(temporal::Kind::Instant),
        "valueInteger" | "valuePositiveInt" | "valueUnsignedInt" if text.parse_number::<i32>().is_err() => {
            Some(format!("java.lang.NumberFormatException: For input string: \"{text}\""))
        }
        "valueInteger64" if text.parse_number::<i64>().is_err() => {
            Some(format!("java.lang.NumberFormatException: For input string: \"{text}\""))
        }
        _ => None,
    }
}

struct Source<'a> {
    validator: &'a Validator,
    resource: String,
    issues: Vec<ValidationMessage>,
}

impl Validator {
    /// Checks the JSON of a view. Content that was not JSON is not checked.
    pub(in crate::validator::specials) fn check_view_source(&self, m: &mut Messages, el: &El, path: &str) -> bool {
        let Some(node) = json_of(el) else { return true };
        let mut source = Source { validator: self, resource: String::new(), issues: Vec::new() };
        source.check_view(path, node);
        let ok = !source.issues.iter().any(|i| i.severity.is_error());
        m.list.extend(source.issues);
        ok
    }
}

/// The JSON that an element was read from.
fn json_of(el: &El) -> Option<&Node> {
    let root = el.tree.source.as_deref()?;
    let mut steps: Vec<(String, Option<usize>)> = Vec::new();
    let mut place = el.clone();
    while let Some(parent) = place.parent() {
        steps.push((place.name.clone(), place.index));
        place = parent;
    }
    steps.iter().rev().try_fold(root, |node, (name, index)| {
        let found = node.get(name)?;
        match found.as_array() {
            Some(items) => items.get(index.unwrap_or(0)),
            None => Some(found),
        }
    })
}

impl Source<'_> {
    fn issue(&mut self, severity: Severity, code: &'static str, path: &str, at: &Node, text: String) {
        let place = (at.start.line, at.start.col);
        self.issues.push(ValidationMessage::new(severity, code, place, Some(path.to_string()), text));
    }

    fn error(&mut self, path: &str, at: &Node, text: impl Into<String>, code: &'static str) {
        self.issue(Severity::Error, code, path, at, text.into());
    }

    fn warn(&mut self, path: &str, at: &Node, text: impl Into<String>) {
        self.issue(Severity::Warning, "business-rule", path, at, text.into());
    }

    fn check_properties(&mut self, node: &Node, path: &str, known: &str) {
        for p in node.as_object().into_iter().flat_map(|o| &o.props) {
            if p.name != "extension" && !known.split_whitespace().any(|k| k == p.name) {
                self.error(&format!("{path}.{}", p.name), &p.value, format!("Unknown JSON property {}", p.name), "unknown");
            }
        }
    }

    /// The objects of a list, unless there is something else in it.
    fn objects<'n>(&mut self, node: &'n Node, path: &str, name: &str) -> &'n [Node] {
        let Some(list) = node.get(name) else { return &[] };
        let Some(items) = list.as_array() else {
            self.error(&format!("{path}.{name}"), list, format!("{name} must be an array"), "invalid");
            return &[];
        };
        // JAVA-BUG(place-in-a-list): these are not counted, so every message has the place of the first. Right would be
        // the place of each.
        for i in items.iter().filter(|i| i.as_object().is_none()) {
            self.error(&format!("{path}.{name}[0]"), i, format!("{name}[0] must be an object"), "invalid");
        }
        if items.iter().all(|i| i.as_object().is_some()) { items } else { &[] }
    }

    fn check_view(&mut self, path: &str, view: &Node) {
        self.check_properties(view, path, VIEW);
        match view.get("name").map(|n| (n, string(n))) {
            None => {}
            Some((_, None)) => self.error(path, view, "name must be a string", "invalid"),
            Some((n, Some(name))) if !is_valid_name(name) => {
                self.error(&format!("{path}.name"), n, format!("The name '{name}' is not valid"), "invariant");
            }
            Some(_) => {}
        }
        let resource = match view.get("resource").map(|n| (n, string(n))) {
            None => return self.error(path, view, "No resource specified", "required"),
            Some((_, None)) => return self.error(path, view, "resource must be a string", "invalid"),
            Some((n, Some(name))) => (n, name.to_string()),
        };
        if !self.validator.context.is_resource_name(&resource.1) {
            let text = format!("The resource '{}' is not a valid resource type", resource.1);
            return self.error(&format!("{path}.resource"), resource.0, text, "business-rule");
        }
        self.resource = resource.1;
        for (i, c) in self.objects(view, path, "constant").iter().enumerate() {
            self.check_constant(&format!("{path}.constant[{i}]"), c);
        }
        for (i, w) in self.objects(view, path, "where").iter().enumerate() {
            self.check_where(&format!("{path}.where[{i}]"), w);
        }
        let focus = TypeDetails::singleton(&self.resource);
        let before = self.issues.len();
        let selects = self.objects(view, path, "select");
        if self.issues.len() > before {
            return;
        }
        let mut columns: Columns = Vec::new();
        for (i, s) in selects.iter().enumerate() {
            columns.extend(self.check_select(&format!("{path}.select[{i}]"), s, &focus));
        }
        match selects.is_empty() {
            true => self.error(path, view, "No select statements found", "required"),
            false => self.check_names(path, view, &mut columns),
        }
    }

    fn check_constant(&mut self, path: &str, constant: &Node) {
        self.check_properties(constant, path, CONSTANT);
        match constant.get("name").map(|n| (n, string(n))) {
            None => self.error(path, constant, "No name provided", "required"),
            Some((_, None)) => self.error(path, constant, "Name must be a string", "invalid"),
            Some((n, Some(name))) if !is_valid_name(name) => {
                self.error(&format!("{path}.name"), n, format!("The name '{name}' is not valid"), "invariant");
            }
            Some(_) => {}
        }
        let Some((name, value)) = VALUES.iter().find_map(|v| Some((*v, constant.get(v)?))) else {
            return self.error(path, constant, "No value found", "required");
        };
        let (fits, wanted) = match name {
            "valueBoolean" => (matches!(value.kind, Kind::Boolean(_)), "boolean"),
            "valueDecimal" | "valueInteger" | "valueInteger64" | "valuePositiveInt" | "valueUnsignedInt" => {
                (matches!(value.kind, Kind::Number(_)), "number")
            }
            _ => (string(value).is_some(), "string"),
        };
        let at = format!("{path}.{name}");
        if !fits {
            self.error(&at, value, format!("{name} must be a {wanted}"), "invalid");
        } else if let Some(why) = value_problem(name, value.primitive_text().unwrap_or_default()) {
            self.error(&at, value, format!("Invalid value for {name}: {why}"), "value");
        }
    }

    fn check_where(&mut self, path: &str, node: &Node) {
        self.check_properties(node, path, WHERE);
        let Some(source) = node.get("path") else {
            return self.error(path, node, "No path provided", "required");
        };
        let at = format!("{path}.path");
        let Some(text) = string(source) else {
            return self.error(&at, source, "path must be a string", "invalid");
        };
        let resource = self.resource.clone();
        let engine = &self.validator.engine;
        let checked = engine.parse(text, &HOST).and_then(|e| {
            engine.check_on(&e, Some("Resource"), Some(&resource), &[Some(&resource)], &HOST)
        });
        match self.validator.caught(checked) {
            Err(e) => self.error(&at, source, e, "invalid"),
            Ok(c) if !is_condition(&c.types) => {
                let found = c.types.describe();
                let text = format!("A where path must return a boolean, but the expression {text} returns a {found}");
                self.error(&at, source, text, "business-rule");
            }
            Ok(c) => c.warnings.iter().for_each(|w| self.warn(&at, source, w.message.clone())),
        }
    }

    fn type_check(&self, text: &str, focus: &TypeDetails) -> Result<(Expression, Checked), String> {
        let engine = &self.validator.engine;
        let resource = Some(self.resource.as_str());
        let checked = engine.parse(text, &HOST).and_then(|e| {
            let checked = engine.check_types(&e, Some("Resource"), resource, focus.clone(), false, &HOST)?;
            Ok((e, checked))
        });
        self.validator.caught(checked)
    }

    fn check_select(&mut self, path: &str, select: &Node, focus: &TypeDetails) -> Columns {
        self.check_properties(select, path, SELECT);
        let mut columns: Columns = Vec::new();
        let iterations: Vec<(&str, &Node)> =
            ["forEach", "forEachOrNull", "repeat"].iter().filter_map(|n| Some((*n, select.get(n)?))).collect();
        if iterations.len() > 1 {
            let text = "Only one of forEach, forEachOrNull, or repeat may be specified on a select";
            self.error(path, select, text, "invalid");
        }
        let focus = match iterations.first() {
            None => Some(focus.clone()),
            Some(("repeat", e)) => self.check_repeat(path, e, focus),
            Some((name, e)) => self.check_iteration(path, name, e, focus),
        };
        let Some(focus) = focus else { return columns };
        // JAVA-BUG(place-in-a-list): the items of these lists are not counted, so every message has the place of the
        // first. Right would be the place of each.
        if let Some(list) = select.get("column") {
            let at = format!("{path}.column");
            match list.as_array() {
                None => self.error(&at, list, "column is not an array", "invalid"),
                Some(items) => {
                    for c in items {
                        let at = format!("{at}[0]");
                        match c.as_object() {
                            Some(_) => columns.push(self.check_column(&at, c, &focus)),
                            None => {
                                let text = format!("column[0] is a {} not an object", c.type_name());
                                self.error(&at, list, text, "invalid");
                            }
                        }
                    }
                }
            }
        }
        if let Some(list) = select.get("select") {
            let at = format!("{path}.select");
            match list.as_array() {
                None => self.error(&at, list, "select is not an array", "invalid"),
                Some(items) => {
                    for s in items {
                        let at = format!("{at}[0]");
                        match s.as_object() {
                            Some(_) => columns.extend(self.check_select(&at, s, &focus)),
                            None => self.error(&at, s, "select[0] is not an object", "invalid"),
                        }
                    }
                }
            }
        }
        if let Some(list) = select.get("unionAll") {
            columns.extend(self.check_union(path, list, &focus));
        }
        match columns.is_empty() {
            true => self.error(path, select, "The select has no columns or selects", "required"),
            false => self.check_names(path, select, &mut columns),
        }
        columns
    }

    /// Databases do not distinguish names that only differ in case.
    fn check_names(&mut self, path: &str, at: &Node, columns: &mut Columns) {
        let mut seen: Vec<String> = Vec::new();
        for c in columns.iter_mut().flatten() {
            let Some(first) = seen.iter().find(|s| s.to_lowercase() == c.name.to_lowercase()) else {
                seen.push(c.name.clone());
                continue;
            };
            if !c.is_reported {
                c.is_reported = true;
                let note = if *first == c.name { String::new() } else { format!(" (matches '{first}' ignoring case)") };
                self.error(path, at, format!("Duplicate Column Name '{}'{note}", c.name), "business-rule");
            }
        }
    }

    fn check_iteration(&mut self, path: &str, name: &str, source: &Node, focus: &TypeDetails) -> Option<TypeDetails> {
        let at = format!("{path}.{name}");
        let Some(text) = string(source) else {
            self.error(&at, source, format!("{name} is not a string"), "invalid");
            return None;
        };
        match self.type_check(text, focus) {
            Err(e) => {
                self.error(path, source, e, "invalid");
                None
            }
            Ok((_, c)) => {
                c.warnings.iter().for_each(|w| self.warn(&at, source, w.message.clone()));
                Some(c.types.with_status(Status::Singleton))
            }
        }
    }

    fn check_repeat(&mut self, path: &str, list: &Node, focus: &TypeDetails) -> Option<TypeDetails> {
        let at = format!("{path}.repeat");
        let Some(items) = list.as_array() else {
            self.error(&at, list, "repeat is not an array", "invalid");
            return None;
        };
        if items.is_empty() {
            self.error(&at, list, "repeat must contain at least one expression", "invalid");
            return None;
        }
        let mut types = TypeDetails::default();
        for (i, item) in items.iter().enumerate() {
            let at = format!("{at}[{i}]");
            let Some(text) = string(item) else {
                self.error(&at, item, format!("repeat[{i}] is not a string"), "invalid");
                continue;
            };
            if let Err(e) = self.validator.caught(self.validator.engine.parse(text, &HOST)) {
                self.error(&at, item, e, "invalid");
                continue;
            }
            // A path that does not work here may work on what another one yields.
            match self.type_check(text, focus) {
                Err(e) => self.warn(&at, item, e),
                Ok((_, c)) => {
                    types.update(&c.types);
                    c.warnings.iter().for_each(|w| self.warn(&at, item, w.message.clone()));
                }
            }
        }
        (!types.is_empty()).then(|| types.with_status(Status::Singleton))
    }

    fn check_union(&mut self, path: &str, list: &Node, focus: &TypeDetails) -> Columns {
        let at = format!("{path}.unionAll");
        let Some(items) = list.as_array() else {
            self.error(&at, list, "union is not an array", "invalid");
            return Vec::new();
        };
        let mut branches: Vec<(usize, &Node, Columns)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let at = format!("{at}[{i}]");
            match item.as_object() {
                Some(_) => branches.push((i, item, self.check_select(&at, item, focus))),
                None => self.error(&at, item, format!("unionAll[{i}] is not an object"), "invalid"),
            }
        }
        if items.len() < 2 {
            self.warn(&at, list, "unionAll should have more than one item");
        }
        let mut branches = branches.into_iter();
        let Some((_, _, mut first)) = branches.next() else { return Vec::new() };
        for (i, item, other) in branches {
            if let Some(d) = difference(&mut first, &other, false) {
                let text = format!("unionAll[{i}] column definitions do not match: {d}");
                self.error(&format!("{at}[{i}]"), item, text, "invalid");
            }
        }
        first
    }

    fn check_column(&mut self, path: &str, column: &Node, focus: &TypeDetails) -> Option<Column> {
        self.check_properties(column, path, COLUMN);
        let Some(source) = column.get("path") else {
            self.error(path, column, "no path found", "invalid");
            return None;
        };
        let Some(text) = string(source) else {
            self.error(&format!("{path}.forEach"), source, "forEach is not a string", "invalid");
            return None;
        };
        let (e, checked) = match self.type_check(text, focus) {
            Ok(found) => found,
            Err(e) => {
                self.error(path, source, e, "invalid");
                return None;
            }
        };
        checked.warnings.iter().for_each(|w| self.warn(&format!("{path}.path"), source, w.message.clone()));
        let types = &checked.types;
        let name = self.column_name(path, column, source, &e)?;
        let is_collection = match column.get("collection") {
            None => false,
            Some(c) => c.as_bool().unwrap_or_else(|| {
                self.error(&format!("{path}.collection"), c, "collection is not a boolean", "invalid");
                false
            }),
        };
        let is_single = types.status == Some(Status::Singleton);
        if is_collection {
            if is_single {
                let text = format!("collection is true, but the path statement(s) ('{text}') can only return single values for the column '{name}'");
                self.issue(Severity::Information, "business-rule", path, column, text);
            }
            let text = format!("The column '{name}' is defined as a collection, but collections are not supported in all execution contexts");
            self.warn(path, source, text);
        } else if !is_single {
            let text = format!("This column is not defined as a collection, but the path statement '{text}' might return multiple values for the column '{name}' for some inputs");
            self.warn(path, column, text);
        }
        let (found, stated) = self.column_type(path, column, text, &e, types);
        let [family] = found.as_slice() else {
            let text = format!("Unable to determine a type (found {})", types.describe());
            self.error(path, column, text, "business-rule");
            return None;
        };
        let stated = stated.unwrap_or_else(|| family.clone());
        if !is_simple(family) && family != "null" {
            let text = format!("Column from path '{text}' is a complex type ('{stated}'). This is not supported in some Runners");
            self.warn(path, source, text);
            return None;
        }
        Some(Column::new(name, Some(is_collection), stated))
    }

    fn column_name(&mut self, path: &str, column: &Node, source: &Node, e: &Expression) -> Option<String> {
        if let Some(n) = column.get("name") {
            let at = format!("{path}.name");
            match string(n) {
                Some(name) => {
                    if !is_valid_name(name) {
                        self.error(&at, n, format!("The name '{name}' is not valid"), "value");
                    }
                    return Some(name.to_string());
                }
                None => self.error(&at, n, "name must be a string", "invalid"),
            }
        }
        let natural = match e.distal_names(e.root).as_slice() {
            [Some(name)] => Some(name.to_string()),
            _ => None,
        };
        match natural.as_deref().filter(|n| !is_valid_name(n)) {
            Some(name) => {
                let text = format!("A column name is required. The natural name to chose is '{name}' (from the path)");
                self.error(&format!("{path}.path"), source, text, "invariant");
            }
            None => self.error(path, column, "A column name is required", "required"),
        }
        natural
    }

    /// The families of types that a column can have, and its own type if that is known.
    fn column_type(&mut self, path: &str, column: &Node, text: &str, e: &Expression, types: &TypeDetails) -> (Vec<String>, Option<String>) {
        if matches!(&e[e.root].kind, Part::Constant(Constant::Empty)) {
            return (vec!["null".into()], Some("null".into()));
        }
        let found = families(types, stated_name);
        let mut names: Vec<String> = types.uris().into_iter().map(stated_name).collect();
        names.dedup();
        let own = if let [only] = names.as_slice() { Some(only.clone()) } else { None };
        let Some(t) = column.get("type") else { return (found, own) };
        let at = format!("{path}.type");
        let Some(stated) = string(t) else {
            self.error(&at, t, "type must be a string", "invalid");
            return (found, own);
        };
        let wanted = family(&stated_name(stated));
        if types.has_name(stated) || found.contains(&wanted) {
            return (vec![wanted], Some(stated_name(stated)));
        }
        let list = types.describe();
        let text = format!("The path expression ('{text}') does not return a value of the type '{stated}' - found {list}");
        self.error(&at, t, text, "value");
        (found, own)
    }
}
