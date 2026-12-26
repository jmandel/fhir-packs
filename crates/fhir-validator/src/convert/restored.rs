//! Elements of later versions that a definition has as extensions, which Java's converters make elements again.
//! `restored` in `resources/conversions.txt` says where they look for which.

use super::steps::no_entry;
use crate::json::Node;
use crate::model;
use crate::tree::{self, Primitive};

const DATATYPE: &str = "http://hl7.org/fhir/tools/StructureDefinition/original-datatype";

/// Types with elements that an extension can have.
const TYPES: [&str; 23] = [
    "Address", "Age", "Annotation", "Attachment", "Availability", "CodeableReference", "ContactPoint", "Count", "Distance", "Duration", "ContactDetail", "DataRequirement", "Dosage", "Expression",
    "ExtendedContactDetail", "HumanName", "Money", "ParameterDefinition", "RelatedArtifact", "Signature", "TriggerDefinition", "UsageContext", "VirtualServiceDetail",
];

/// Those that R4 does not have.
// JAVA-BUG(value-of-a-codeable-reference): Java cannot convert values of these types, and of RatioRange, and does not
// use the profile.
const NEW: [&str; 4] = ["Availability", "CodeableReference", "ExtendedContactDetail", "VirtualServiceDetail"];

pub struct Restored {
    version: &'static str,
    name: &'static str,
    /// It is on the code itself, which the release of the definition does not have.
    is_code: bool,
    /// Java leaves it out.
    is_lost: bool,
    /// Java only takes a value, not the parts of one.
    is_whole: bool,
    /// It stops at those.
    is_stopping: bool,
    /// Java also takes it if the element is there: as another one in a list, else in its place.
    is_added: bool,
}

impl Restored {
    /// `5.0 title purpose kind! device? context* date- contact&`
    pub fn read(text: &'static str) -> impl Iterator<Item = Restored> {
        let (version, names) = text.split_once(' ').unwrap_or((text, ""));
        let marked = names.split(' ').map(|n| (n.trim_end_matches('&'), n.ends_with('&')));
        marked.map(move |(n, is_added)| Restored { is_added, version, name: n.trim_end_matches(['!', '-', '?', '*']), is_code: n.ends_with('!'), is_lost: n.ends_with('-'), is_whole: n.ends_with(['?', '*']), is_stopping: n.ends_with('*') })
    }

    pub fn is_for(&self, class: &str, path: &str, extension: &Node) -> bool {
        extension.str_at("url").is_some_and(|u| self.has_address(class, path, u))
    }

    /// Whether this is the address of the extension for it at a place in a type.
    fn has_address(&self, class: &str, path: &str, url: &str) -> bool {
        let Some(rest) = url.strip_prefix("http://hl7.org/fhir/") else { return false };
        if self.version == "5.0" && path.is_empty() && ["approvalDate", "lastReviewDate", "effectivePeriod"].contains(&self.name) {
            return rest.strip_prefix("StructureDefinition/resource-") == Some(self.name);
        }
        let place = rest.strip_prefix(self.version).and_then(|r| r.strip_prefix("/StructureDefinition/extension-")?.strip_prefix(class)?.strip_prefix('.'));
        let name = if path.is_empty() { place } else { place.and_then(|p| p.strip_prefix(path)?.strip_prefix('.')) };
        name == Some(self.name)
    }
}

/// Whether an object has any extensions that could become elements.
pub fn is_needed(node: &Node, all: &[Restored]) -> bool {
    !node.list("extension").is_empty() || all.iter().any(|r| r.is_code && node.get(&format!("_{}", r.name)).is_some())
}

/// Makes elements of the extensions of an object of a class. `of` and `path` are the type and the place where the
/// definition had it. The converter from R4 keeps what says the type of a part. Of a value without anything Java makes
/// an entry with which it cannot write the definition: that is what is returned.
pub fn restore(node: &mut Node, of: &str, path: &str, class: &str, all: &[Restored], keeps_type: bool) -> Result<Option<String>, String> {
    let mut unwritten = None;
    for r in all {
        let is_it = |e: &Node| r.is_for(of, path, e);
        if r.is_code {
            restore_code(node, r.name, &is_it);
            continue;
        }
        let found = take(node, &is_it);
        // If the element is there already, the extension is mostly a copy of it.
        if !found.is_empty() && !r.is_lost && (r.is_added || !has(node, class, r.name)) {
            remove_single(node, class, r.name);
            for mut extension in found {
                if keeps_type {
                    keep_type(&mut extension, &["ExtendedContactDetail"]);
                }
                if !r.is_whole || tree::choice(&extension, "value").is_some() {
                    set_from(node, class, r.name, extension, keeps_type)?;
                } else if r.is_stopping {
                    unwritten = Some(no_entry(model::element(class, r.name).and_then(|e| e.class()).unwrap_or_default()));
                }
            }
        }
    }
    Ok(unwritten)
}

/// Gives a code, or those in a list, the value that an extension on it has.
fn restore_code(node: &mut Node, name: &str, is_it: &dyn Fn(&Node) -> bool) {
    if node.get(&format!("_{name}")).is_none() {
        return;
    }
    let mut codes = tree::primitives(node, name);
    let mut is_changed = false;
    for code in &mut codes {
        let found = code.extra.as_mut().and_then(|extra| take(extra, is_it).into_iter().next());
        is_changed |= found.is_some();
        if let Some(text) = found.as_ref().and_then(|e| tree::choice(e, "value")).and_then(|c| c.value.and_then(Node::primitive_text)) {
            code.value = Some(tree::string(text));
        }
        code.extra = code.extra.take().filter(|e| !tree::is_empty(e));
    }
    match codes.pop() {
        Some(code) if is_changed && node.get(&format!("_{name}")).is_some_and(|e| e.as_array().is_none()) => {
            code.value.into_iter().for_each(|v| tree::set(node, name, v));
            match code.extra {
                Some(extra) => tree::set(node, &format!("_{name}"), extra),
                None => drop(tree::remove(node, &format!("_{name}"))),
            }
        }
        Some(code) if is_changed => {
            codes.push(code);
            tree::set_primitives(node, name, codes);
        }
        _ => {}
    }
}

/// Takes out some of the extensions.
fn take(node: &mut Node, is_it: &dyn Fn(&Node) -> bool) -> Vec<Node> {
    if !node.list("extension").iter().any(is_it) {
        return Vec::new();
    }
    let (found, others): (Vec<Node>, Vec<Node>) = tree::list_mut(node, "extension").drain(..).partition(is_it);
    if others.is_empty() {
        tree::remove(node, "extension");
    } else {
        *tree::list_mut(node, "extension") = others;
    }
    found
}

/// Takes out what is there, if that is not a list.
fn remove_single(node: &mut Node, class: &str, name: &str) {
    let Some(element) = model::element(class, name).filter(|e| !e.is_list) else { return };
    let name = if element.is_choice() { tree::choice(node, name).map(|c| c.property.to_string()) } else { Some(name.to_string()) };
    name.iter().for_each(|n| tree::remove_element(node, n));
}

fn has(node: &Node, class: &str, name: &str) -> bool {
    match model::element(class, name) {
        Some(e) if e.is_choice() => tree::choice(node, name).is_some(),
        _ => node.get(name).is_some() || node.get(&format!("_{name}")).is_some(),
    }
}

/// Sets an element to what an extension has: a value, the parts of a type that the version did not have, or those of
/// an element.
fn set_from(node: &mut Node, class: &str, name: &str, mut extension: Node, keeps_type: bool) -> Result<(), String> {
    let stated = take_datatype(&mut extension);
    if let Some(value) = tree::choice(&extension, "value") {
        let suffix = value.property["value".len()..].to_string();
        let mut value = tree::primitives(&extension, &format!("value{suffix}")).into_iter().next().unwrap_or_default();
        let inner = value.extra.as_mut().and_then(take_datatype);
        value.extra = value.extra.filter(|e| !tree::is_empty(e));
        let suffix = inner.map_or(suffix, |t| capital(&t));
        return set(node, class, name, &suffix, value);
    }
    let element = model::element(class, name).ok_or_else(|| format!("Attempt to make an invalid property '{name}' on type {class}"))?;
    let made = populate(&extension, stated.as_deref().or(element.class()).unwrap_or_default(), keeps_type)?;
    set(node, class, name, &stated.map_or(String::new(), |t| capital(&t)), Primitive { value: Some(made), extra: None })
}

/// An extension of R4 may state the type of its value, if R4 does not have it, and then has its elements as extensions.
pub fn state_type(node: &mut Node) {
    for name in ["extension", "modifierExtension"] {
        if node.list(name).is_empty() {
            continue;
        }
        for extension in tree::list_mut(node, name) {
            let stated = extension.list("extension").iter().find(|e| e.str_at("url") == Some(DATATYPE));
            let Some(kind) = stated.and_then(|e| tree::choice(e, "value")?.text()).map(str::to_string) else { continue };
            if tree::choice(extension, "value").is_some() || !TYPES.contains(&&*kind) {
                continue;
            }
            let mut source = extension.clone();
            take_datatype(&mut source);
            let Ok(value) = populate(&source, &kind, true) else { continue };
            let url = extension.get("url").cloned();
            *extension = tree::object();
            url.into_iter().for_each(|u| tree::set(extension, "url", u));
            tree::set(extension, &format!("value{kind}"), value);
        }
    }
}

/// Only `state_type` makes values of a type that R4 does not have, and what stated the type stays in some of them.
fn keep_type(extension: &mut Node, kinds: &[&str]) {
    let Some(kind) = tree::choice(extension, "value").map(|c| c.type_name.to_string()).filter(|k| kinds.contains(&&**k)) else { return };
    if let Some(value) = tree::get_mut(extension, &format!("value{kind}")) {
        tree::add_extension(value, tree::make_extension(DATATYPE, ("valueCode", tree::string(&kind))));
    }
}

/// The type that an extension names for its value, which is not part of that.
fn take_datatype(node: &mut Node) -> Option<String> {
    let name = node.list("extension").iter().find(|e| e.str_at("url") == Some(DATATYPE))?;
    let name = name.str_at("valueCode").or(name.str_at("valueString"))?.to_string();
    tree::list_mut(node, "extension").retain(|e| e.str_at("url") != Some(DATATYPE));
    if node.list("extension").is_empty() {
        tree::remove(node, "extension");
    }
    Some(name)
}

fn capital(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

fn set(node: &mut Node, class: &str, name: &str, suffix: &str, value: Primitive) -> Result<(), String> {
    let element = model::element(class, name).ok_or_else(|| format!("Attempt to set unknown property {name}"))?;
    let name = if element.is_choice() { format!("{name}{suffix}") } else { name.to_string() };
    if element.is_list {
        let mut all = tree::primitives(node, &name);
        all.push(value);
        tree::set_primitives(node, &name, all);
        return Ok(());
    }
    if let Some(v) = value.value {
        tree::set(node, &name, v);
    }
    if let Some(e) = value.extra {
        tree::set(node, &format!("_{name}"), e);
    }
    Ok(())
}

/// An object made of the extensions in one: those with a name as address are its elements.
pub fn populate(source: &Node, class: &str, keeps_type: bool) -> Result<Node, String> {
    let mut made = tree::object();
    if let Some(id) = source.str_at("id") {
        tree::set_text(&mut made, "id", id);
    }
    for part in source.list("extension") {
        let Some(url) = part.str_at("url").map(|u| u.strip_suffix("[x]").unwrap_or(u)) else { continue };
        if url.contains(':') {
            tree::list_mut(&mut made, "extension").push(part.clone());
        } else if url == "modifierExtension" {
            tree::list_mut(&mut made, "modifierExtension").extend(part.list("extension").iter().cloned());
        } else {
            // A choice of a type that the version did not have is named with it.
            let split = (1..url.len()).filter(|i| url.is_char_boundary(*i) && url[*i..].starts_with(char::is_uppercase));
            let choice = split.map(|i| &url[..i]).find(|n| model::element(class, n).is_some_and(model::Element::is_choice));
            let name = choice.unwrap_or(url);
            let mut part = part.clone();
            if keeps_type {
                keep_type(&mut part, &NEW);
            }
            set_from(&mut made, class, name, part, keeps_type)?;
        }
    }
    Ok(made)
}
