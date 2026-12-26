//! Reads a definition from a file with XML as Java's typed parsers do: from one tag to the next, by the names that the
//! model has for the content of an element. What has another name is an error in the older parsers. The later ones
//! leave it out.

use crate::characters::JavaText;
use super::typed::{check_value, whole_number};
use super::typed_json;
use crate::context::Context;
use crate::convert::{choices, Release};
use crate::element::Property;
use crate::json::{Kind, Node, Object, Property as Prop};
use crate::xhtml::{self, XhtmlNode};
use crate::xml::pull::{Event, Pull};
use std::sync::Arc;

const NAMESPACE: &str = "http://hl7.org/fhir";
const DEEPEST: usize = 500;

struct Reader<'a> {
    context: &'a Context,
    release: Release,
    pull: Pull,
}

/// A value of a simple type, and what belongs to it.
type Simple = (Option<Node>, Option<Node>);

/// Reads a text as the parser for a version of FHIR does. The result is as it would be in JSON.
pub(super) fn read(context: &Context, text: &str, release: Release) -> Result<Node, String> {
    let mut reader = Reader { context, release, pull: Pull::new(text, release == Release::R2) };
    reader.next()?;
    reader.skip_space()?;
    match reader.pull.namespace() {
        Some(NAMESPACE) => reader.resource(),
        Some(other) => Err(format!("This does not appear to be a FHIR resource (wrong namespace '{other}') (@ /)")),
        None => Err("This does not appear to be a FHIR resource (no namespace 'null') (@ /) 1".into()),
    }
}

fn put(object: &mut Object, name: &str, value: Node) {
    match object.get_mut(name) {
        Some(node) => *node = value,
        None => object.props.push(Prop::new(name, value)),
    }
}

fn node(object: Object) -> Node {
    Node::from(Kind::Object(object))
}

fn string(text: &str) -> Node {
    Node::from(Kind::String(text.into()))
}

impl Reader<'_> {
    fn next(&mut self) -> Result<Event, String> {
        if self.pull.depth() > DEEPEST {
            return Err(format!("XML nesting depth exceeds maximum of {DEEPEST} @ {}", self.pull.position()));
        }
        self.pull.next()
    }

    fn skip_space(&mut self) -> Result<Event, String> {
        loop {
            match self.pull.event() {
                Event::Text if self.pull.is_whitespace() => {}
                Event::Comment | Event::CdSect | Event::IgnorableWhitespace | Event::ProcessingInstruction => {}
                Event::DocDecl => return Err("DTD declarations are not allowed".into()),
                other => return Ok(other),
            }
            self.next()?;
        }
    }

    fn unknown(&mut self) -> Result<(), String> {
        if self.release < Release::R5 {
            return Err(format!("Unknown Content {} @ {}", self.pull.name().unwrap_or("null"), self.pull.position()));
        }
        // Text counts as an element that is open, so its parent is left too early.
        let mut open = 1;
        while open > 0 {
            match self.pull.next()? {
                Event::EndTag => open -= 1,
                Event::StartTag => open += 1,
                _ => {}
            }
        }
        self.pull.next().map(drop)
    }

    fn resource(&mut self) -> Result<Node, String> {
        let name = self.pull.name().unwrap_or_default().to_string();
        let Some(root) = typed_json::resource_root(self.context, &name, self.release) else {
            return Err(format!("Unknown resource type {name}"));
        };
        let mut object = Object::default();
        put(&mut object, "resourceType", string(&name));
        self.next()?;
        self.children(&mut object, &root, "")?;
        Ok(node(object))
    }

    /// Reads a resource inside another.
    fn contained(&mut self) -> Result<Option<Node>, String> {
        self.next()?;
        if self.skip_space()? != Event::StartTag {
            self.unknown()?;
            return Ok(None);
        }
        let found = self.resource()?;
        self.skip_space()?;
        self.next()?;
        Ok(Some(found))
    }

    /// Reads the content of an element up to and with its end.
    fn children(&mut self, object: &mut Object, property: &Property, name: &str) -> Result<(), String> {
        let known = &property.children(self.context, name, None)?;
        while self.skip_space()? != Event::EndTag {
            let found = match self.pull.event() {
                Event::StartTag => self.child(object, known)? || self.skip_known(property)?,
                _ => false,
            };
            if !found {
                self.unknown()?;
            }
        }
        self.next().map(drop)
    }

    /// Reads over something that has no definition, but that Java's model has.
    fn skip_known(&mut self, parent: &Property) -> Result<bool, String> {
        let name = self.pull.name().unwrap_or_default();
        if !typed_json::is_only_in_model(&parent.definition.path, name, self.release) {
            return Ok(false);
        }
        let mut open = 1;
        while open > 0 {
            match self.next()? {
                Event::EndTag => open -= 1,
                Event::StartTag => open += 1,
                _ => {}
            }
        }
        self.next()?;
        Ok(true)
    }

    /// Reads a child, if the model has one with its name.
    fn child(&mut self, object: &mut Object, known: &[Arc<Property>]) -> Result<bool, String> {
        let name = self.pull.name().unwrap_or_default().to_string();
        for p in known.iter().filter(|p| !p.representation.attribute && typed_json::is_in_model(p, self.release)) {
            let Some(base) = p.name().strip_suffix("[x]") else {
                if p.name() == name {
                    self.property(object, p, &name)?;
                    return Ok(true);
                }
                continue;
            };
            let Some(suffix) = name.strip_prefix(base) else { continue };
            // Java also looks for these, and then has no parser for them.
            if typed_json::resource_root(self.context, suffix, self.release).is_some() {
                return Err(format!("Unknown type {name}"));
            }
            if matches!(suffix, "Extension" | "Narrative") || choices::rank(suffix, self.release) == usize::MAX {
                continue;
            }
            let types = typed_json::Reader { context: self.context, release: self.release };
            object.props.retain(|o| {
                let earlier = o.name.trim_start_matches('_').strip_prefix(base);
                !earlier.is_some_and(|s| choices::rank(s, self.release) < usize::MAX)
            });
            match types.other_type(p, base, &name) {
                None => self.property(object, p, &name)?,
                Some(other) => {
                    let root = self.context.fetch_type(&other).and_then(Property::root);
                    // Java reads it first, and only then asks whether it fits.
                    let Some(root) = root else { return Err(format!("Unknown type {name}")) };
                    match Context::has_primitive(&other) {
                        true => {
                            let (value, extra) = self.simple(&root, &other, "")?;
                            self.set(object, &name, false, value, extra);
                        }
                        false => {
                            let read = self.element(&root, "")?;
                            put(object, &name, read);
                        }
                    }
                    if !types.fits(p, &other) {
                        return Err(format!("Not the right type for {}: {other}", p.definition.path));
                    }
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn property(&mut self, object: &mut Object, p: &Property, name: &str) -> Result<(), String> {
        let kind = p.type_name(self.context, name)?.unwrap_or_default();
        let is_list = typed_json::is_list(p, self.release);
        if p.holds_resource() {
            if let Some(found) = self.contained()? {
                self.set(object, name, is_list, Some(found), None);
            }
        } else if kind == "xhtml" {
            let mut div = self.narrative(0)?;
            if div.attribute("xmlns").is_none() {
                div.attributes.put("xmlns", Some("http://www.w3.org/1999/xhtml".into()));
            }
            put(object, name, string(&div.compose()));
        } else if Context::has_primitive(&kind) {
            let (value, extra) = self.simple(p, &kind, name)?;
            self.set(object, name, is_list, value, extra);
        } else {
            let read = self.element(p, name)?;
            // The model for R4B adds these to a list that takes only one.
            let path = p.definition.path.as_str();
            let takes_one = self.release == Release::R4B && matches!(path, "ConceptMap.identifier" | "TestScript.identifier");
            if takes_one && object.get(name).is_some() {
                return Err(format!("Cannot have more than one {path}"));
            }
            self.set(object, name, is_list, Some(read), None);
        }
        Ok(())
    }

    /// Adds a value to a list, or puts it in the place of an earlier one.
    fn set(&self, object: &mut Object, name: &str, is_list: bool, value: Option<Node>, extra: Option<Node>) {
        let companion = format!("_{name}");
        if !is_list {
            object.props.retain(|p| p.name != name && p.name != companion);
            for (name, value) in [(name, value), (&companion, extra)] {
                object.props.extend(value.map(|v| Prop::new(name, v)));
            }
            return;
        }
        let length = |object: &Object, name: &str| object.get(name).and_then(Node::as_array).map_or(0, <[Node]>::len);
        let count = length(object, name).max(length(object, &companion));
        for (name, value) in [(name, value), (&companion, extra)] {
            let Some(value) = value else { continue };
            if object.get(name).is_none() {
                object.props.push(Prop::new(name, Node::from(Kind::Array(Default::default()))));
            }
            if let Some(Kind::Array(list)) = object.get_mut(name).map(|n| &mut n.kind) {
                list.items.resize_with(count, || Node::from(Kind::Null));
                list.items.push(value);
            }
        }
    }

    fn attributes(&self, name: &str) -> Object {
        let mut object = Object::default();
        for attribute in ["id", "url"].iter().filter(|a| **a == "id" || name == "Extension") {
            if let Some(value) = self.pull.attribute(attribute) {
                put(&mut object, attribute, string(value));
            }
        }
        object
    }

    fn element(&mut self, p: &Property, name: &str) -> Result<Node, String> {
        let kind = p.type_name(self.context, name)?.unwrap_or_default();
        let is_extension = kind == "Extension" || p.definition.path == "Extension";
        let mut object = self.attributes(if is_extension { "Extension" } else { "" });
        self.next()?;
        self.children(&mut object, p, name)?;
        Ok(node(object))
    }

    fn simple(&mut self, p: &Property, kind: &str, name: &str) -> Result<Simple, String> {
        // A number that is only white space is none.
        let is_none = |t: &&str| kind == "decimal" && t.is_blank();
        let text = self.pull.attribute("value").filter(|t| !is_none(t)).map(str::to_string);
        if let Some(text) = &text {
            check_value(text, &p.definition.path, kind, self.context, self.release, Some(true))?;
        }
        let mut object = self.attributes("");
        self.next()?;
        // Only extensions can be in there.
        let children = p.children(self.context, name, None)?;
        let extension: Vec<Arc<Property>> = children.iter().filter(|c| c.name() == "extension").cloned().collect();
        while self.skip_space()? != Event::EndTag {
            if self.pull.event() != Event::StartTag || !self.child(&mut object, &extension)? {
                self.unknown()?;
            }
        }
        self.next()?;
        let value = text.filter(|t| !t.is_empty()).map(|t| -> Result<Node, String> {
            Ok(Node::from(match kind {
                "boolean" => Kind::Boolean(t.java_trim() == "true"),
                "integer" | "unsignedInt" | "positiveInt" => {
                    whole_number(&t, false)?;
                    // The text stays as it is written.
                    Kind::Number(t)
                }
                "decimal" => Kind::Number(t),
                _ => Kind::String(t),
            }))
        });
        Ok((value.transpose()?, Some(object).filter(|o| !o.props.is_empty()).map(node)))
    }

    fn narrative(&mut self, depth: usize) -> Result<XhtmlNode, String> {
        if depth > DEEPEST {
            return Err(format!("XHTML nesting depth exceeds maximum of {DEEPEST} at line 0 column 0"));
        }
        let mut element = XhtmlNode::element(self.pull.name().unwrap_or_default());
        for (prefix, name, value) in self.pull.attributes() {
            let name = if prefix == Some("xml") { format!("xml:{name}") } else { name.to_string() };
            element.attributes.put(&name, Some(value.to_string()));
        }
        let mut event = self.pull.next()?;
        while event != Event::EndTag {
            match event {
                Event::Text => {
                    let text = XhtmlNode { content: Some(self.pull.text()), ..XhtmlNode::new(xhtml::Kind::Text) };
                    element.children.push(text);
                    self.pull.next()?;
                }
                Event::StartTag => element.children.push(self.narrative(depth + 1)?),
                _ => return Err("Unhandled XHTML feature: 1 at line 0 column 0".into()),
            }
            event = self.pull.event();
        }
        self.pull.next()?;
        Ok(element)
    }
}
