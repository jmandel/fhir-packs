//! Turtle, as in Java's `TurtleParserBase`. Java reads the representation that R4 defines, whatever
//! the version, and gives the elements no paths.

mod syntax;

use super::{Fragment, Options, Parsed, NO_PATH};
use crate::context::Context;
use crate::element::{NO_ELEMENTS, Element, Format, Id, Property, Special, Tree};
use crate::fhirpath::text::capitalize;
use crate::message::{Severity, ValidationMessage};
use crate::msg;
use crate::parse_xml::find_definition;
use std::sync::Arc;
use syntax::{Document, Node, Object, Position};

const BASE: &str = "http://hl7.org/fhir/";
/// What Java takes for `rdf:type`.
const TYPE: &str = "http://www.w3.org/2000/01/rdf-schema#type";

type Result<T> = std::result::Result<T, String>;

struct Parser<'a> {
    context: &'a Context,
    options: &'a Options<'a>,
    document: &'a Document,
    tree: Tree,
    messages: Vec<ValidationMessage>,
}

/// Reads content. Java gives nothing at all, not even a message, if the syntax is wrong.
pub fn parse(context: &Context, source: &str, options: &Options) -> Result<Parsed> {
    let supported = ["4.0", "5.0", "6.0"].iter().any(|v| context.version.starts_with(v));
    if !supported {
        return Err("Turtle parsing for versions under R4 is not supported in this module. Use the appropriate module. (DSTU3, etc)".into());
    }
    let document = match syntax::parse(&source.replace('\u{feff}', "")) {
        Ok(d) => d,
        Err(e) if options.unchecked => return Err(e),
        Err(_) => return Ok(Parsed::default()),
    };
    let tree = Tree { format: Format::Turtle, ..Tree::default() };
    let mut parser = Parser { context, options, document: &document, tree, messages: Vec::new() };
    let parsed = parser.root()?;
    if let Some(m) = parser.messages.iter().find(|m| options.unchecked && m.severity == Severity::Fatal) {
        return Err(format!("{} at line {} col {}", m.text, m.line, m.col));
    }
    parser.tree.number_children();
    let mut fragment = Fragment::focus("ttl", source.as_bytes());
    fragment.tree = parsed.then_some(parser.tree);
    if !options.unchecked {
        fragment.messages = parser.messages;
    }
    Ok(Parsed::one(fragment))
}

/// Last part of a name such as `Patient.birthDate`.
fn tail(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// The name a property has in the R4 representation.
fn formal_name(property: &Property) -> &str {
    let definition = &property.definition;
    definition.base_path.as_deref().unwrap_or(&definition.path)
}

impl Parser<'_> {
    fn log(&mut self, at: Position, path: &str, code: &'static str, severity: Severity, text: String) {
        crate::budget::look();
        self.messages.push(ValidationMessage::new(severity, code, at, Some(path.into()), text));
    }

    fn root(&mut self) -> Result<bool> {
        let (role, wanted) = (format!("{BASE}nodeRole"), format!("{BASE}treeRoot"));
        let is_root = |n: &Node| n.get(&role).is_some_and(|o| o.has_value(&wanted));
        let Some((_, node)) = self.document.subjects.iter().find(|(_, n)| is_root(n)) else {
            let text = format!("Error parsing Turtle: unable to find any node maked as the entry point (where {role} = {wanted})");
            self.log((-1, -1), "(document)", "invalid", Severity::Fatal, text);
            return Ok(false);
        };
        let Some((name, sd)) = self.type_of(node, node.at, "(document)")? else { return Ok(false) };
        let property = Property::root(sd.clone())
            .ok_or(NO_ELEMENTS)?;
        let mut element = Element::new(&name, property).at(node.at.0, node.at.1, NO_PATH);
        element.type_name = Some(name.clone());
        let id = self.tree.add(None, element);
        self.children(&format!("/{name}"), node, id, false)?;
        Ok(true)
    }

    /// The type a node states, or a message about why it cannot be used.
    fn type_of(
        &mut self,
        node: &Node,
        at: Position,
        path: &str,
    ) -> Result<Option<(String, Arc<crate::definitions::StructureDefinition>)>> {
        let invalid = |p: &mut Self, text| p.log(at, path, "invalid", Severity::Fatal, text);
        let mut stated = node.get(TYPE);
        if stated.is_none() {
            invalid(self, msg!("Unknown_resource_type_missing_rdfstype"));
            return Ok(None);
        }
        if let Some(Object::List(list)) = stated {
            let fhir = |o: &&Object| matches!(o, Object::Url(u, _) if u.starts_with(BASE));
            stated = list.iter().find(fhir).or(stated);
        }
        let Some(Object::Url(url, _)) = stated else {
            invalid(self, msg!("Unexpected_datatype_for_rdfstype"));
            return Ok(None);
        };
        let (ns, name) = url.rsplit_once('/').ok_or_else(|| format!("begin 0, end -1, length {}", url.encode_utf16().count()))?;
        match find_definition(self.context, self.options.logical.as_ref(), ns, name) {
            Ok(sd) => Ok(Some((name.to_string(), sd))),
            Err(text) => {
                self.log(at, name, "structure", Severity::Fatal, text);
                Ok(None)
            }
        }
    }

    fn children(&mut self, path: &str, node: &Node, element: Id, is_primitive: bool) -> Result<()> {
        let parent = &self.tree[element];
        let properties = parent.property.children(self.context, &parent.name, None)?;
        let mut processed = Vec::new();
        if is_primitive {
            processed.push(format!("{BASE}value"));
        }
        for property in properties.iter() {
            let formal = formal_name(property);
            if !property.is_choice() {
                processed.push(formal.to_string());
                self.child(path, node, element, property, formal)?;
                continue;
            }
            if !formal.ends_with("[x]") {
                return Err(msg!("Attempt_to_replace_element_name_for_a_nonchoice_type"));
            }
            let start = &formal[..formal.rfind('.').map_or(0, |i| i + 1)];
            let base = property.name().strip_suffix("[x]").unwrap_or(property.name());
            for t in &property.definition.types {
                let name = format!("{start}{base}{}", capitalize(&t.raw_code));
                processed.push(name.clone());
                self.child(path, node, element, property, &name)?;
            }
        }
        if self.options.unchecked {
            return Ok(());
        }
        // Java forgets that the names it processed have no base, so it reports everything.
        for predicate in node.predicates() {
            if !processed.iter().any(|p| p == predicate) {
                let at = node.get(predicate).map_or((0, 0), Object::position);
                let text = msg!("Unrecognised_predicate_", predicate);
                self.log(at, path, "structure", Severity::Error, text);
            }
        }
        Ok(())
    }

    fn child(&mut self, path: &str, node: &Node, parent: Id, property: &Arc<Property>, name: &str) -> Result<()> {
        let Some(object) = node.get(&format!("{BASE}{name}")) else { return Ok(()) };
        let path = format!("{path}/{}", property.name());
        match object {
            Object::List(list) if property.is_list() => {
                list.iter().try_for_each(|o| self.instance(&path, node, parent, property, name, o))
            }
            _ => self.instance(&path, node, parent, property, name, object),
        }
    }

    fn instance(
        &mut self,
        path: &str,
        node: &Node,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
        object: &Object,
    ) -> Result<()> {
        if property.is_resource(self.context) {
            return self.resource(path, node, parent, property, name, object);
        }
        let not = || format!("a {}", object.class_name());
        let Object::Node(child) = object else {
            let text = msg!("This_property_must_be_a_URI_or_bnode_not_", not());
            self.log(node.at, path, "invalid", Severity::Error, text);
            return Ok(());
        };
        let name = tail(name);
        let element = Element::new(name, property.clone()).at(child.at.0, child.at.1, NO_PATH);
        let id = self.tree.add(Some(parent), element);
        let type_name = property.type_name(self.context, name)?.unwrap_or_default();
        let is_primitive = self.context.is_primitive(&type_name);
        self.children(path, child, id, is_primitive)?;
        match child.get(&format!("{BASE}value")).filter(|_| is_primitive) {
            Some(Object::Literal(..)) if type_name == "xhtml" => {
                return Err("Don't use setValue() for xhtml".into());
            }
            Some(Object::Literal(value, _)) => self.tree[id].value = Some(value.clone()),
            Some(_) => {
                let text = msg!("This_property_must_be_a_Literal_not_", not());
                self.log(node.at, path, "invalid", Severity::Error, text);
            }
            None => {}
        }
        Ok(())
    }

    fn resource(
        &mut self,
        path: &str,
        holder: &Node,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
        object: &Object,
    ) -> Result<()> {
        let node = match object {
            Object::Node(n) => n,
            Object::Url(url, at) => match self.document.subject(url) {
                Some(n) => n,
                None => {
                    let text = msg!("reference_to__cannot_be_resolved", url);
                    self.log(*at, path, "invalid", Severity::Fatal, text);
                    return Ok(());
                }
            },
            _ => return Err(msg!("Wrong_type_for_resource")),
        };
        let Some((type_name, sd)) = self.type_of(node, holder.at, path)? else { return Ok(()) };
        let mut element = Element::new(tail(name), property.clone()).at(holder.at.0, holder.at.1, NO_PATH);
        let special = Special::from_property(property).ok_or_else(|| {
            format!("Unknown resource containing a native resource: {}", property.definition.id)
        })?;
        element.property = Arc::new(Property::root(sd).ok_or("no snapshot")?);
        element.special = Some(special);
        element.holder = Some(property.clone());
        element.type_name = Some(type_name);
        let id = self.tree.add(Some(parent), element);
        self.children(path, node, id, false)
    }
}
