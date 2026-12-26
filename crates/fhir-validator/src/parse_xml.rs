//! Builds the element tree from XML, reporting structural problems as Java's
//! `elementmodel.XmlParser` does.

use crate::characters::JavaText;
use crate::context::{self, find_readable, Context};
use crate::definitions::{
    ext, extension, is_absolute_url, type_url, StructureDefinition, FHIR_SD,
};
use crate::element::{
    has_xml_namespace, xml_name, xml_namespace, Element, Format, Id, Property, Properties, Special, Tree, FHIR_NS,
};
use crate::message::{Severity, ValidationMessage};
use crate::msg;
use crate::tree;
use crate::xhtml::{self, XHTML_NS};
use crate::xml::{self, Document, Kind};
use std::sync::Arc;

const XSI_NS: &str = "http://www.w3.org/2001/XMLSchema-instance";
/// What Java calls the namespace of an element that has none.
const NO_NS: &str = "noNamespace";

#[derive(Default)]
pub struct Options {
    /// Accept `xsi:schemaLocation` on FHIR content.
    pub allow_xsi_location: bool,
    /// Logical model to parse as, in place of the type the root element names.
    pub logical: Option<Arc<StructureDefinition>>,
    /// What cannot be read is an error, and not a message at its place.
    pub unchecked: bool,
}

type Result<T> = std::result::Result<T, String>;
type Position = (i32, i32);

struct Parser<'c> {
    context: &'c Context,
    options: Options,
    doc: &'c Document,
    /// XML version from the header.
    version: String,
    tree: Tree,
    messages: Vec<ValidationMessage>,
    /// How far elements are nested here.
    depth: usize,
    /// Whether that was too far, which ends the reading.
    is_too_deep: bool,
}

/// As for JSON. Java has no such limit for XML, but runs out of stack before.
const MAX_DEPTH: usize = 500;

/// Parses content for validation. The tree is absent if nothing usable was found. An error means
/// the definitions could not be used, or that Java fails on the content without reporting issues.
pub fn parse(
    context: &Context,
    source: &[u8],
    options: Options,
) -> Result<(Option<Tree>, Vec<ValidationMessage>)> {
    let mut messages = Vec::new();
    let version = check_header(source, &mut messages);
    let doc = match xml::parse(source) {
        Ok(doc) => doc,
        Err(e) => {
            let (at, location) = ((e.at.line, e.at.col), Some("(xml)".into()));
            let fatal = ValidationMessage::new(Severity::Fatal, "invalid", at, location, e.text);
            messages.push(fatal);
            return Ok((None, messages));
        }
    };
    let tree = Tree { format: Format::Xml, ..Tree::default() };
    let mut parser = Parser { context, options, doc: &doc, version, tree, messages, depth: 0, is_too_deep: false };
    let parsed = match parser.catching(|p| p.root()) {
        Err(e) if parser.catches() => {
            let (at, path) = (parser.start(doc.root()), parser.path_of("", doc.root()));
            parser.log(at, &path, "exception", Severity::Fatal, crate::formats::unread(&e));
            false
        }
        parsed => parsed?,
    };
    parser.tree.number_children();
    Ok((parsed.then_some(parser.tree), parser.messages))
}

/// Checks the encoding the first tag states, and returns its version. Java looks at the bytes
/// itself because its parser does not reveal them.
fn check_header(source: &[u8], messages: &mut Vec<ValidationMessage>) -> String {
    let mut report = |text: String| {
        let location = Some("XML".into());
        messages.push(ValidationMessage::new(Severity::Error, "invalid", (0, 0), location, text));
    };
    let start = match source {
        [0xEF, 0xBB, 0xBF, ..] => 3,
        [b'<', b'?', b'x', ..] => 0,
        [b'<', ..] => return "1.0".into(),
        _ => {
            // JAVA-BUG(white-space-before-xml): white space may stand before the first element if there is no
            // declaration.
            report(msg!("xml_encoding_invalid"));
            return "?xml-p2?".into();
        }
    };
    let header = source[start..].split(|b| *b == b'>').next().unwrap_or_default();
    // Each byte is one character.
    let value = |name: &str, length: usize| -> Option<std::result::Result<String, String>> {
        let find = |text: String| header.windows(text.len()).position(|w| w == text.as_bytes());
        let at = ['"', '\''].iter().find_map(|q| find(format!("{name}={q}")))? + name.len() + 2;
        let found = header.get(at..at + length).map(|v| v.iter().map(|b| *b as char).collect());
        Some(found.ok_or_else(|| format!("begin {at}, end {}, length {}", at + length, header.len())))
    };
    // JAVA-BUG(encoding-cut-to-five-letters): the name is cut. Right would be to read up to the closing quotation mark.
    match value("encoding", 5) {
        Some(Err(e)) => {
            report(e);
            return "?xml-p2?".into();
        }
        Some(Ok(encoding)) if !encoding.eq_ignore_ascii_case("UTF-8") => {
            report(msg!("xml_encoding_invalid", encoding));
        }
        _ => {}
    }
    match value("version", 3) {
        Some(Err(e)) => {
            report(e);
            "?xml-p2?".into()
        }
        Some(Ok(version)) => version,
        None => "?xml-p1?".into(),
    }
}

/// The definition of what a qualified name stands for, or a message about why there is none. If
/// there is a logical model, the name must be its own.
pub(crate) fn find_definition(
    context: &Context,
    logical: Option<&Arc<StructureDefinition>>,
    ns: &str,
    name: &str,
) -> std::result::Result<Arc<StructureDefinition>, String> {
    if let Some(logical) = logical {
        let expected = xml_name(logical).unwrap_or(match logical.type_name.as_str() {
            name if is_absolute_url(name) => logical.type_tail(),
            name => name,
        });
        let expected_ns = xml_namespace(logical);
        if ns == expected_ns.unwrap_or(NO_NS) && name == expected {
            return Ok(logical.clone());
        }
        let expected = if !logical.has_type() && expected.is_empty() { "null" } else { expected };
        let expected = expected_ns.map_or(expected.to_string(), |ns| format!("{ns}::{expected}"));
        return Err(msg!("LOGICAL_MODEL_QNAME_MISMATCH", format!("{ns}::{name}"), expected));
    }
    if ns == FHIR_NS {
        let sd = find_readable(|| context.fetch_structure(&format!("{FHIR_SD}{name}"), None));
        if let Some(sd) = sd.filter(|sd| sd.is_specialization() && !has_xml_namespace(sd)) {
            return Ok(sd);
        }
    }
    let found = context.specializations().find(|t| {
        let o = &t.outline;
        let named = o.type_tail() == name;
        o.is_specialization
            && !o.url.starts_with("http://hl7.org/fhir/StructureDefinition/de-")
            && (named || o.name == name)
            && match &context.definition_of(t) {
                Some(sd) if has_xml_namespace(sd) => xml_namespace(sd) == Some(ns),
                _ => named && ns == FHIR_NS,
            }
    });
    let id = "This_does_not_appear_to_be_a_FHIR_resource_unknown_namespacename_";
    find_readable(|| Some(context.completed(context.definition_of(found?)?))).ok_or_else(|| msg!(id, ns, name))
}

/// Prefix used for a namespace in the paths of messages.
fn path_prefix(ns: Option<&str>) -> &'static str {
    match ns.unwrap_or("") {
        "" => "",
        FHIR_NS => "f:",
        XHTML_NS => "h:",
        "urn:hl7-org:v3" => "v3:",
        "urn:hl7-org:sdtc" => "sdtc:",
        "urn:ihe:pharm" => "pharm:",
        "http://ns.electronichealth.net.au/Ci/Cda/Extensions/3.0" => "ext:",
        _ => "?:",
    }
}

fn single_line(text: &str) -> String {
    let mut text = text.replace(['\r', '\n'], " ");
    while text.contains("  ") {
        text = text.replace("  ", " ");
    }
    text
}

/// Whether a property has this name and namespace in XML. Java stops at extensions for them that have no value.
fn has_xml_name(p: &Property, name: &str) -> std::result::Result<bool, String> {
    p.xml_name.as_ref().map(|n| n == name).ok_or_else(|| no_value("getXmlName"))
}

fn is_in_namespace(p: &Property, ns: Option<&str>) -> std::result::Result<bool, String> {
    p.xml_namespace.as_ref().map(|n| Some(n.as_str()) == ns).ok_or_else(|| no_value("getXmlNamespace"))
}

fn no_value(getter: &str) -> String {
    let property = "org.hl7.fhir.services.elementmodel.Property";
    format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{property}.{getter}()\" is null")
}

/// The property of an element. Java takes one of a type that a choice does not allow for the choice, and ends. Ours does not
/// know such an element, as both do in JSON.
fn element_property<'p>(
    context: &Context,
    properties: &'p Properties,
    name: &str,
    ns: Option<&str>,
) -> std::result::Result<Option<&'p Arc<Property>>, String> {
    let as_element = |p: &&Arc<Property>| !p.representation.attribute && !p.representation.text;
    for p in properties.longest_first().filter(as_element) {
        if has_xml_name(p, name)? && is_in_namespace(p, ns)? {
            return Ok(Some(p));
        }
    }
    for p in properties.longest_first().filter(as_element) {
        let begins = p.name().strip_suffix("[x]").is_some_and(|base| name.len() > base.len() && name.starts_with(base));
        if has_xml_name(p, name)? || begins && p.is_name_of_choice(context, name) {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

fn attribute_property<'p>(
    properties: &'p Properties,
    name: &str,
    ns: Option<&str>,
) -> std::result::Result<Option<&'p Arc<Property>>, String> {
    let mut first = None;
    for p in properties.iter() {
        if has_xml_name(p, name)? && p.representation.attribute {
            // JAVA-BUG(attribute-in-a-namespace): attributes of FHIR are in no namespace, but one in that of FHIR is taken.
            if is_in_namespace(p, ns)? {
                return Ok(Some(p));
            }
            first = first.or(Some(p));
        }
    }
    Ok(first.filter(|_| ns.is_none()))
}

/// How often a property was there in a row, for the paths of elements.
#[derive(Default)]
struct Repeats {
    name: String,
    count: usize,
}

impl Repeats {
    fn next(&mut self, name: &str) -> usize {
        self.count = if self.name == name { self.count + 1 } else { 0 };
        self.name = name.into();
        self.count
    }
}

impl Parser<'_> {
    /// Whether what cannot be read is a message at its place, and the rest is read.
    fn catches(&self) -> bool {
        !self.options.unchecked && !self.is_too_deep && !context::is_refused()
    }

    #[track_caller]
    fn catching<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        crate::formats::catching(self.catches(), || read(self))
    }

    /// The place of an element in the one with this path.
    fn path_of(&self, outer: &str, id: xml::Id) -> String {
        self.doc.element(id).map_or(outer.into(), |e| format!("{outer}/{}{}", path_prefix(e.ns.as_deref()), e.local()))
    }

    fn log(
        &mut self,
        at: Position,
        path: &str,
        code: &'static str,
        severity: Severity,
        text: String,
    ) {
        crate::budget::look();
        crate::budget::push(&mut self.messages, ValidationMessage::new(severity, code, at, Some(path.into()), text));
    }

    fn invalid(&mut self, at: Position, path: &str, text: String) {
        self.log(at, path, "invalid", Severity::Error, text)
    }

    fn structure(&mut self, at: Position, path: &str, text: String) {
        self.log(at, path, "structure", Severity::Error, text)
    }

    /// Position after an element's start tag. Other nodes have none.
    fn start(&self, id: xml::Id) -> Position {
        self.doc.element(id).map_or((0, 0), |e| (e.start.line, e.start.col))
    }

    fn end(&self, id: xml::Id) -> Position {
        self.doc.element(id).map_or((0, 0), |e| (e.end.line, e.end.col))
    }

    fn definition(&mut self, at: Position, ns: &str, name: &str) -> Result<Option<Arc<StructureDefinition>>> {
        let was_refused = !self.catches();
        match find_definition(self.context, self.options.logical.as_ref(), ns, name) {
            Ok(sd) => Ok(Some(sd)),
            Err(text) => {
                context::unless_refused(was_refused, self.context)?;
                self.log(at, name, "structure", Severity::Fatal, text);
                Ok(None)
            }
        }
    }

    fn root(&mut self) -> Result<bool> {
        let doc = self.doc;
        let id = doc.root();
        let root = doc.element(id).ok_or("no root element")?;
        let ns = root.ns.as_deref();
        if ns == Some(FHIR_NS) {
            let instructions = doc.children.iter().filter(|c| {
                matches!(doc[**c].kind, Kind::Instruction { .. })
            });
            for _ in instructions {
                let text = msg!("No_processing_instructions_allowed_in_resources");
                self.invalid((0, 0), "(document)", text);
            }
        }
        let name = root.local();
        let own = root.attr("resourceDefinition").filter(|d| !d.is_empty());
        let sd = self.definition(self.start(id), ns.unwrap_or(NO_NS), name)?;
        let sd = sd.or_else(|| self.context.fetch_structure(own?, None));
        let Some(sd) = sd else { return Ok(false) };
        let property = Property::started(sd.clone())?;
        let (line, col) = self.start(id);
        let mut element = Element::new(name, property).at(line, col, name);
        if let Some(own) = own {
            element.rare.resource_definition = Some(own.to_string());
        }
        let element = self.tree.add(None, element);
        let path = format!("/{}{name}", path_prefix(ns));
        self.check_element(id, element, &path, false)?;
        // Java sets the type after checking `xsi:type`, which therefore only keeps its name.
        self.tree[element].type_name = Some(name.into());
        self.children(&path, id, element)?;
        Ok(true)
    }

    fn check_element(
        &mut self,
        id: xml::Id,
        element: Id,
        path: &str,
        type_checked: bool,
    ) -> Result<()> {
        let doc = self.doc;
        let Some(node) = doc.element(id) else { return Ok(()) };
        let at = self.start(id);
        let property = self.tree[element].property.clone();
        if node.ns.as_deref() == Some(FHIR_NS) && self.is_empty(id) {
            self.invalid(at, path, msg!("Element_must_have_some_content"));
        }
        let ns = property.xml_namespace.as_deref();
        if Some(node.ns.as_deref().unwrap_or(NO_NS)) != ns {
            let ns = ns.unwrap_or("null");
            self.invalid(at, path, msg!("Wrong_namespace__expected_", ns));
        }
        let stated = node.attr_ns(XSI_NS, "type").filter(|t| !t.is_empty());
        let Some(stated) = stated.filter(|_| !type_checked) else { return Ok(()) };
        let actual = property.xml_type_name(self.context)?;
        if Some(stated) == actual.as_deref() {
            let text = msg!("XSI_TYPE_UNNECESSARY");
            self.log(at, path, "invalid", Severity::Information, text);
            return Ok(());
        }
        let was_refused = !self.catches();
        let base = actual.as_deref().and_then(|a| self.context.fetch_type(a));
        let sd = self.context.fetch_type(stated);
        match (sd, base) {
            (Some(sd), Some(base)) if self.context.specializes(&sd, &base) => {
                let e = &mut self.tree[element];
                e.type_name = Some(base.type_name.clone());
                e.rare.explicit_type = Some(stated.into());
            }
            _ => {
                context::unless_refused(was_refused, self.context)?;
                self.invalid(at, path, msg!("XSI_TYPE_WRONG", stated, actual.as_deref().unwrap_or("null")))
            }
        }
        Ok(())
    }

    fn is_empty(&self, id: xml::Id) -> bool {
        let has_attributes = self.doc.element(id).is_some_and(|e| {
            e.attrs.iter().any(|a| a.name != "xmlns" && !a.name.starts_with("xmlns:"))
        });
        let is_content = |c: &xml::Id| match &self.doc[*c].kind {
            Kind::Element(_) => true,
            Kind::Text(s) => !s.java_trim().is_empty(),
            _ => false,
        };
        !has_attributes && !self.doc[id].children.iter().any(is_content)
    }

    /// Keeps the comments before an element and those after its last child element.
    fn comments(&self, id: xml::Id) -> Vec<String> {
        let siblings = &self.doc.siblings(id)[..self.doc[id].index];
        let is_element = |c: &xml::Id| self.doc.element(*c).is_some();
        let after = |ids: &[xml::Id]| ids.iter().rposition(is_element).map(|i| i + 1);
        let children = &self.doc[id].children;
        let before = &siblings[after(siblings).unwrap_or(0)..];
        let inside = &children[after(children).unwrap_or(children.len())..];
        let text = |c: &xml::Id| match &self.doc[*c].kind {
            Kind::Comment(s) => Some(s.java_trim().to_string()),
            _ => None,
        };
        before.iter().chain(inside).filter_map(text).collect()
    }

    /// Text directly inside an element, trimmed.
    fn direct_text(&self, id: xml::Id) -> String {
        let text = |c: &xml::Id| match &self.doc[*c].kind {
            Kind::Text(s) => Some(s.as_str()),
            _ => None,
        };
        self.doc[id].children.iter().filter_map(text).collect::<String>().java_trim().to_string()
    }

    /// Adds a child whose value is an attribute or text of the XML element.
    fn add_value(&mut self, parent: Id, property: &Arc<Property>, at: Position, value: &str) -> Result<Id> {
        let type_name = property.type_name(self.context, "")?;
        Ok(self.add_typed(parent, property, property.name(), type_name, at, value))
    }

    fn add_typed(&mut self, parent: Id, property: &Arc<Property>, name: &str, type_name: Option<String>, at: Position, value: &str) -> Id {
        let path = format!("{}.{}", self.tree[parent].path, property.name());
        let mut element = Element::new(name, property.clone()).at(at.0, at.1, path);
        element.type_name = type_name;
        element.value = Some(value.into());
        self.tree.add(Some(parent), element)
    }

    fn children(&mut self, path: &str, id: xml::Id, element: Id) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.is_too_deep = true;
            return Err(format!("XML nesting depth exceeds {MAX_DEPTH}"));
        }
        let result = self.children_inside(path, id, element);
        self.depth -= 1;
        result
    }

    fn children_inside(&mut self, path: &str, id: xml::Id, element: Id) -> Result<()> {
        let doc = self.doc;
        let node = doc.element(id).ok_or("not an element")?;
        let comments = self.comments(id);
        if !comments.is_empty() {
            self.tree[element].rare.comments = comments;
        }
        let stated = node.attr_ns(XSI_NS, "type");
        let properties = self.tree.properties(self.context, element, stated)?;
        let group = match properties.choice_group() {
            Some(group) => Some((group.clone(), group.children(self.context, "", None)?)),
            None => None,
        };
        let group_text = group.as_ref().and_then(|(_, members)| members.text());
        let at = match group_text {
            None => self.text(path, id, element, &properties)?,
            Some(_) => self.start(id),
        };
        self.attributes(path, id, element, &properties, at)?;

        let mut repeats = Repeats::default();
        for child in &doc[id].children {
            match &doc[*child].kind {
                Kind::Element(_) => {
                    let before = self.tree[element].children.len();
                    match self.catching(|p| p.element(path, *child, element, &properties, group.as_ref(), &mut repeats)) {
                        Err(e) if self.catches() => {
                            let (at, path) = (self.start(*child), self.path_of(path, *child));
                            self.log(at, &path, "exception", Severity::Error, crate::formats::unread(&e));
                            // Without a new child it is not even clear which property this is.
                            let new = self.tree[element].children.get(before..).and_then(|new| new.last());
                            self.tree.leave_unread(new.copied().unwrap_or(element));
                        }
                        done => done?,
                    }
                }
                Kind::Text(s) => {
                    let text = s.java_trim();
                    let property = group_text.filter(|_| !text.is_empty());
                    if let (Some(property), Some((group, _))) = (property, &group) {
                        let count = repeats.next(group.name());
                        let holder = self.add_group(element, group, count);
                        let added = self.add_value(holder, property, (0, 0), text)?;
                        self.tree[added].path =
                            format!("{}.{}", self.tree[element].path, property.name());
                    }
                }
                Kind::Comment(_) => {}
                Kind::Instruction { .. } => {
                    self.structure((0, 0), path, msg!("Node_type__is_not_allowed", "7"));
                }
            }
        }
        Ok(())
    }

    /// Reads an element inside `parent`, which has these properties.
    fn element(
        &mut self,
        path: &str,
        id: xml::Id,
        parent: Id,
        properties: &Properties,
        group: Option<&(Arc<Property>, Arc<Properties>)>,
        repeats: &mut Repeats,
    ) -> Result<()> {
        let node = self.doc.element(id).ok_or("not an element")?;
        let ns = node.ns.as_deref();
        if let Some(property) = element_property(self.context, properties, node.local(), ns)? {
            return self.child(path, id, parent, property, repeats.next(property.name()));
        }
        let member = match group {
            Some((group, members)) => element_property(self.context, members, node.local(), ns)?.map(|p| (group, p)),
            None => None,
        };
        if let Some((group, property)) = member {
            let holder = self.add_group(parent, group, repeats.next(group.name()));
            let npath = self.group_path(path, group);
            return self.group_member(&npath, id, holder, parent, property);
        }
        self.structure(self.start(id), path, msg!("Undefined_element_", node.local(), path));
        Ok(())
    }

    /// Adds the element that stands for one alternative of a choice group. XML does not have it.
    fn add_group(&mut self, parent: Id, group: &Arc<Property>, count: usize) -> Id {
        let path = format!("{}.{}[{count}]", self.tree[parent].path, group.name());
        self.tree.add(Some(parent), Element::new(group.name(), group.clone()).at(0, 0, path))
    }

    fn group_path(&self, path: &str, group: &Property) -> String {
        format!("{path}/{}{}", path_prefix(group.xml_namespace.as_deref()), group.name())
    }

    fn group_member(
        &mut self,
        path: &str,
        id: xml::Id,
        holder: Id,
        outer: Id,
        property: &Arc<Property>,
    ) -> Result<()> {
        let node = self.doc.element(id).ok_or("not an element")?;
        let path = format!("{path}/{}{}", path_prefix(node.ns.as_deref()), node.local());
        let (line, col) = self.start(id);
        let fpath = format!("{}.{}", self.tree[outer].path, property.name());
        let element = Element::new(node.local(), property.clone()).at(line, col, fpath);
        let element = self.tree.add(Some(holder), element);
        self.check_element(id, element, &path, false)?;
        self.children(&path, id, element)
    }

    /// Handles text directly inside an element. Returns the position Java then gives attributes,
    /// which is that of the last text that should not be there, if there is any.
    fn text(&mut self, path: &str, id: xml::Id, element: Id, properties: &Properties) -> Result<Position> {
        let text = self.direct_text(id);
        let at = self.start(id);
        if text.is_empty() {
            return Ok(at);
        }
        let Some(property) = properties.text() else { return Ok(self.stray_text(path, id)) };
        let d = &property.definition;
        if d.id == "ED.data[x]" || d.base_path.as_deref() == Some("ED.data[x]") {
            let node = self.doc.element(id);
            let base64 = node.and_then(|n| n.attr("representation")) == Some("B64");
            let (name, code) = match base64 {
                true => ("dataBase64Binary", "base64Binary"),
                false => ("dataString", "string"),
            };
            self.add_typed(element, property, name, Some(code.into()), at, &text);
        } else {
            self.add_value(element, property, at, &text)?;
        }
        Ok(at)
    }

    /// Reports text that is not allowed, at the end of the element before it or, failing that, at
    /// the start of the first element after it.
    fn stray_text(&mut self, path: &str, id: xml::Id) -> Position {
        let doc = self.doc;
        let mut at = (0, 0);
        let siblings = &doc[id].children;
        for (i, child) in siblings.iter().enumerate() {
            let Kind::Text(s) = &doc[*child].kind else { continue };
            let text = s.java_trim();
            if text.is_empty() {
                continue;
            }
            let is_element = |c: &&xml::Id| doc.element(**c).is_some();
            at = match siblings[..i].iter().rev().find(is_element) {
                Some(before) => self.end(*before),
                None => siblings[i..].iter().find(is_element).map_or((0, 0), |c| self.start(*c)),
            };
            self.structure(at, path, msg!("Text_should_not_be_present", single_line(text)));
        }
        at
    }

    fn attributes(
        &mut self,
        path: &str,
        id: xml::Id,
        element: Id,
        properties: &Properties,
        at: Position,
    ) -> Result<()> {
        let node = self.doc.element(id).ok_or("not an element")?;
        for a in &node.attrs {
            match self.catching(|p| p.attribute(path, id, element, properties, at, a)) {
                Err(e) if self.catches() => {
                    self.log(at, path, "exception", Severity::Error, crate::formats::unread(&e));
                    self.tree.leave_unread(element);
                }
                done => done?,
            }
        }
        Ok(())
    }

    fn attribute(&mut self, path: &str, id: xml::Id, element: Id, properties: &Properties, at: Position, a: &xml::Attr) -> Result<()> {
        let control = |c: char| c < ' ' && !matches!(c, '\r' | '\n' | '\t');
        if self.version == "1.0" && a.value.contains(control) {
            self.structure(at, path, msg!("xml_attr_value_invalid", &a.name));
        }
        if a.is_namespace() {
            return Ok(());
        }
        let Some(property) = attribute_property(properties, a.local(), a.ns.as_deref())? else {
            return self.unknown_attribute(path, id, element, a);
        };
        let value = match &property.date_format {
            Some(format) => from_external_date(format, &a.value)?,
            None => Some(a.value.clone()),
        };
        if property.name() == "value" && self.tree[element].is_primitive(self.context)? {
            self.tree[element].value = value;
            return Ok(());
        }
        let Some(value) = value else {
            let id = self.add_value(element, property, at, "")?;
            self.tree[id].value = None;
            return Ok(());
        };
        if property.is_list() && value.contains(' ') {
            let parts = value.trim_end_matches(' ');
            for part in parts.split(' ').filter(|_| !parts.is_empty()) {
                self.add_value(element, property, at, part)?;
            }
        } else {
            self.add_value(element, property, at, &value)?;
        }
        Ok(())
    }

    fn unknown_attribute(
        &mut self,
        path: &str,
        id: xml::Id,
        element: Id,
        a: &xml::Attr,
    ) -> Result<()> {
        let node = self.doc.element(id).ok_or("not an element")?;
        let is_xsi = a.ns.as_deref() == Some(XSI_NS);
        let ok = match a.local() {
            "resourceDefinition" => true,
            "schemaLocation" if node.ns.as_deref() == Some(FHIR_NS) => {
                is_xsi && self.options.allow_xsi_location
            }
            "schemaLocation" => true,
            "type" => is_xsi && self.has_type_attribute(element)?,
            _ => false,
        };
        if !ok {
            let kind = self.tree[element].fhir_type(self.context)?;
            let message = "Undefined_attribute__on__for_type__properties__";
            let text = msg!(message, &a.name, &node.name, kind);
            self.structure(self.start(id), path, text);
        }
        Ok(())
    }

    /// Whether `xsi:type` is allowed because this element or one inside it can use it.
    fn has_type_attribute(&self, element: Id) -> Result<bool> {
        let e = &self.tree[element];
        let is_cda = |t: String| t.starts_with("http://hl7.org/cda/stds/core");
        if e.property.representation.type_attribute || e.fhir_type(self.context)?.is_some_and(is_cda)
        {
            return Ok(true);
        }
        for child in &e.children {
            if self.has_type_attribute(*child)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn child(
        &mut self,
        path: &str,
        id: xml::Id,
        parent: Id,
        property: &Arc<Property>,
        count: usize,
    ) -> Result<()> {
        let node = self.doc.element(id).ok_or("not an element")?;
        let (at, is_choice) = (self.start(id), property.is_choice());
        let mut fpath = format!("{}.{}", self.tree[parent].path, property.name());
        if !is_choice && property.single_type() == Some("xhtml") {
            let narrative = match property.representation.cda_text {
                true => xhtml::from_cda(self.doc, id),
                false => crate::formats::catching(self.catches(), || xhtml::from_xml(self.doc, id)),
            };
            let narrative = match narrative {
                Err(e) if self.catches() => {
                    self.invalid(at, path, msg!("Error_parsing_XHTML_", e));
                    None
                }
                read => Some(read?),
            };
            let mut element = Element::new(property.name(), property.clone()).at(at.0, at.1, fpath);
            element.type_name = Some("xhtml".into());
            let is_read = narrative.is_some();
            element.xhtml = narrative.map(Arc::new);
            let element = self.tree.add(Some(parent), element);
            if !is_read {
                self.tree.leave_unread(element);
            }
            return Ok(());
        }
        // JAVA-BUG(repeats-in-xml-without-an-index): right would be a path with the index of a repeat.
        let npath = format!("{path}/{}{}", path_prefix(node.ns.as_deref()), node.local());
        let name = if is_choice { node.local() } else { property.name() };
        if property.is_list() {
            fpath += &format!("[{count}]");
        }
        let mut element = Element::new(name, property.clone()).at(at.0, at.1, fpath);
        let mut usable = true;
        let stated = node.attr_ns(XSI_NS, "type").filter(|t| !t.is_empty());
        let by_attribute = is_choice && property.representation.type_attribute;
        if by_attribute {
            let default = extension(&property.definition.source, ext::DEFAULT_TYPE);
            match (stated, default) {
                (Some(stated), _) => {
                    let stated = stated.split_once(':').map_or(stated, |(_, local)| local);
                    element.type_name = Some(stated.into());
                    element.rare.explicit_type = Some(stated.into());
                }
                (None, Some(default)) => element.type_name = tree::value_text(default).map(str::to_string),
                (None, None) => {
                    self.structure(at, path, msg!("No_type_found_on_", node.local()));
                    usable = false;
                }
            }
        } else if is_choice {
            element.type_name = element.fhir_type(self.context)?;
        }
        let element = self.tree.add(Some(parent), element);
        self.check_element(id, element, &npath, by_attribute)?;
        if !usable {
            return Ok(());
        }
        match property.is_resource(self.context) {
            true => self.resource(&npath, id, element),
            false => self.children(&npath, id, element),
        }
    }

    /// Parses the resource inside `id`, such as the content of `contained`.
    fn resource(&mut self, path: &str, outer: xml::Id, element: Id) -> Result<()> {
        // JAVA-BUG(second-resource-in-one-contained): what follows the first element is lost. Right would be to report it.
        let inside = self.doc.child_elements(outer).next();
        let (id, name) = inside.map_or((outer, ""), |(id, node)| (id, node.local()));
        let was_refused = !self.catches();
        let found = if inside.is_some() { self.context.fetch_structure(&type_url(name), None) } else { None };
        let Some(sd) = found else {
            context::unless_refused(was_refused, self.context)?;
            // Java ends here. In JSON, both say it like this.
            let text = msg!("Contained_resource_does_not_appear_to_be_a_FHIR_resource_unknown_name_", name);
            return match self.catches() {
                true => {
                    self.log(self.start(id), path, "invalid", Severity::Fatal, text);
                    self.tree.leave_unread(element);
                    Ok(())
                }
                false if inside.is_none() => Err("Cannot invoke \"org.w3c.dom.Element.getLocalName()\" because \"res\" is null".into()),
                false => Err(text),
            };
        };
        let holder = self.tree[element].property.clone();
        let special = Special::from_property(&holder).ok_or_else(|| {
            format!("Unknown resource containing a native resource: {}", holder.definition.id)
        })?;
        let property = Property::root(sd).ok_or("Index 0 out of bounds for length 0")?;
        let e = &mut self.tree[element];
        e.property = Arc::new(property);
        e.special = Some(special);
        e.holder = Some(holder);
        e.type_name = Some(name.into());
        self.children(name, id, element)
    }
}

/// Converts a date from the format a definition says is used outside FHIR.
/// `None` for a blank text, which Java reads as a date without a value.
fn from_external_date(format: &str, value: &str) -> Result<Option<String>> {
    if format != "v3" && format != "YYYYMMDDHHMMSS.UUUU[+|-ZZzz]" {
        return Err(msg!("Unknown_Data_format_", format));
    }
    if value.chars().all(crate::fhirpath::text::is_whitespace) {
        return Ok(None);
    }
    Ok(Some(from_v3_date(value).unwrap_or_else(|| value.into())))
}

/// Converts an HL7 v3 date such as `20130202201303-0500`; `None` if the result is not valid.
fn from_v3_date(value: &str) -> Option<String> {
    let split = value.find(['+', '-', 'Z']).unwrap_or(value.len());
    let (digits, zone) = value.split_at(split);
    let mut date = String::new();
    for (i, c) in digits.chars().enumerate() {
        match i {
            4 | 6 => date.push('-'),
            8 => date.push('T'),
            10 | 12 => date.push(':'),
            _ => {}
        }
        date.push(c);
    }
    if date.len() == 13 {
        date += ":00";
    }
    if date.len() == 16 {
        date += ":00";
    }
    if date.len() > 10 {
        match zone.len() {
            5 => date += &format!("{}:{}", zone.get(..3)?, zone.get(3..)?),
            _ => date += zone,
        }
    }
    is_date_time(date.java_trim()).then_some(date)
}

/// Whether Java's `DateTimeType` can parse this.
fn is_date_time(s: &str) -> bool {
    let number = |from: usize, to: usize, low: i32, high: i32| {
        let n = s.get(from..to).and_then(|n| n.parse::<i32>().ok());
        n.filter(|n| (low..=high).contains(n))
    };
    let at = |i: usize, c: u8| s.as_bytes().get(i) == Some(&c);
    let Some(year) = number(0, 4, 0, 9999) else { return false };
    if s.len() == 4 {
        return true;
    }
    let Some(month) = number(5, 7, 1, 12).filter(|_| at(4, b'-')) else { return false };
    if s.len() == 7 {
        return true;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + leap as i32,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if number(8, 10, 1, days).is_none() || !at(7, b'-') {
        return false;
    }
    if s.len() == 10 {
        return true;
    }
    let hour = number(11, 13, 0, 23).is_some() && number(14, 16, 0, 59).is_some();
    if s.len() < 17 || !at(10, b'T') || !at(13, b':') || !hour {
        return false;
    }
    let zone = s[16..].find(['+', '-', 'Z']).map(|i| i + 16);
    let end = zone.unwrap_or(s.len());
    if let Some(zone) = zone {
        let z = &s[zone..];
        let offset = z.len() == 6
            && z.as_bytes()[3] == b':'
            && !z.starts_with('Z')
            && number(zone + 1, zone + 3, 0, 23).is_some()
            && number(zone + 4, zone + 6, 0, 59).is_some();
        if z[1..].contains(['+', '-', 'Z']) || !(z.starts_with('Z') || offset) {
            return false;
        }
    }
    if end == 16 {
        return true;
    }
    if !at(16, b':') || number(17, 19, 0, 60).is_none() {
        return false;
    }
    end <= 19 || (at(19, b'.') && number(20, end.min(23), 0, 999).is_some())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::json;
    use crate::package::Package;
    use crate::parse_json;

    const TOOLS: &str = "http://hl7.org/fhir/tools/StructureDefinition";

    /// Adds a definition. Each element is its path, type and other JSON.
    pub(crate) fn add_type(context: &mut Context, kind: &str, name: &str, elements: &[(&str, &str, &str)]) {
        let elements = elements.iter().map(|(path, code, more)| {
            let types: Vec<String> =
                code.split('|').map(|c| format!(r#"{{"code":"{c}"}}"#)).collect();
            let types = types.join(",");
            format!(r#"{{"id":"{path}","path":"{path}","max":"1","type":[{types}]{more}}}"#)
        });
        let elements: Vec<String> = elements.collect();
        let sd = format!(
            r#"{{"resourceType":"StructureDefinition","url":"{FHIR_SD}{name}","type":"{name}",
                "kind":"{kind}","derivation":"specialization",
                "snapshot":{{"element":[{{"id":"{name}","path":"{name}"}},{}]}}}}"#,
            elements.join(",")
        );
        context.add_resource(json::parse(&sd).unwrap()).unwrap();
    }

    /// A context with a few types.
    pub(crate) fn context() -> Context {
        let mut package = Package::default();
        package.info.version = "5.0.0".into();
        let mut context = Context::new(Arc::new(package));
        let mut add = |kind: &str, name: &str, elements: &[(&str, &str, &str)]| {
            add_type(&mut context, kind, name, elements);
        };
        let attribute = r#","representation":["xmlAttr"]"#;
        let dated = format!(
            r#"{attribute},"extension":[{{"url":"{TOOLS}/elementdefinition-date-format","valueString":"v3"}}]"#
        );
        for name in ["string", "code", "dateTime"] {
            let value = format!("{name}.value");
            add("primitive-type", name, &[(&value, "string", attribute)]);
        }
        add("complex-type", "Period", &[("Period.start", "dateTime", &dated)]);
        add("complex-type", "Narrative", &[
            ("Narrative.status", "code", ""),
            ("Narrative.div", "xhtml", ""),
        ]);
        let list = r#","base":{"path":"x","max":"*"}"#;
        let kind = format!(
            r#","extension":[
                {{"url":"{TOOLS}/type-specifier","extension":[
                    {{"url":"condition","valueString":"dated"}},{{"url":"type","valueCanonical":"Period"}}]}},
                {{"url":"{TOOLS}/type-specifier","extension":[
                    {{"url":"condition","valueString":"wrong"}},{{"url":"type","valueCanonical":"Nothing"}}]}}]"#
        );
        add("resource", "Thing", &[
            ("Thing.text", "Narrative", ""),
            ("Thing.contained", "Resource", list),
            ("Thing.name", "string", list),
            ("Thing.period", "Period", ""),
            ("Thing.value[x]", "string|Period", ""),
            ("Thing.kind", "Narrative", &kind),
        ]);
        context
    }

    fn parse_text(source: &str) -> (Tree, Vec<String>) {
        let context = context();
        let (tree, messages) = parse(&context, source.as_bytes(), Options::default()).unwrap();
        let shown = messages.iter().map(|m| {
            format!("[{},{}] {} {}", m.line, m.col, m.location.as_deref().unwrap_or(""), m.text)
        });
        (tree.unwrap_or_default(), shown.collect())
    }

    #[test]
    fn builds_the_tree() {
        let (tree, messages) = parse_text(
            "<Thing xmlns='http://hl7.org/fhir'>\n<!-- c --><name value='a'/><name value='b'/>\n\
            <period start='20130202201303-0500'/><valueString value='s'/>\
            <contained><Thing><name value='n'/></Thing></contained></Thing>",
        );
        assert_eq!(messages, [""; 0]);
        let (names, root) = (&tree.elements, &tree[0]);
        let shown: Vec<_> =
            root.children.iter().map(|c| (names[*c].path.as_str(), names[*c].index)).collect();
        assert_eq!(shown[..3], [
            ("Thing.name[0]", Some(0)),
            ("Thing.name[1]", Some(1)),
            ("Thing.period", None),
        ]);
        let name = &tree[root.children[0]];
        assert_eq!((name.value.as_deref(), &name.rare.comments), (Some("a"), &vec!["c".to_string()]));
        let start = &tree[tree[root.children[2]].children[0]];
        assert_eq!(start.value.as_deref(), Some("2013-02-02T20:13:03-05:00"));
        assert_eq!(tree[root.children[3]].type_name.as_deref(), Some("string"));
        let contained = &tree[root.children[4]];
        assert_eq!(contained.special, Some(Special::Contained));
        assert_eq!(tree[contained.children[0]].path, "Thing.contained[0].name[0]");
    }

    #[test]
    fn reports_structural_problems() {
        let (_, messages) = parse_text(
            "<Thing xmlns='http://hl7.org/fhir'>\n<name value='a' odd='1'/> stray\n<odd/><period/></Thing>",
        );
        assert_eq!(messages, [
            "[2,26] /f:Thing Text should not be present ('stray')",
            "[2,26] /f:Thing/f:name Undefined attribute '@odd' on name for type string",
            "[3,7] /f:Thing Undefined element 'odd' at /f:Thing",
            "[3,16] /f:Thing/f:period Element must have some content",
        ]);
        let (tree, messages) = parse_text("<Other xmlns='http://hl7.org/fhir'/>");
        assert!(tree.elements.is_empty() && messages[0].contains("http://hl7.org/fhir::Other"));
    }

    #[test]
    fn checks_the_header() {
        let version = |header: &str| {
            let mut messages = Vec::new();
            let version = check_header(header.as_bytes(), &mut messages);
            (version, messages.into_iter().map(|m| m.text).collect::<Vec<_>>())
        };
        assert_eq!(version("<a/>"), ("1.0".into(), vec![]));
        assert_eq!(version("<?xml version='1.1' encoding='utf-8'?>"), ("1.1".into(), vec![]));
        let invalid = "The XML encoding is invalid (must be UTF-8, not 'UTF-1')";
        let header = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>";
        assert_eq!(version(header), ("1.0".into(), vec![invalid.into()]));
        assert_eq!(version("text").0, "?xml-p2?");
    }

    #[test]
    fn narrative_is_the_same_from_xml_and_json() {
        let div = "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>x</p></div>";
        let (tree, _) =
            parse_text(&format!("<Thing xmlns='http://hl7.org/fhir'><text>{div}</text></Thing>"));
        let narrative = tree.child(1, "div").unwrap();
        assert_eq!(tree[narrative].primitive_value().as_deref(), Some(div));
        let escaped = div.replace('"', "\\\"");
        let source = format!(r#"{{"resourceType":"Thing","text":{{"div":"{escaped}"}}}}"#);
        let context = context();
        let (json, _) = parse_json::parse(&context, &source, Default::default()).unwrap();
        let json = json.unwrap();
        let other = json.child(1, "div").unwrap();
        assert_eq!(json[other].xhtml.as_ref().unwrap().compose(), div);
        assert_eq!(json[other].value, None);
    }

    #[test]
    fn type_specifiers_choose_the_type() {
        let context = context();
        let source = r#"{"resourceType":"Thing","kind":{"start":"2020"}}"#;
        let parse = |condition: Option<&parse_json::Condition>| {
            let options = parse_json::Options { condition, ..Default::default() };
            parse_json::parse(&context, source, options)
        };
        let (tree, messages) = parse(None).unwrap();
        assert!(messages[0].severity == Severity::Error && messages[0].text.contains("FHIRPath"), "never silently ignored");
        assert_eq!(tree.unwrap().unread.len(), 1);
        let (tree, messages) = parse(Some(&|_, _, test| Ok(test == "dated"))).unwrap();
        assert!(messages.is_empty());
        let tree = tree.unwrap();
        let kind = tree[1].fhir_type(&context).unwrap().unwrap();
        assert_eq!((kind, tree[2].name.as_str()), (format!("{FHIR_SD}Period"), "start"));
        let (_, messages) = parse(Some(&|_, _, test| Ok(test == "wrong"))).unwrap();
        assert_eq!(messages[0].text, "The Type specifier wrong specified an invalid type Nothing");
    }

    #[test]
    fn converts_v3_dates() {
        assert_eq!(from_v3_date("2000").as_deref(), Some("2000"));
        assert_eq!(from_v3_date("200004071430").as_deref(), Some("2000-04-07T14:30:00"));
        assert_eq!(from_v3_date("2000040714+0100").as_deref(), Some("2000-04-07T14:00:00+01:00"));
        assert_eq!(from_v3_date("20000231"), None);
        assert_eq!(from_external_date("v3", "nonsense").unwrap().as_deref(), Some("nonsense"));
        assert!(from_external_date("other", "2000").is_err());
    }
}
