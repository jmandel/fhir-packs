//! Turtle, as in Java's `TurtleParserBase`. Java reads the representation that R4 defines, whatever
//! the version, and gives the elements no paths.

mod syntax;

use super::{Fragment, Options, Parsed, NO_PATH};
use crate::context::{self, Context};
use crate::element::{Element, Format, Id, Property, Special, Tree};
use crate::fhirpath::text::capitalize;
use crate::message::{Severity, ValidationMessage};
use crate::msg;
use crate::parse_xml::find_definition;
use crate::xhtml;
use std::sync::Arc;
use syntax::{Document, Node, Object, Position, MAX_DEPTH};

const BASE: &str = "http://hl7.org/fhir/";
/// What Java takes for `rdf:type`.
const TYPE: &str = "http://www.w3.org/2000/01/rdf-schema#type";
/// How many elements may come from resources that are given by their names. Each place that has the name gets a copy, so 20 resources
/// that each name the next one twice stand for a million.
const MOST_COPIED: usize = 200_000;

type Result<T> = std::result::Result<T, String>;

struct Parser<'a> {
    context: &'a Context,
    options: &'a Options<'a>,
    document: &'a Document,
    tree: Tree,
    messages: Vec<ValidationMessage>,
    root_at: Position,
    /// The nodes from the root to the one that is read now.
    reading: Vec<&'a Node>,
    /// How many of those were given by their names, and the elements below such ones so far.
    named: usize,
    copied: usize,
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
        // JAVA-BUG(turtle-that-cannot-be-read): the message about the syntax goes into a fragment that is then not
        // returned, so the content counts as valid. Right would be to give the message.
        Err(_) => return Ok(Parsed::default()),
    };
    let tree = Tree { format: Format::Turtle, ..Tree::default() };
    let mut parser =
        Parser { context, options, document: &document, tree, messages: Vec::new(), root_at: (-1, -1), reading: Vec::new(), named: 0, copied: 0 };
    let parsed = match parser.catching(|p| p.root()) {
        Err(e) if parser.catches() => {
            let (at, text) = (parser.root_at, super::unread(&e));
            parser.log(at, "(document)", "exception", Severity::Fatal, text);
            false
        }
        parsed => parsed?,
    };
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

impl<'a> Parser<'a> {
    /// Whether what cannot be read is a message at its place, and the rest is read.
    fn catches(&self) -> bool {
        !self.options.unchecked && !context::is_refused()
    }

    #[track_caller]
    fn catching<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        crate::formats::catching(self.catches(), || read(self))
    }

    fn log(&mut self, at: Position, path: &str, code: &'static str, severity: Severity, text: String) {
        crate::budget::look();
        crate::budget::push(&mut self.messages, ValidationMessage::new(severity, code, at, Some(path.into()), text));
    }

    fn root(&mut self) -> Result<bool> {
        let (role, wanted) = (format!("{BASE}nodeRole"), format!("{BASE}treeRoot"));
        let is_root = |n: &Node| n.get(&role).is_some_and(|o| o.has_value(&wanted));
        let Some((_, node)) = self.document.subjects.iter().find(|(_, n)| is_root(n)) else {
            let text = format!("Error parsing Turtle: unable to find any node maked as the entry point (where {role} = {wanted})");
            self.log((-1, -1), "(document)", "invalid", Severity::Fatal, text);
            return Ok(false);
        };
        self.root_at = node.at;
        let Some((name, sd)) = self.type_of(node, node.at, "(document)")? else { return Ok(false) };
        let property = Property::started(sd.clone())?;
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
        let was_refused = !self.catches();
        match find_definition(self.context, self.options.logical.as_ref(), ns, name) {
            Ok(sd) => Ok(Some((name.to_string(), sd))),
            Err(text) => {
                context::unless_refused(was_refused, self.context)?;
                self.log(at, name, "structure", Severity::Fatal, text);
                Ok(None)
            }
        }
    }

    /// Reads what a node says into an element.
    fn children(&mut self, path: &str, node: &'a Node, element: Id, is_primitive: bool) -> Result<()> {
        crate::budget::look();
        self.copied += usize::from(self.named > 0);
        if self.copied > MOST_COPIED {
            // Own text: Java has no limit for this.
            return Err(format!("The resources that are given by their names have more than {MOST_COPIED} elements"));
        }
        // The syntax has the same limit, so this is only for a row of resources that each name the next one.
        if self.reading.len() >= MAX_DEPTH {
            return Err(format!("Turtle nesting depth exceeds maximum of {MAX_DEPTH}"));
        }
        self.reading.push(node);
        let done = self.properties(path, node, element, is_primitive);
        self.reading.pop();
        done
    }

    fn properties(&mut self, path: &str, node: &'a Node, element: Id, is_primitive: bool) -> Result<()> {
        let properties = self.tree.properties(self.context, element, None)?;
        let mut processed = Vec::new();
        if is_primitive {
            processed.push(format!("{BASE}value"));
        }
        for property in properties.iter() {
            let before = self.tree[element].children.len();
            match self.catching(|p| p.property(path, node, element, property, &mut processed)) {
                Err(e) if self.catches() => {
                    let path = format!("{path}/{}", property.name());
                    self.log(node.at, &path, "exception", Severity::Error, super::unread(&e));
                    let child = || Element::new(property.name(), property.clone()).at(node.at.0, node.at.1, NO_PATH);
                    self.tree.leave_child_unread(element, before, child);
                }
                done => done?,
            }
        }
        if self.options.unchecked {
            return Ok(());
        }
        // JAVA-BUG(turtle-predicates-unrecognized): the names that were processed have no base, and are compared with
        // whole IRIs, so every predicate is reported. Right would be to report only those that were not processed.
        for predicate in node.predicates() {
            if !processed.iter().any(|p| p == predicate) {
                let at = node.get(predicate).map_or((0, 0), Object::position);
                let text = msg!("Unrecognised_predicate_", predicate);
                self.log(at, path, "structure", Severity::Error, text);
            }
        }
        Ok(())
    }

    fn property(&mut self, path: &str, node: &'a Node, element: Id, property: &Arc<Property>, processed: &mut Vec<String>) -> Result<()> {
        // JAVA-BUG(turtle-of-r5): content is read by the names of R4 (`Patient.active`), whatever the version. Right
        // would be `active` from R5 on.
        let formal = formal_name(property);
        if !property.is_choice() {
            processed.push(formal.to_string());
            return self.child(path, node, element, property, formal);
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
        Ok(())
    }

    fn child(&mut self, path: &str, node: &'a Node, parent: Id, property: &Arc<Property>, name: &str) -> Result<()> {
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
        node: &'a Node,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
        object: &'a Object,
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
            // Java ends with any narrative. Ours reads it as in JSON.
            Some(Object::Literal(..)) if type_name == "xhtml" && !self.catches() => {
                return Err("Don't use setValue() for xhtml".into());
            }
            Some(Object::Literal(value, at)) if type_name == "xhtml" => {
                self.tree[id].rare.xhtml_source = Some(value.as_str().into());
                let (narrative, texts) = xhtml::with_messages(super::catching(true, || xhtml::parse(value, None, true)));
                if narrative.is_none() {
                    self.tree.leave_unread(id);
                }
                self.tree[id].xhtml = narrative;
                texts.into_iter().for_each(|text| self.log(*at, path, "invalid", Severity::Error, text));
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
        holder: &'a Node,
        parent: Id,
        property: &Arc<Property>,
        name: &str,
        object: &'a Object,
    ) -> Result<()> {
        let node = match object {
            Object::Node(n) => n,
            Object::Url(url, at) => match self.document.subject(url) {
                Some(n) if self.reading.iter().any(|r| std::ptr::eq(*r, n)) => {
                    // Java goes round until its stack is full.
                    return Err(format!("The resource {url} contains itself"));
                }
                Some(n) => n,
                None => {
                    let text = msg!("reference_to__cannot_be_resolved", url);
                    self.log(*at, path, "invalid", Severity::Fatal, text);
                    return Ok(());
                }
            },
            _ if self.catches() => {
                self.log(holder.at, path, "invalid", Severity::Fatal, msg!("Wrong_type_for_resource"));
                return Ok(());
            }
            _ => return Err(msg!("Wrong_type_for_resource")),
        };
        let Some((type_name, sd)) = self.type_of(node, holder.at, path)? else { return Ok(()) };
        let mut element = Element::new(tail(name), property.clone()).at(holder.at.0, holder.at.1, NO_PATH);
        let special = Special::from_property(property).ok_or_else(|| {
            format!("Unknown resource containing a native resource: {}", property.definition.id)
        })?;
        element.property = Arc::new(Property::root(sd).ok_or("Index 0 out of bounds for length 0")?);
        element.special = Some(special);
        element.holder = Some(property.clone());
        element.type_name = Some(type_name);
        let id = self.tree.add(Some(parent), element);
        let named = usize::from(matches!(object, Object::Url(..)));
        self.named += named;
        let done = self.children(path, node, id, false);
        self.named -= named;
        done
    }
}

#[cfg(test)]
mod tests {
    use super::syntax;

    #[test]
    fn predicates_and_subjects_are_found_however_many_there_are() {
        for n in [1, 31, 32, 33, 100] {
            let all: String = (0..n).chain(0..n).map(|i| format!(":p{i} {i} ;\n")).collect();
            let document = syntax::parse(&format!("@prefix : <http://x/> .\n:s {all}:last 1 .\n:t :p 2 .\n:s :p 3 .\n")).ok().unwrap();
            let node = document.subject("http://x/s").unwrap();
            for i in 0..n {
                assert!(matches!(node.get(&format!("http://x/p{i}")), Some(syntax::Object::List(l)) if l.len() == 2 && l[1].has_value(&i.to_string())), "{i} of {n}");
            }
            assert!(node.get("http://x/last").is_some() && node.get("http://x/p").is_none() && node.predicates().len() == n + 1);
            assert!(document.subject("http://x/t").is_some() && document.subject("http://x/u").is_none());
        }
    }
}
