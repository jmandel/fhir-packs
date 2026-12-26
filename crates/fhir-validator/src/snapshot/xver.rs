//! Extensions that stand for elements of other FHIR versions, such as
//! `http://hl7.org/fhir/5.0/StructureDefinition/extension-Patient.x` (`XVerExtensionManager`).

use crate::context::Context;
use crate::definitions::{type_url, StructureDefinition};
use crate::json::Node;
use crate::tree;
use crate::version;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    BadVersion,
    Unknown,
    /// The element exists in this version, so it needs no extension.
    Invalid,
    Valid,
    /// The element exists, but the published package has no extension for it.
    NotAllowed,
}

pub struct CrossVersion<'c> {
    pub(crate) context: &'c Context,
}

const PREFIX: &str = "http://hl7.org/fhir/";
const INFIX: &str = "/StructureDefinition/extension-";

/// The version and element path in a URL.
fn split(url: &str) -> Option<(&str, String)> {
    let rest = url.get(20..)?;
    let (version, path) = (rest.get(..3)?, rest.get(34..)?);
    Some((version, path.replace("%5Bx%5D", "[x]")))
}

fn find<'n>(paths: &'n Node, element: &str) -> Option<&'n Node> {
    paths.get(element).or_else(|| paths.get(&format!("{element}[x]")))
}

impl CrossVersion<'_> {
    /// Whether a URL has the form of a cross-version extension.
    pub fn matches(&self, url: &str) -> bool {
        if url.len() < 56 || !url.starts_with(PREFIX) || url.get(23..54) != Some(INFIX) {
            return false;
        }
        let version = url.as_bytes();
        version[20].is_ascii_digit() && version[21] == b'.' && version[22].is_ascii_digit()
    }

    pub fn status(&self, url: &str) -> Status {
        if url.len() < 54 {
            return Status::Invalid;
        }
        let Some((version, element)) = split(url) else { return Status::Invalid };
        if self.context.use_cross_version_packages {
            return self.packaged_status(url, version, &element);
        }
        let Some(paths) = self.context.cross_version_paths(version) else {
            return Status::BadVersion;
        };
        match find(&paths, &element) {
            None => Status::Unknown,
            Some(e) if e.get("elements").is_some() || e.get("types").is_some() => Status::Valid,
            Some(_) => Status::Invalid,
        }
    }

    fn packaged_status(&self, url: &str, version: &str, element: &str) -> Status {
        if version.parse::<f32>().is_err() {
            return Status::Invalid;
        }
        let name = |v: &str| match version::maj_min(v).as_deref() {
            Some("1.0") => Some("r2"),
            Some("1.4") => Some("r2b"),
            Some("3.0") => Some("r3"),
            Some("4.0") => Some("r4"),
            Some("4.3") => Some("r4b"),
            Some("5.0") => Some("r5"),
            Some("6.0") => Some("r6"),
            _ => None,
        };
        let (Some(other), Some(own)) = (name(version), name(&self.context.version)) else {
            return Status::BadVersion;
        };
        if !self.context.is_loaded(&format!("hl7.fhir.uv.xver-{other}.{own}#0.1.0")) {
            return Status::NotAllowed;
        }
        if self.context.structure_raw(url, None).is_some() {
            return Status::Valid;
        }
        let paths = self.context.cross_version_paths(version);
        match paths.is_some_and(|p| find(&p, element).is_some()) {
            true => Status::NotAllowed,
            false => Status::Unknown,
        }
    }

    /// The complete definition of an extension that stands for an element of another version.
    pub fn extension(&self, url: &str) -> Option<Arc<StructureDefinition>> {
        // JAVA-BUG(slip-in-a-cross-version-url): only the version and what follows the 54th character count, so that
        // `exetnsion-Patient.x` leads to a definition too. Right would be to ask for the whole form, as `matches` does.
        let sd = (self.status(url) == Status::Valid).then(|| self.definition(url)).flatten()?;
        Some(super::Session::new(self.context).with_snapshot(sd))
    }

    /// The version that a definition from here is for. One that comes from a package is like any other.
    pub fn version_of<'s>(&self, sd: &'s StructureDefinition) -> Option<&'s str> {
        sd.is_for_other_version.then(|| &sd.url[20..23])
    }

    /// The definition of an extension whose status is `Valid`, without a snapshot.
    pub fn definition(&self, url: &str) -> Option<Arc<StructureDefinition>> {
        if self.context.use_cross_version_packages {
            return self.context.structure_raw(url, None);
        }
        self.context.cross_version_definition(url, || self.make_definition(url))
    }

    fn make_definition(&self, url: &str) -> Option<StructureDefinition> {
        let url = url.replace("%5Bx%5D", "[x]");
        let (version, element) = split(&url)?;
        let paths = self.context.cross_version_paths(version)?;
        let source = find(&paths, &element)?;
        let mut elements = Vec::new();
        if source.get("modifier").and_then(Node::as_bool) == Some(true) {
            let root = [("path", tree::string("Extension")), ("isModifier", tree::boolean(true))];
            elements.push(tree::with(&root));
        }
        if source.get("types").is_some() {
            self.add_value(&mut elements, "Extension", &url, source);
        } else {
            for name in names(source, "elements") {
                self.add_nested(&mut elements, &paths, &element, name, "Extension.extension");
            }
            elements.push(url_element("Extension", &url));
            elements.push(prohibited("Extension.value[x]"));
        }
        let text = |s: &str| tree::string(s);
        let of = element.rsplit_once('.').map_or(element.as_str(), |(head, _)| head);
        let context = tree::with(&[("type", text("element")), ("expression", text(of))]);
        let node = tree::with(&[
            ("resourceType", text("StructureDefinition")),
            ("url", text(&url)),
            ("version", text(&self.context.version)),
            ("name", text(&format!("Extension-{version}-{element}"))),
            ("title", text(&format!("Extension Definition for {element} for Version {version}"))),
            ("status", text("active")),
            ("experimental", tree::boolean(false)),
            ("publisher", text("FHIR Project")),
            ("purpose", text("Defined so the validator can validate cross version extensions (see http://hl7.org/fhir/versions.html#extensions)")),
            ("fhirVersion", text(&self.context.version)),
            ("kind", text("complex-type")),
            ("abstract", tree::boolean(false)),
            ("context", tree::array(vec![context])),
            ("type", text("Extension")),
            ("baseDefinition", text("http://hl7.org/fhir/StructureDefinition/Extension")),
            ("derivation", text("constraint")),
            ("differential", tree::with(&[("element", tree::array(elements))])),
        ]);
        let mut made = StructureDefinition::read(node, None);
        made.is_for_other_version = true;
        Some(made)
    }

    fn add_value(&self, elements: &mut Vec<Node>, path: &str, url: &str, source: &Node) {
        elements.push(prohibited(&format!("{path}.extension")));
        elements.push(url_element(path, url));
        let mut value = tree::with(&[
            ("path", tree::string(&format!("{path}.value[x]"))),
            ("min", tree::number(1)),
        ]);
        let types: Vec<Node> = names(source, "types")
            .into_iter()
            .filter(|t| !t.starts_with('!'))
            .map(|t| self.type_node(t))
            .collect();
        if !types.is_empty() {
            tree::set(&mut value, "type", tree::array(types));
        }
        elements.push(value);
    }

    /// `Reference(Patient|Group)`, or a type alone. Java means to give the types of later versions another name up to
    /// STU3, but it compares "3.0" with "3.0.x", which do not match. So the snapshot cannot be made then.
    fn type_node(&self, text: &str) -> Node {
        // JAVA-BUG(later-types-in-stu3): types of later versions are to have another name up to STU3, but "3.0" is
        // compared with "3.0.x", which do not match. So the snapshot cannot be made. Right would be `uri` for canonical
        // and url, and so on.
        let (name, targets) = match text.split_once('(') {
            Some((name, rest)) => (name, rest.strip_suffix(')').unwrap_or(rest)),
            None => (text, ""),
        };
        let mut node = tree::with(&[("code", tree::string(name))]);
        if matches!(name, "canonical" | "Reference" | "CodeableReference") {
            let known = |t: &&str| self.context.resource_names().iter().any(|r| r == t);
            let targets = targets.split(['|', ',']).filter(|t| *t == "Any" || known(t));
            let targets = targets.map(|t| if t == "Any" { "Resource" } else { t });
            let targets = targets.map(|t| tree::Primitive::new(&type_url(t))).collect();
            tree::set_primitives(&mut node, "targetProfile", targets);
        }
        node
    }

    fn add_nested(
        &self,
        elements: &mut Vec<Node>,
        paths: &Node,
        parent: &str,
        name: &str,
        path: &str,
    ) {
        let element = format!("{parent}.{name}");
        let Some(source) = paths.get(&element) else { return };
        let slice = name.replace("[x]", "");
        let slice_node = [("path", tree::string(path)), ("sliceName", tree::string(&slice))];
        elements.push(tree::with(&slice_node));
        if source.get("types").is_some() {
            return self.add_value(elements, path, &slice, source);
        }
        if source.get("elements").is_some() {
            for name in names(source, "elements") {
                self.add_nested(elements, paths, &element, name, &format!("{path}.extension"));
            }
            elements.push(url_element(path, &slice));
            elements.push(prohibited(&format!("{path}.value[x]")));
            return;
        }
        // Another element says what this one has, or it is the same in the version that is used, where Java's validation ends
        // (`extension-with-a-part-that-has-not-changed`).
        elements.push(url_element(path, &slice));
    }
}

/// The names listed under a property, which is a list or a lone name.
fn names<'n>(node: &'n Node, property: &str) -> Vec<&'n str> {
    tree::texts(node, property)
}

fn url_element(path: &str, url: &str) -> Node {
    tree::with(&[("path", tree::string(&format!("{path}.url"))), ("fixedUri", tree::string(url))])
}

fn prohibited(path: &str) -> Node {
    tree::with(&[("path", tree::string(path)), ("max", tree::string("0"))])
}

