//! Builds the element tree from JSON, reporting structural problems as Java's
//! `elementmodel.JsonParser` does.

use crate::context::{self, Context};
use crate::convert::{choices, Release};
use crate::definitions::{Outline, SdKind, Snapshot, StructureDefinition};
use crate::element::{Element, Id, Properties, Property, Special, Tree};
use crate::json::{self, Kind, Loc, Node};
use crate::message::{Severity, ValidationMessage};
use crate::msg;
use crate::xhtml;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

/// The model of views, whose check needs the JSON that they were read from.
pub(crate) const VIEW_DEFINITION: &str = "http://hl7.org/fhir/uv/sql-on-fhir/StructureDefinition/ViewDefinition";

/// Evaluates a FHIRPath condition on an element of a tree that is still being built. Its first
/// element, the root, is the resource.
pub type Condition<'a> = dyn Fn(&Tree, Id, &str) -> Result<bool> + 'a;

#[derive(Default)]
pub struct Options<'a> {
    pub allow_comments: bool,
    /// Logical model to parse as, in place of the content's resourceType.
    pub logical: Option<Arc<StructureDefinition>>,
    /// Needed for definitions whose types depend on the content. Parsing fails without it.
    pub condition: Option<&'a Condition<'a>>,
    /// Number of lines before the content, in the file it comes from.
    pub first_line: i32,
    /// Path of the content in what contains it, in place of its type.
    pub path: Option<String>,
    /// Read the content without checking it: nothing is reported, and fatal problems are errors.
    pub unchecked: bool,
    /// Read as the typed parser for this version, whose choices take more types than the definition names. Those that it
    /// refuses are errors before this.
    pub typed: Option<Release>,
}

/// Java reports the line an element starts on with the column it ends on.
fn position(n: &Node) -> Loc {
    Loc { line: n.start.line, col: n.end.col }
}

fn describe(n: &Node) -> &'static str {
    match n.kind {
        Kind::Array(_) => "an Array",
        Kind::Object(_) => "an Object",
        Kind::Null => "a Null",
        _ => "a Primitive property",
    }
}

/// FHIR type implied by a JSON value, for choices of primitive types.
fn simple_type(n: &Node) -> Option<&'static str> {
    match &n.kind {
        Kind::String(_) => Some("string"),
        Kind::Boolean(_) => Some("boolean"),
        // Java takes null for a number.
        Kind::Null => Some("decimal"),
        Kind::Number(s) => Some(if s.parse::<i32>().is_ok() { "integer" } else { "decimal" }),
        _ => None,
    }
}

/// An object's properties, with a record of which have been used.
struct Props<'a> {
    object: &'a json::Object,
    used: Vec<Cell<bool>>,
    /// Where those with each name are, if there are so many that looking at all takes longer.
    places: Option<HashMap<&'a str, Vec<usize>>>,
}

impl<'a> Props<'a> {
    fn new(object: &'a json::Object) -> Props<'a> {
        let places = (object.props.len() > 32).then(|| {
            let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
            object.props.iter().enumerate().for_each(|(i, p)| places.entry(&p.name).or_default().push(i));
            places
        });
        Props { object, used: vec![Cell::new(false); object.props.len()], places }
    }

    fn find(&self, name: &str, used: bool) -> Option<usize> {
        match &self.places {
            Some(places) => places.get(name)?.iter().copied().find(|i| self.used[*i].get() == used),
            None => (0..self.used.len()).find(|i| self.used[*i].get() == used && self.object.props[*i].name == name),
        }
    }

    fn take(&self, name: &str) -> Option<&'a json::Property> {
        let i = self.find(name, false)?;
        self.used[i].set(true);
        Some(&self.object.props[i])
    }

    fn duplicate(&self, name: &str) -> bool {
        self.find(name, true).is_some()
    }
}

pub struct Parser<'c> {
    context: &'c Context,
    options: Options<'c>,
    tree: Tree,
    pub messages: Vec<ValidationMessage>,
}

type Result<T> = std::result::Result<T, String>;

/// Parses content for validation. The tree is absent if nothing usable was found; an error means
/// the definitions themselves could not be used.
pub fn parse<'a>(
    context: &'a Context,
    source: &str,
    options: Options<'a>,
) -> Result<(Option<Tree>, Vec<ValidationMessage>)> {
    match json::parse_lenient(source, options.first_line) {
        Ok(node) => {
            let (mut tree, messages) = parse_node(context, &node, options)?;
            if let Some(tree) = &mut tree {
                tree.elements.shrink_to_fit();
                // It takes as much memory as the tree, and only the check of views looks at it.
                let is_view = |e: &Element| e.property.structure.url == VIEW_DEFINITION;
                tree.source = tree.elements.iter().any(is_view).then(|| Arc::new(node));
            }
            Ok((tree, messages))
        }
        Err(e) if options.unchecked => Err(e),
        Err(e) => {
            let text = msg!("Error_parsing_JSON_", e);
            Ok((None, vec![ValidationMessage::new(Severity::Fatal, "invalid", (-1, -1), None, text)]))
        }
    }
}

/// Parses content that is already read as JSON.
pub fn parse_node<'a>(
    context: &'a Context,
    node: &Node,
    options: Options<'a>,
) -> Result<(Option<Tree>, Vec<ValidationMessage>)> {
    let unchecked = options.unchecked;
    let mut parser = Parser { context, options, tree: Tree::default(), messages: Vec::new() };
    let path = parser.options.path.clone();
    let parsed = match parser.catching(|p| p.root(node)) {
        Err(e) if parser.catches() => {
            parser.unread(node, path.as_deref().unwrap_or("$"), Severity::Fatal, &e);
            Ok(false)
        }
        parsed => parsed,
    };
    if unchecked {
        if let Some(m) = parser.messages.drain(..).find(|m| m.severity == Severity::Fatal) {
            return Err(format!("{} at line {} col {}", m.text, m.line, m.col));
        }
    }
    let parsed = parsed?;
    parser.tree.number_children();
    Ok((parsed.then_some(parser.tree), parser.messages))
}

impl Parser<'_> {
    /// Whether what cannot be read is a message at its place, and the rest is read: for content that is checked, but not for
    /// definitions, which are refused then, nor if one of these was needed.
    fn catches(&self) -> bool {
        !self.options.unchecked && self.options.typed.is_none() && !context::is_refused()
    }

    #[track_caller]
    fn catching<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        crate::formats::catching(self.catches(), || read(self))
    }

    fn unread(&mut self, at: &Node, path: &str, severity: Severity, why: &str) {
        self.log(position(at), Some(path), "exception", severity, crate::formats::unread(why));
    }

    fn log(&mut self, at: Loc, path: Option<&str>, code: &'static str, severity: Severity, text: String) {
        let location = path.map(str::to_string);
        let at = (at.line, at.col);
        crate::budget::look();
        crate::budget::push(&mut self.messages, ValidationMessage::new(severity, code, at, location, text));
    }

    fn invalid(&mut self, at: &Node, path: &str, text: String) {
        self.log(position(at), Some(path), "invalid", Severity::Error, text)
    }

    fn structure(&mut self, at: &Node, path: &str, text: String) {
        self.log(position(at), Some(path), "structure", Severity::Error, text)
    }

    /// The definition for a type of content. Java makes its snapshot here, and what goes wrong then ends the parsing.
    fn definition(&mut self, at: &Node, name: &str) -> Result<Option<Arc<StructureDefinition>>> {
        let fhir = format!("{}{name}", crate::definitions::FHIR_SD);
        let was_refused = !self.catches();
        let found = crate::context::find_readable(|| self.context.fetch_structure(&fhir, None).or_else(|| {
            // Some definitions of R3 have no type, and are for no content.
            let all = || self.context.specializations().filter(|t| t.outline.is_specialization && !t.outline.type_name.is_empty());
            let own_name = |o: &Outline| if o.kind == SdKind::Logical { o.type_tail() } else { &o.type_name } == name;
            let found = all().find(|t| own_name(&t.outline)).or_else(|| all().find(|t| t.outline.url == name));
            found.filter(|_| !name.is_empty()).and_then(|t| Some(self.context.completed(self.context.definition_of(t)?)))
        }));
        let found = found.map(StructureDefinition::for_content);
        if found.is_none() {
            context::unless_refused(was_refused, self.context)?;
            let id = "This_does_not_appear_to_be_a_FHIR_resource_unknown_name_";
            self.log(position(at), Some(name), "structure", Severity::Fatal, msg!(id, name));
        }
        match found.as_ref().map(|sd| sd.snapshot()) {
            Some(Snapshot::Unreadable(why)) => Err(why.to_string().into()),
            Some(Snapshot::Elements(_) | Snapshot::None) | None => Ok(found),
        }
    }

    fn root(&mut self, node: &Node) -> Result<bool> {
        let object = node.as_object().ok_or("not an object")?;
        let mut sd = self.options.logical.clone().filter(|sd| sd.has_type());
        let was_refused = !self.catches();
        if sd.is_none() {
            let at = position(node);
            if let Some(rd) = object.get("resourceDefinition") {
                match rd.as_str() {
                    None => {
                        let text = msg!("RESOURCEDEFINITION_PROPERTY_WRONG_TYPE", rd.type_name());
                        self.invalid(node, "$", text);
                    }
                    Some(url) => {
                        sd = self.context.fetch_structure(url, None);
                        if sd.is_none() {
                            context::unless_refused(was_refused, self.context)?;
                            let text = msg!("RESOURCEDEFINITION_PROPERTY_UNKNOWN", url);
                            self.invalid(node, "$", text);
                        }
                    }
                }
            }
            let Some(rt) = object.get("resourceType") else {
                let text = msg!("Unable_to_find_resourceType_property");
                self.log(at, Some("$"), "invalid", Severity::Fatal, text);
                return Ok(false);
            };
            let Some(name) = rt.as_str() else {
                let text = msg!("RESOURCETYPE_PROPERTY_WRONG_TYPE", rt.type_name());
                self.log(at, Some("$"), "invalid", Severity::Fatal, text);
                return Ok(false);
            };
            if sd.is_none() {
                sd = self.definition(node, name)?;
            }
        }
        let Some(sd) = sd else { return Ok(false) };
        let path = self.options.path.clone().unwrap_or_else(|| sd.type_tail().to_string());
        let name = sd.type_name.clone();
        let property = Property::started(sd.clone())?;
        let mut element = Element::new(&name, property);
        element.type_name = Some(name);
        // Java's text of a null is the word.
        let text_of = |n: &Node| if matches!(n.kind, Kind::Null) { Some("null") } else { n.primitive_text() }.map(str::to_string);
        element.rare.resource_definition = object.get("resourceDefinition").and_then(text_of);
        element.path = path.clone();
        let at = position(node);
        (element.line, element.col) = (at.line, at.col);
        let id = self.tree.add(None, element);
        self.check_object(node, Some(id), &path);
        self.children(&path, node, id, true, None)?;
        Ok(true)
    }

    fn check_object(&mut self, node: &Node, element: Option<Id>, path: &str) {
        self.check_comments(node, element, path);
        if node.as_object().is_some_and(|o| o.props.is_empty()) {
            self.invalid(node, path, msg!("Object_must_have_some_content"));
        }
    }

    fn check_comments(&mut self, node: &Node, element: Option<Id>, path: &str) {
        for comment in &node.comments {
            if !self.options.allow_comments {
                let text = msg!("JSON_COMMENTS_NOT_ALLOWED");
                self.log(comment.start, Some(path), "invalid", Severity::Error, text);
            } else if let Some(id) = element {
                self.tree[id].rare.comments.push(comment.content.clone());
            }
        }
    }

    fn check_extra_comma(&mut self, extra: bool, end: Loc, path: &str, kind: &str) {
        if extra {
            let text = msg!("JSON_COMMA_EXTRA", kind);
            self.log(end, Some(path), "invalid", Severity::Error, text);
        }
    }

    /// Parses an object's properties. Java works out what they can be once for all items of an
    /// array, even if the items have different types, so `known` holds what an earlier item had.
    fn children(
        &mut self,
        path: &str,
        node: &Node,
        element: Id,
        has_type: bool,
        known: Option<Arc<Properties>>,
    ) -> Result<Option<Arc<Properties>>> {
        let Kind::Object(object) = &node.kind else { return Ok(None) };
        let is_logical = self.tree[element].property.is_logical();
        let properties = match known {
            Some(properties) => properties,
            None => match self.catching(|p| p.tree.properties(p.context, element, None)) {
                Err(e) if self.catches() && self.tree[element].parent.is_some() => {
                    self.unread(node, path, Severity::Error, &e);
                    self.tree.leave_unread(element);
                    return Ok(None);
                }
                found => found?,
            },
        };
        for p in &object.props {
            if p.unquoted_name {
                self.invalid(&p.value, path, msg!("JSON_PROPERTY_NO_QUOTES", &p.name));
            }
            if p.no_comma {
                self.invalid(&p.value, path, msg!("JSON_COMMA_MISSING"));
            }
        }
        let props = Props::new(object);
        for property in properties.iter() {
            let before = self.tree[element].children.len();
            match self.catching(|p| p.child(path, &props, element, property)) {
                Err(e) if self.catches() => {
                    let name = property.name();
                    // For a choice, all names that it can have.
                    let names: Vec<String> = match name.strip_suffix("[x]") {
                        Some(stem) => property.definition.types.iter().map(|t| format!("{stem}{}", crate::fhirpath::text::capitalize(t.code.rsplit('/').next().unwrap_or_default()))).collect(),
                        None => vec![name.to_string()],
                    };
                    let there = |p: &json::Property| names.iter().any(|n| *n == p.name.strip_prefix('_').unwrap_or(&p.name));
                    let there: Vec<usize> = (0..object.props.len()).filter(|i| there(&object.props[*i])).collect();
                    there.iter().for_each(|i| props.used[*i].set(true));
                    let at = there.first().map_or(node, |i| &object.props[*i].value);
                    self.unread(at, &format!("{path}.{name}"), Severity::Error, &e);
                    // Nothing more is unread if the content does not have it.
                    if there.is_empty() {
                        continue;
                    }
                    let stated = there.first().map_or(name, |i| object.props[*i].name.trim_start_matches('_'));
                    let (Loc { line, col }, fpath) = (position(at), format!("{}.{name}", self.tree[element].path));
                    self.tree.leave_child_unread(element, before, || Element::new(stated, property.clone()).at(line, col, fpath));
                }
                done => done?,
            }
        }
        if self.options.typed.is_some_and(|r| r <= Release::R2B) && object.get("id").is_some() && !properties.iter().any(|p| p.name() == "id") {
            // The definitions of these releases do not give the simple types that are kinds of others an id, but their models do.
            let text = self.context.fetch_type("string").and_then(Property::root).map(|r| r.children(self.context, "string", None)).transpose()?;
            if let Some(id) = text.iter().flat_map(|t| t.iter()).find(|p| p.name() == "id") {
                self.child(path, &props, element, id)?;
            }
        }
        for (i, p) in object.props.iter().enumerate() {
            if self.options.unchecked
                || props.used[i].get()
                // JAVA-BUG(resource-type-twice): a second `resourceType` is passed over. Right would be to report it.
                || (has_type && matches!(p.name.as_str(), "resourceType" | "resourceDefinition"))
            {
                continue;
            }
            if let Some(sd) =
                is_logical.then(|| self.context.fetch_by_json_name(&p.name)).flatten()
            {
                let property = Property::root(sd).ok_or("no snapshot")?;
                self.child(path, &props, element, &Arc::new(property))?;
                continue;
            }
            let old = self.context.version.starts_with("1.");
            if p.name == "fhir_comments" && old {
                self.old_comments(&p.value, path, element);
            } else if props.duplicate(&p.name) {
                self.invalid(&p.value, path, msg!("DUPLICATE_JSON_PROPERTY_KEY", &p.name));
            } else {
                self.structure(&p.value, path, msg!("Unrecognised_property_", &p.name));
            }
        }
        self.check_extra_comma(object.extra_comma, node.end, path, "Object");
        Ok(Some(properties))
    }

    fn old_comments(&mut self, value: &Node, path: &str, element: Id) {
        let Some(items) = value.as_array() else {
            return self.structure(value, path, msg!("ILLEGAL_COMMENT_TYPE", value.type_name()));
        };
        for c in items {
            match c.as_str() {
                Some(s) => self.tree[element].rare.comments.push(s.into()),
                None => self.structure(value, path, msg!("ILLEGAL_COMMENT_TYPE", c.type_name())),
            }
        }
    }

    fn child(
        &mut self,
        path: &str,
        props: &Props,
        parent: Id,
        property: &Arc<Property>,
    ) -> Result<()> {
        let name = property.name();
        let is_choice = property.is_choice() || property.definition.path.ends_with("data[x]");
        if is_choice && property.definition.primitive_choice {
            let Some(p) = props.take(name) else { return Ok(()) };
            let summary = property.type_summary();
            match simple_type(&p.value) {
                None => {
                    let found = p.value.type_name();
                    let text = msg!("UNRECOGNISED_PROPERTY_TYPE", found, name, summary);
                    self.structure(&p.value, path, text);
                }
                Some(t) if property.has_type(t) => {
                    let fork = props.take(&format!("_{name}"));
                    let property = Arc::new(property.with_type(t));
                    self.primitive(Some(p), fork, parent, &property, path, name)?;
                }
                Some(t) => {
                    let found = p.value.type_name();
                    let text = msg!("UNRECOGNISED_PROPERTY_TYPE_WRONG", found, name, t, summary);
                    self.structure(&p.value, path, text);
                }
            }
        } else if is_choice {
            let base = name.strip_suffix("[x]").unwrap_or(name);
            if let Some(release) = self.options.typed {
                let found = props.object.props.iter().map(|p| p.name.strip_prefix('_').unwrap_or(&p.name));
                let ranked = found.filter_map(|n| Some((choices::rank(n.strip_prefix(base)?, release), n)));
                if let Some((_, typed)) = ranked.filter(|(rank, _)| *rank < usize::MAX).min() {
                    let kind = property.type_name(self.context, typed)?.unwrap_or_default();
                    let property = &property.in_typed_model(self.context, typed, release);
                    if self.is_primitive_type(&kind) {
                        let (main, fork) = (props.take(typed), props.take(&format!("_{typed}")));
                        self.primitive(main, fork, parent, property, path, typed)?;
                    } else if let Some(p) = props.take(typed) {
                        self.complex(path, p, parent, property, typed)?;
                    }
                }
                return Ok(());
            }
            for t in &property.definition.types {
                // What Java writes for a type without a code.
                let code = if t.code.is_empty() { "null" } else { &t.code };
                let mut chars = code.chars();
                let first = chars.next().map(|c| c.to_ascii_uppercase());
                let typed: String =
                    base.chars().chain(first).chain(chars).collect();
                if self.is_primitive_type(&t.code) {
                    let (main, fork) = (props.take(&typed), props.take(&format!("_{typed}")));
                    if main.is_some() || fork.is_some() {
                        self.primitive(main, fork, parent, property, path, &typed)?;
                        break;
                    }
                } else if let Some(p) = props.take(&typed) {
                    self.complex(path, p, parent, property, &typed)?;
                    break;
                }
            }
        } else if self.is_primitive(property)? {
            let (main, fork) = (props.take(name), props.take(&format!("_{name}")));
            self.primitive(main, fork, parent, property, path, name)?;
        } else if let Some(p) = props.take(name) {
            self.complex(path, p, parent, property, name)?;
        }
        Ok(())
    }

    fn is_primitive(&self, property: &Property) -> Result<bool> {
        let name = property.type_name(self.context, "")?;
        Ok(name.is_some_and(|t| self.is_primitive_type(&t)))
    }

    /// The typed parsers only know the types of FHIR itself, and no others that are loaded.
    fn is_primitive_type(&self, name: &str) -> bool {
        match self.options.typed {
            Some(_) => Context::has_primitive(name),
            None => self.context.is_primitive(name),
        }
    }

    fn complex(
        &mut self,
        path: &str,
        p: &json::Property,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
    ) -> Result<()> {
        let npath = format!("{path}.{}", property.name());
        let fpath = format!("{}.{}", self.tree[parent].path, property.name());
        if property.definition.json_key.is_some() {
            return self.keyed(path, p, parent, property, name);
        }
        match &p.value.kind {
            Kind::Array(array) if property.is_list() => {
                self.check_extra_comma(array.extra_comma, p.value.end, &npath, "Array");
                if array.items.is_empty() && !property.definition.can_be_empty {
                    self.invalid(&p.value, &npath, msg!("ARRAY_CANNOT_BE_EMPTY"));
                }
                let mut known = None;
                for (i, item) in array.items.iter().enumerate() {
                    let (npath, fpath) = (format!("{npath}[{i}]"), format!("{fpath}[{i}]"));
                    let comments = (i == 0).then_some((&p.value, path));
                    known =
                        self.instance(&npath, &fpath, parent, property, name, item, comments, known)?;
                }
                Ok(())
            }
            _ => {
                if property.is_json_list() {
                    let id = "This_property_must_be_an_Array_not_";
                    self.invalid(&p.value, &npath, msg!(id, describe(&p.value), name, path));
                }
                self.instance(&npath, &fpath, parent, property, name, &p.value, None, None)?;
                Ok(())
            }
        }
    }

    /// An object whose property names are the values of one child element.
    fn keyed(
        &mut self,
        path: &str,
        p: &json::Property,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
    ) -> Result<()> {
        let npath = format!("{path}.{}", property.name());
        let parts = property.children(self.context, &self.tree[parent].name, None)?;
        let names: Vec<&str> = parts.iter().map(|p| p.name()).collect();
        let names = names.join(", ");
        let [key, value] = &parts[..] else {
            let text = msg!("OBJECT_CANNOT_BE_KEYED_ARRAY_CHILD_COUNT", names);
            self.invalid(&p.value, &npath, text);
            return Ok(());
        };
        let problem = if Some(key.name()) != property.definition.json_key.as_deref() {
            Some(msg!("OBJECT_CANNOT_BE_KEYED_ARRAY_PROP_NAME", names))
        } else if !self.is_primitive(key)? {
            Some(msg!("OBJECT_CANNOT_BE_KEYED_ARRAY_PROP_TYPE", names, key.type_summary()))
        } else if value.is_list() {
            Some(msg!("OBJECT_CANNOT_BE_KEYED_ARRAY_NO_LIST", value.name()))
        } else if value.is_choice() && value.name().ends_with("[x]") {
            Some(msg!("OBJECT_CANNOT_BE_KEYED_ARRAY_NO_CHOICE", value.name()))
        } else if p.value.as_object().is_none() {
            Some(msg!("This_property_must_be_an_object_not_", describe(&p.value)))
        } else {
            None
        };
        if let Some(text) = problem {
            self.invalid(&p.value, &npath, text);
            return Ok(());
        }
        let Kind::Object(object) = &p.value.kind else { return Ok(()) };
        self.check_extra_comma(object.extra_comma, p.value.end, &npath, "Object");
        for (i, entry) in object.props.iter().enumerate() {
            if object.props[..i].iter().any(|e| e.name == entry.name) {
                let text = msg!("DUPLICATE_JSON_PROPERTY_KEY", &entry.name);
                self.invalid(&p.value, &npath, text);
            }
            let at = position(&entry.value);
            let base = format!("{}.{}", self.tree[parent].path, property.name());
            let (npath_i, fpath_i) = (format!("{npath}[{i}]"), format!("{base}[{i}]"));
            let mut element = Element::new(name, property.clone());
            (element.line, element.col, element.path) = (at.line, at.col, base);
            let id = self.tree.add(Some(parent), element);
            let mut element = Element::new(key.name(), key.clone());
            (element.line, element.col) = (at.line, at.col);
            element.path = format!("{fpath_i}.{}", key.name());
            element.value = Some(entry.name.clone());
            self.check_comments(&entry.value, Some(id), &fpath_i);
            self.tree.add(Some(id), element);

            let mut value = value.clone();
            if value.definition.primitive_choice {
                let summary = value.type_summary();
                let found = entry.value.type_name();
                let name = value.name().to_string();
                let Some(t) = simple_type(&entry.value) else {
                    let text = msg!("UNRECOGNISED_PROPERTY_TYPE", found, name, summary);
                    self.structure(&entry.value, path, text);
                    continue;
                };
                if value.has_type(t) {
                    value = Arc::new(value.with_type(t));
                } else if value.definition.types.len() == 1 && value.is_consistent_with(t) {
                    let code = value.single_type().unwrap_or_default().to_string();
                    value = Arc::new(value.with_type(&code));
                } else {
                    let text = msg!("UNRECOGNISED_PROPERTY_TYPE_WRONG", found, name, t, summary);
                    self.structure(&entry.value, path, text);
                    continue;
                }
            }
            let vname = value.name().to_string();
            let (npath_v, fpath_v) = (format!("{npath_i}.{vname}"), format!("{fpath_i}.{vname}"));
            if self.is_primitive(&value)? {
                let main = Some(&entry.value);
                self.primitive_instance(id, &value, &vname, &npath_v, &fpath_v, main, None)?;
            } else if matches!(entry.value.kind, Kind::Object(_) | Kind::Null) {
                self.instance(&npath_v, &fpath_v, id, &value, &vname, &entry.value, None, None)?;
            } else {
                let id = "This_property_must_be_an_object_not_";
                self.invalid(&p.value, &npath, msg!(id, describe(&entry.value)));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn instance(
        &mut self,
        npath: &str,
        fpath: &str,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
        node: &Node,
        comments: Option<(&Node, &str)>,
        known: Option<Arc<Properties>>,
    ) -> Result<Option<Arc<Properties>>> {
        let specified = match property.definition.has_type_specifier {
            true => Some(self.specified_type(npath, parent, property, node)?),
            false => None,
        };
        let property = specified.as_ref().unwrap_or(property);
        let is_null = property.definition.nullable && node.kind == Kind::Null;
        if !is_null && node.as_object().is_none() {
            let wanted = if property.is_list() { "an Array" } else { "an Object" };
            let text = msg!("This_property_must_be__not_", wanted, describe(node), name, npath);
            self.invalid(node, npath, text);
            return Ok(None);
        }
        let at = position(node);
        let mut element = Element::new(name, property.clone());
        (element.line, element.col) = (at.line, at.col);
        element.path = fpath.into();
        element.is_null = is_null;
        let id = self.tree.add(Some(parent), element);
        if let Some((node, path)) = comments {
            self.check_comments(node, Some(id), path);
        }
        if is_null {
            self.check_comments(node, Some(id), fpath);
            return Ok(None);
        }
        self.check_object(node, Some(id), npath);
        let is_resource = if self.options.typed.is_some() { property.holds_resource() } else { property.is_resource(self.context) };
        if is_resource {
            self.resource(npath, node, id)?;
            return Ok(None);
        }
        self.children(npath, node, id, false, known)
    }

    /// Chooses the type of an element from conditions on the element that holds it.
    fn specified_type(
        &mut self,
        npath: &str,
        parent: Id,
        property: &Arc<Property>,
        node: &Node,
    ) -> Result<Arc<Property>> {
        let condition = self.options.condition.ok_or_else(|| {
            // Own text: the validator always supplies it.
            format!("type specifiers need FHIRPath, which was not supplied ({npath})")
        })?;
        let was_refused = !self.catches();
        for (test, name) in property.type_specifiers() {
            // JAVA-BUG(condition-of-a-type-specifier): the condition is evaluated without the services of the validator,
            // so constants, `resolve()` and `conformsTo()` fail, which ends the validation. Right would be to give it
            // those services.
            if !condition(&self.tree, parent, &test)? {
                continue;
            }
            // One without a type decides nothing, and no other is asked.
            let Some(name) = name else { break };
            let Some(sd) = self.context.fetch_structure(&name, None) else {
                context::unless_refused(was_refused, self.context)?;
                self.invalid(node, npath, msg!("TYPE_SPECIFIER_ILLEGAL_TYPE", name, test));
                return Ok(property.clone());
            };
            if sd.is_abstract {
                self.invalid(node, npath, msg!("TYPE_SPECIFIER_ABSTRACT_TYPE", name, test));
            }
            return Ok(Arc::new(property.retyped(sd)));
        }
        let name = property.single_type().filter(|n| !n.is_empty());
        match name.and_then(|n| self.context.fetch_type(n)) {
            None => {
                context::unless_refused(was_refused, self.context)?;
                self.invalid(node, npath, msg!("TYPE_SPECIFIER_NM_ILLEGAL_TYPE", name))
            }
            Some(sd) if sd.is_abstract => {
                self.invalid(node, npath, msg!("TYPE_SPECIFIER_NM_ABSTRACT_TYPE", name));
            }
            _ => {}
        }
        Ok(property.clone())
    }

    /// Reads narrative. If it cannot be parsed, only the source is kept.
    fn narrative(&mut self, node: &Node, npath: &str, element: Id, source: &str) {
        self.tree[element].rare.xhtml_source = Some(source.into());
        let (narrative, texts) = xhtml::with_messages(xhtml::parse(source, None, true));
        self.tree[element].xhtml = narrative;
        for text in texts {
            self.invalid(node, npath, text);
        }
    }

    fn primitive(
        &mut self,
        main: Option<&json::Property>,
        fork: Option<&json::Property>,
        parent: Id,
        property: &Arc<Property>,
        path: &str,
        name: &str,
    ) -> Result<()> {
        if main.is_none() && fork.is_none() {
            return Ok(());
        }
        let npath = format!("{path}.{}", property.name());
        let fpath = format!("{}.{}", self.tree[parent].path, property.name());
        if let Some(m) = main.filter(|m| m.unquoted_value && m.value.as_str().is_some()) {
            let text = msg!("JSON_PROPERTY_VALUE_NO_QUOTES", &m.name, m.value.as_str());
            self.invalid(&m.value, path, text);
        }
        let (main, fork) = (main.map(|p| &p.value), fork.map(|p| &p.value));
        let is_single = self.options.typed.is_some_and(|r| property.is_single_in_model(r));
        if !property.is_json_list() || is_single {
            return self.primitive_instance(parent, property, name, &npath, &fpath, main, fork);
        }
        let mut arrays = [None, None];
        let ids = [
            "This_property_must_be_an_Array_not_",
            "This_base_property_must_be_an_Array_not_",
        ];
        let mut ok = true;
        for (i, node) in [main, fork].into_iter().enumerate() {
            match node.map(|n| (n, &n.kind)) {
                Some((n, Kind::Array(a))) => arrays[i] = Some((n, a)),
                Some((n, _)) => {
                    // Java describes the main value in both messages, and fails without one.
                    if main.is_none() && !self.catches() {
                        let call = "org.hl7.fhir.utilities.json.model.JsonProperty.getValue()";
                        return Err(format!("Cannot invoke \"{call}\" because \"main\" is null"));
                    }
                    let found = describe(main.unwrap_or(n));
                    self.invalid(n, &npath, msg!(ids[i], found, name, path));
                    ok = false;
                }
                None => {}
            }
        }
        if !ok {
            return Ok(());
        }
        for (n, a) in arrays.into_iter().flatten() {
            self.check_extra_comma(a.extra_comma, n.end, &npath, "Array");
        }
        let empty = arrays.into_iter().flatten().find(|(_, a)| a.items.is_empty());
        if let Some((n, _)) = empty.filter(|_| !property.definition.can_be_empty) {
            self.invalid(n, &npath, msg!("ARRAY_CANNOT_BE_EMPTY"));
        }
        let count = |i: usize| arrays[i].map_or(0, |(_, a)| a.items.len());
        let item = |i: usize, at: usize| {
            arrays[i].and_then(|(_, a)| a.items.get(at)).filter(|n| n.kind != Kind::Null)
        };
        for i in 0..count(0).max(count(1)) {
            let (m, f) = (item(0, i), item(1, i));
            let unquoted = arrays[0].is_some_and(|(_, a)| a.unquoted.get(i) == Some(&true));
            match m {
                Some(m) if unquoted && m.as_str().is_some() => {
                    let text = msg!("JSON_PROPERTY_VALUE_NO_QUOTES", "item", m.as_str());
                    self.invalid(m, &format!("{path}.{name}[{i}]"), text);
                }
                // An entry without a value, which only the reader for definitions of R6 leaves there.
                None if f.is_none() && self.options.typed == Some(Release::R6) => {
                    let mut element = Element::new(name, property.clone());
                    element.path = fpath.as_str().into();
                    self.tree.add(Some(parent), element);
                }
                None if f.is_none() => {
                    let at = arrays[(count(0) < count(1)) as usize].expect("has items").0;
                    let text = msg!("JSON_PROPERTY_INVALID_ARRAY", i);
                    self.invalid(at, &format!("{path}.{name}"), text);
                }
                _ => self.primitive_instance(parent, property, name, &npath, &fpath, m, f)?,
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn primitive_instance(
        &mut self,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
        npath: &str,
        fpath: &str,
        main: Option<&Node>,
        fork: Option<&Node>,
    ) -> Result<()> {
        if let Some(m) = main.filter(|m| m.primitive_text().is_none()) {
            let id = "This_property_must_be_an_simple_value_not_";
            self.invalid(m, npath, msg!(id, describe(m), name, npath));
            return Ok(());
        }
        if let Some(f) = fork.filter(|f| f.as_object().is_none()) {
            let id = "This_property_must_be_an_object_not_";
            self.invalid(f, npath, msg!(id, describe(f), name, npath));
            return Ok(());
        }
        let Some(node) = main.or(fork) else { return Err("TO handle".into()) };
        let at = position(node);
        let mut element = Element::new(name, property.clone());
        (element.line, element.col) = (at.line, at.col);
        element.path = fpath.into();
        let type_name = property.type_name(self.context, name)?.unwrap_or_default();
        let text = main.and_then(Node::primitive_text);
        let narrative = text.filter(|_| type_name == "xhtml" && !property.is_choice());
        if narrative.is_none() {
            let source = &property.definition.source;
            let has_prefix = crate::tree::has_extension(source, crate::definitions::ext::IMPLIED_PREFIX[0]);
            // Without a value, Java puts "null" in front.
            let prefix = property.definition.implied_prefix.as_deref().unwrap_or(if has_prefix { "null" } else { "" });
            element.value = text.map(|v| format!("{prefix}{v}"));
        }
        let id = self.tree.add(Some(parent), element);
        for n in [main, fork].into_iter().flatten() {
            self.check_comments(n, Some(id), npath);
        }
        if let Some(m) = main {
            if let Some(source) = narrative {
                self.narrative(m, npath, id, source);
            }
            let problem = match type_name.as_str() {
                "boolean" if !matches!(m.kind, Kind::Boolean(_)) => "boolean",
                "boolean" => "",
                "integer" | "unsignedInt" | "positiveInt" | "decimal" => {
                    if matches!(m.kind, Kind::Number(_)) { "" } else { "number" }
                }
                _ if m.as_str().is_none() => "string",
                _ => "",
            };
            if !problem.is_empty() {
                let id = format!("Error_parsing_JSON_the_primitive_value_must_be_a_{problem}");
                self.invalid(m, npath, msg!(&id));
            }
        }
        if let Some(f) = fork {
            self.check_object(f, Some(id), npath);
            self.children(npath, f, id, false, None)?;
        }
        Ok(())
    }

    fn resource(&mut self, npath: &str, node: &Node, element: Id) -> Result<()> {
        let at = position(node);
        let fatal = |parser: &mut Self, text| {
            parser.log(at, Some(npath), "invalid", Severity::Fatal, text)
        };
        let was_refused = !self.catches();
        match node.get("resourceType").map(|rt| (rt, rt.as_str())) {
            None => fatal(self, msg!("Unable_to_find_resourceType_property")),
            Some((rt, None)) => {
                fatal(self, msg!("RESOURCETYPE_PROPERTY_WRONG_TYPE", rt.type_name()))
            }
            Some((_, Some(name))) => match self.context.fetch_structure(name, None) {
                None => {
                    context::unless_refused(was_refused, self.context)?;
                    let id = "Contained_resource_does_not_appear_to_be_a_FHIR_resource_unknown_name_";
                    fatal(self, msg!(id, name));
                }
                Some(sd) => {
                    let holder = self.tree[element].property.clone();
                    let special = Special::from_property(&holder).ok_or_else(|| {
                        let id = &holder.definition.id;
                        format!("Unknown resource containing a native resource: {id}")
                    })?;
                    let property = Property::root(sd).ok_or("Index 0 out of bounds for length 0")?;
                    let e = &mut self.tree[element];
                    e.property = Arc::new(property);
                    e.special = Some(special);
                    e.holder = Some(holder);
                    e.type_name = Some(name.into());
                    self.children(npath, node, element, true, None)?;
                }
            },
        }
        // Java reports this both here and when parsing the children.
        let extra = node.as_object().is_some_and(|o| o.extra_comma);
        self.check_extra_comma(extra, node.end, npath, "Object");
        Ok(())
    }
}
