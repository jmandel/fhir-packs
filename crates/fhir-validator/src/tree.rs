//! Editing and comparing FHIR content held as JSON trees.
//!
//! A FHIR primitive is spread over two properties: the value under its name, and its id and
//! extensions under `_name`. "Element" functions here treat the pair as one thing.

use crate::json::{Array, Kind, Loc, Node, Object, Property};
use crate::resolution::Rule;

fn node(kind: Kind) -> Node {
    Node { kind, start: Loc::default(), end: Loc::default(), comments: Vec::new() }
}

pub fn object() -> Node {
    node(Kind::Object(Object::default()))
}

pub fn string(value: &str) -> Node {
    node(Kind::String(value.to_string()))
}

pub fn boolean(value: bool) -> Node {
    node(Kind::Boolean(value))
}

pub fn number(value: impl ToString) -> Node {
    node(Kind::Number(value.to_string()))
}

pub fn array(items: Vec<Node>) -> Node {
    node(Kind::Array(Array { items, ..Default::default() }))
}

/// An object with these properties.
pub fn with(props: &[(&str, Node)]) -> Node {
    let mut o = object();
    for (name, value) in props {
        set(&mut o, name, value.clone());
    }
    o
}

/// The items of an array.
pub fn items_mut(node: &mut Node) -> Option<&mut Vec<Node>> {
    match &mut node.kind {
        Kind::Array(a) => Some(&mut a.items),
        _ => None,
    }
}

/// The properties of an object.
pub fn props(node: &mut Node) -> Option<&mut Vec<Property>> {
    match &mut node.kind {
        Kind::Object(o) => Some(&mut o.props),
        _ => None,
    }
}

pub fn get_mut<'a>(node: &'a mut Node, name: &str) -> Option<&'a mut Node> {
    props(node)?.iter_mut().rev().find(|p| p.name == name).map(|p| &mut p.value)
}

/// Sets a property, keeping its place if it exists.
pub fn set(node: &mut Node, name: &str, value: Node) {
    if let Some(old) = get_mut(node, name) {
        *old = value;
    } else if let Some(props) = props(node) {
        props.push(Property {
            name: name.to_string(),
            value,
            no_comma: false,
            unquoted_name: false,
            unquoted_value: false,
        });
    }
}

pub fn remove(node: &mut Node, name: &str) -> Option<Node> {
    let props = props(node)?;
    let mut found = None;
    while let Some(i) = props.iter().rposition(|p| p.name == name) {
        let old = props.remove(i).value;
        found = found.or(Some(old));
    }
    found
}

pub fn rename(node: &mut Node, from: &str, to: &str) {
    for (from, to) in [(from.to_string(), to.to_string()), (format!("_{from}"), format!("_{to}"))] {
        if let Some(value) = remove(node, &from) {
            set(node, &to, value);
        }
    }
}

/// The items of a list, which is created if it does not exist.
pub fn list_mut<'a>(node: &'a mut Node, name: &str) -> &'a mut Vec<Node> {
    if !matches!(node.get(name).map(|n| &n.kind), Some(Kind::Array(_))) {
        set(node, name, array(Vec::new()));
    }
    match get_mut(node, name).map(|n| &mut n.kind) {
        Some(Kind::Array(a)) => {
            a.unquoted.clear();
            &mut a.items
        }
        _ => unreachable!("only used on objects"),
    }
}

/// The child object, which is created if it does not exist.
pub fn child_mut<'a>(node: &'a mut Node, name: &str) -> &'a mut Node {
    if node.get(name).is_none() {
        set(node, name, object());
    }
    get_mut(node, name).expect("just created")
}

/// Whether the node holds any content, as Java's `isEmpty` sees it.
pub fn is_empty(node: &Node) -> bool {
    match &node.kind {
        Kind::Object(o) => o.props.iter().all(|p| is_empty(&p.value)),
        Kind::Array(a) => a.items.iter().all(is_empty),
        Kind::Null => true,
        Kind::String(s) => s.is_empty(),
        _ => false,
    }
}

/// Whether an element is present, with a value or only extensions.
pub fn has(node: &Node, name: &str) -> bool {
    node.get(name).is_some_and(|n| !is_empty(n)) || extra(node, name).is_some_and(|n| !is_empty(n))
}

/// Whether a primitive or complex element has a value.
pub fn has_value(node: &Node, name: &str) -> bool {
    node.get(name).is_some_and(|n| !is_empty(n))
}

/// The `_name` companion of a primitive.
pub fn extra<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    // Names are short, and this is called for every comparison, so avoid building a string.
    let object = node.as_object()?;
    let matches = |p: &&Property| p.name.strip_prefix('_') == Some(name);
    object.props.iter().rev().find(matches).map(|p| &p.value)
}

/// Removes an element: value and extensions.
pub fn remove_element(node: &mut Node, name: &str) {
    remove(node, name);
    remove(node, &format!("_{name}"));
}

/// Replaces an element of `to` with the one in `from`, or removes it if `from` has none.
pub fn copy_element(from: &Node, to: &mut Node, name: &str) {
    let companion = format!("_{name}");
    for n in [name, &companion] {
        match from.get(n) {
            Some(v) => set(to, n, v.clone()),
            None => {
                remove(to, n);
            }
        }
    }
}

/// Sets the value of a primitive, keeping its extensions.
pub fn set_text(node: &mut Node, name: &str, value: &str) {
    set(node, name, string(value));
}

/// One item of a repeating primitive.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Primitive {
    pub value: Option<Node>,
    pub extra: Option<Node>,
}

impl Primitive {
    pub fn new(value: &str) -> Primitive {
        Primitive { value: Some(string(value)), extra: None }
    }

    pub fn text(&self) -> Option<&str> {
        self.value.as_ref()?.primitive_text()
    }

    /// The part that holds extensions, created if necessary.
    pub fn extra_mut(&mut self) -> &mut Node {
        self.extra.get_or_insert_with(object)
    }

    pub fn extension(&self, url: &str) -> Option<&Node> {
        extension(self.extra.as_ref()?, url)
    }

    /// The rule that it states for resolving it.
    pub fn rule(&self) -> Result<Rule, String> {
        self.extra.as_ref().map_or(Ok(Rule::Default), Rule::read)
    }
}

/// The items of a repeating primitive. A lone value is read as a list of one.
pub fn primitives(node: &Node, name: &str) -> Vec<Primitive> {
    fn items(n: Option<&Node>) -> Vec<Option<Node>> {
        match n.map(|n| &n.kind) {
            None => Vec::new(),
            Some(Kind::Array(a)) => {
                let present = |n: &Node| (!matches!(n.kind, Kind::Null)).then(|| n.clone());
                a.items.iter().map(present).collect()
            }
            Some(_) => vec![n.cloned()],
        }
    }
    let values = items(node.get(name));
    let extras = items(extra(node, name));
    let at = |list: &[Option<Node>], i: usize| list.get(i).cloned().flatten();
    (0..values.len().max(extras.len()))
        .map(|i| Primitive { value: at(&values, i), extra: at(&extras, i) })
        .collect()
}

pub fn null() -> Node {
    Node { kind: Kind::Null, ..object() }
}

pub fn set_primitives(node: &mut Node, name: &str, items: Vec<Primitive>) {
    remove_element(node, name);
    if items.is_empty() {
        return;
    }
    if items.iter().any(|i| i.extra.is_some()) {
        let extras = items.iter().map(|i| i.extra.clone().unwrap_or_else(null)).collect();
        set(node, &format!("_{name}"), array(extras));
    }
    set(node, name, array(items.into_iter().map(|i| i.value.unwrap_or_else(null)).collect()));
}

/// Texts of a repeating primitive.
pub fn texts<'a>(node: &'a Node, name: &str) -> Vec<&'a str> {
    match node.get(name).map(|n| (&n.kind, n)) {
        Some((Kind::Array(a), _)) => a.items.iter().filter_map(Node::primitive_text).collect(),
        Some((_, n)) => n.primitive_text().into_iter().collect(),
        None => Vec::new(),
    }
}

/// Equality of FHIR content: ignores positions, property order and empty content.
pub fn same(a: &Node, b: &Node) -> bool {
    match (&a.kind, &b.kind) {
        (Kind::Object(x), Kind::Object(y)) => {
            let covers = |x: &Object, y: &Object| {
                x.props.iter().all(|p| is_empty(&p.value) || y.get(&p.name).is_some())
            };
            covers(y, x)
                && x.props.iter().all(|p| match y.get(&p.name) {
                    Some(v) => same(&p.value, v),
                    None => is_empty(&p.value),
                })
        }
        (Kind::Array(x), Kind::Array(y)) => {
            x.items.len() == y.items.len() && x.items.iter().zip(&y.items).all(|(x, y)| same(x, y))
        }
        // Numbers read from XML or converted may be held as strings.
        _ => a.primitive_text() == b.primitive_text() && a.as_object().is_none() == b.as_object().is_none(),
    }
}

/// Whether an element (value and extensions) is the same in both nodes. Absent on both sides counts
/// as equal only if `allow_absent`.
pub fn same_element(a: &Node, b: &Node, name: &str, allow_absent: bool) -> bool {
    let (x, y) = (has(a, name), has(b, name));
    if !x && !y {
        return allow_absent;
    }
    let part = |x: Option<&Node>, y: Option<&Node>| match (x, y) {
        (Some(x), Some(y)) => same(x, y),
        (x, y) => x.is_none_or(is_empty) && y.is_none_or(is_empty),
    };
    x && y && part(a.get(name), b.get(name)) && part(extra(a, name), extra(b, name))
}

/// A `name[x]` element: the property that holds it and the FHIR type it has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice<'a> {
    pub property: &'a str,
    pub type_name: &'a str,
    /// Absent if there are only extensions.
    pub value: Option<&'a Node>,
    pub extra: Option<&'a Node>,
}

const PRIMITIVE_SUFFIXES: [(&str, &str); 21] = [
    ("Base64Binary", "base64Binary"), ("Boolean", "boolean"), ("Canonical", "canonical"),
    ("Code", "code"), ("Date", "date"), ("DateTime", "dateTime"), ("Decimal", "decimal"),
    ("Id", "id"), ("Instant", "instant"), ("Integer", "integer"), ("Integer64", "integer64"),
    ("Markdown", "markdown"), ("Oid", "oid"), ("PositiveInt", "positiveInt"),
    ("String", "string"), ("Time", "time"), ("UnsignedInt", "unsignedInt"), ("Uri", "uri"),
    ("Url", "url"), ("Uuid", "uuid"), ("Xhtml", "xhtml"),
];

/// The primitive type that is written so at the end of a name.
pub fn primitive(suffix: &str) -> Option<&'static str> {
    PRIMITIVE_SUFFIXES.iter().find(|(s, _)| *s == suffix).map(|(_, t)| *t)
}

impl<'a> Choice<'a> {
    pub fn is_primitive(&self) -> bool {
        PRIMITIVE_SUFFIXES.iter().any(|(_, t)| *t == self.type_name)
    }

    pub fn text(&self) -> Option<&'a str> {
        self.value?.primitive_text()
    }

    /// The same if its type is a kind of address, as Java's `getValueUriType` gives it.
    pub fn as_uri(&self) -> Result<&Choice<'a>, String> {
        match self.type_name {
            "uri" | "url" | "canonical" | "oid" | "uuid" => Ok(self),
            _ => Err(format!("Type mismatch: the type UriType was expected, but {} was encountered", self.java_class())),
        }
    }

    /// The Java class for its type.
    pub fn java_class(&self) -> String {
        let suffix = PRIMITIVE_SUFFIXES.iter().find(|(_, t)| *t == self.type_name);
        let class = suffix.map_or_else(|| self.type_name.to_string(), |(s, _)| format!("{s}Type"));
        format!("org.hl7.fhir.model.core.{class}")
    }

    /// Equality of type, value and extensions.
    pub fn same(&self, other: &Choice) -> bool {
        let part = |x: Option<&Node>, y: Option<&Node>| match (x, y) {
            (Some(x), Some(y)) => same(x, y),
            (x, y) => x.is_none_or(is_empty) && y.is_none_or(is_empty),
        };
        self.type_name == other.type_name && part(self.value, other.value) && part(self.extra, other.extra)
    }
}

/// The name of an element without the underscore of what a primitive has beside its value.
pub fn plain(name: &str) -> &str {
    name.strip_prefix('_').unwrap_or(name)
}

/// Finds `name[x]`, such as `fixedUri` for `fixed`.
pub fn choice<'a>(node: &'a Node, name: &str) -> Option<Choice<'a>> {
    choice_with(node, name, |value| !is_empty(value))
}

/// The same, but an empty text counts, which only R6 has: Java then has a value of that type.
pub fn stated_choice<'a>(node: &'a Node, name: &str) -> Option<Choice<'a>> {
    choice_with(node, name, |value| !is_empty(value) || value.as_str() == Some(""))
}

fn choice_with<'a>(node: &'a Node, name: &str, counts: impl Fn(&Node) -> bool) -> Option<Choice<'a>> {
    node.as_object()?.props.iter().find_map(|p| {
        let property = plain(&p.name);
        let suffix = property.strip_prefix(name).filter(|s| s.starts_with(char::is_uppercase) && counts(&p.value))?;
        Some(Choice {
            property,
            type_name: primitive(suffix).unwrap_or(suffix),
            value: node.get(property),
            extra: extra(node, property),
        })
    })
}

/// What Java calls a definition in messages: its title, or else its name, or else its type and URL.
pub fn present(kind: &str, url: &str, definition: Option<&Node>) -> String {
    let stated = ["title", "name"].iter().find_map(|n| definition.filter(|d| has(d, n)).map(|d| d.str_at(n).unwrap_or("null")));
    stated.map_or_else(|| format!("{kind}[{url}]"), str::to_string)
}

/// The value of an extension that has to be a canonical URL. Java fails on one of another type.
pub fn canonical_value(extension: &Node) -> Result<Option<&str>, String> {
    match choice(extension, "value") {
        None => Ok(None),
        Some(v) if v.type_name == "canonical" => Ok(v.text()),
        Some(v) => {
            Err(format!("Type mismatch: the type CanonicalType was expected, but {} was encountered", v.java_class()))
        }
    }
}

pub fn remove_choice(node: &mut Node, name: &str) {
    while let Some(property) = choice(node, name).map(|c| c.property.to_string()) {
        remove_element(node, &property);
    }
}

/// Replaces `name[x]` in `to` with the one in `from`, if it has one.
pub fn copy_choice(from: &Node, to: &mut Node, name: &str) {
    remove_choice(to, name);
    if let Some(property) = choice(from, name).map(|c| c.property.to_string()) {
        copy_element(from, to, &property);
    }
}

// Extensions, of a complex element or of a primitive's `_name` companion.

const USUAL: [&str; 1] = ["extension"];
/// With those that modify what the element means.
const ALL: [&str; 2] = ["extension", "modifierExtension"];

fn extensions_of<'a, 'u>(node: &'a Node, names: &'u [&str], url: &'u str) -> impl Iterator<Item = &'a Node> + use<'a, 'u> {
    names.iter().flat_map(|name| node.list(name)).filter(move |e| e.str_at("url") == Some(url))
}

pub fn extension<'a>(node: &'a Node, url: &str) -> Option<&'a Node> {
    node.list("extension").iter().find(|e| e.str_at("url") == Some(url))
}

/// The same for a part of a resource, where Java looks among the extensions that modify the element too.
pub fn extension_of_part<'a>(node: &'a Node, url: &str) -> Option<&'a Node> {
    extensions_of(node, &ALL, url).next()
}

/// All with this URL. For a part of a resource, those that modify it count too.
pub fn all_extensions<'a, 'u>(node: &'a Node, url: &'u str, is_part: bool) -> impl Iterator<Item = &'a Node> + use<'a, 'u> {
    extensions_of(node, if is_part { &ALL } else { &USUAL }, url)
}

/// Whether an extension is there, and be it one that modifies the element: Java's `hasExtension` looks at both, though what
/// then reads it mostly looks only among the usual ones.
pub fn has_extension(node: &Node, url: &str) -> bool {
    extensions_of(node, &ALL, url).next().is_some()
}

/// The primitive `value[x]` of a named extension.
pub fn extension_text<'a>(node: &'a Node, url: &str) -> Option<&'a str> {
    value_text(extension(node, url)?)
}

/// What Java says about an extension without a value that is asked for its text.
pub(crate) const WITHOUT_VALUE: &str =
    "Cannot invoke \"org.hl7.fhir.model.core.DataType.isPrimitive()\" because the return value of \"org.hl7.fhir.model.core.Extension.getValue()\" is null";

/// The text of the only extension with this URL, as Java's `getExtensionString` gives it: it fails if there are several, or
/// if the one has no value, or one with parts.
pub fn only_extension_text<'a>(node: &'a Node, url: &str) -> Result<Option<&'a str>, String> {
    text_of_only(node, &USUAL, url)
}

fn text_of_only<'a>(node: &'a Node, names: &[&str], url: &str) -> Result<Option<&'a str>, String> {
    let mut found = extensions_of(node, names, url);
    let Some(first) = found.next() else { return Ok(None) };
    if found.next().is_some() {
        return Err(format!("Multiple matching extensions found for extension '{url}'"));
    }
    match choice(first, "value") {
        Some(v) if v.value.is_some_and(|v| v.as_object().is_some()) => Err(format!("Extension '{url}' could not be converted to a string")),
        Some(v) => Ok(v.text()),
        None if value_text(first).is_some() => Ok(Some("")),
        // JAVA-BUG(extension-without-a-value-as-text): an extension without a value is asked for it. Right would be to
        // take it for one that is not there.
        None if crate::context::is_mended() => Ok(None),
        None => Err(WITHOUT_VALUE.into()),
    }
}

/// The same where an exception would end the validation: there an extension without a value is like none. Snapshots, value
/// sets and the types of a definition that is checked need the other one, since Java catches the exception then, and shows its text.
pub fn stated_extension_text<'a>(node: &'a Node, url: &str) -> Result<Option<&'a str>, String> {
    stated_text(node, &USUAL, url)
}

/// The same for a part of a resource, where Java looks among the extensions that modify the element too.
pub fn stated_extension_text_of_part<'a>(node: &'a Node, url: &str) -> Result<Option<&'a str>, String> {
    stated_text(node, &ALL, url)
}

fn stated_text<'a>(node: &'a Node, names: &[&str], url: &str) -> Result<Option<&'a str>, String> {
    let is_without_value = |e: &Node| choice(e, "value").is_none() && value_text(e).is_none();
    if only_one(node, names, url).is_ok_and(|e| e.is_some_and(is_without_value)) {
        return Ok(None);
    }
    text_of_only(node, names, url)
}

/// The only extension with this URL, as Java's `getExtensionByUrl` gives it.
pub fn only_extension<'a>(node: &'a Node, url: &str) -> Result<Option<&'a Node>, String> {
    only_one(node, &USUAL, url)
}

fn only_one<'a>(node: &'a Node, names: &[&str], url: &str) -> Result<Option<&'a Node>, String> {
    let mut found = extensions_of(node, names, url);
    match (found.next(), found.next()) {
        (_, Some(_)) => Err(format!("Url {url} must have only one match")),
        (first, None) => Ok(first),
    }
}

/// The text of an extension at the top of a definition, as Java's `readStringExtension` gives it: other types than these do
/// not count there.
pub fn text_at_top<'a>(extensions: &'a [Node], url: &str) -> Option<&'a str> {
    let value = choice(extensions.iter().find(|e| e.str_at("url") == Some(url))?, "value")?;
    let is_text = matches!(value.type_name, "string" | "code" | "markdown" | "uri" | "url" | "canonical" | "oid" | "uuid");
    let is_number = matches!(value.type_name, "integer" | "positiveInt" | "unsignedInt" | "integer64" | "decimal");
    value.text().filter(|_| is_text || is_number)
}


/// `stated_extension_text` for the first of several URLs that is there.
pub fn only_text_of<'a>(node: &'a Node, urls: &[&str]) -> Result<Option<&'a str>, String> {
    urls.iter().find(|u| has_extension(node, u)).map_or(Ok(None), |u| stated_extension_text(node, u))
}

/// The text of the simple value of an extension. An empty one is a text too: Java keeps it when it reads a definition
/// for R6, and loses it when it converts one of another version, as ours does.
pub fn value_text(extension: &Node) -> Option<&str> {
    if let Some(value) = choice(extension, "value") {
        return value.text();
    }
    let is_empty = |p: &Property| {
        let is_value = p.name.strip_prefix("value").is_some_and(|s| s.starts_with(char::is_uppercase));
        is_value && p.value.as_str() == Some("")
    };
    extension.as_object()?.props.iter().any(is_empty).then_some("")
}

/// Whether an extension with one of these URLs, the first that is there, is a `boolean` with the value true.
pub fn is_flagged(node: &Node, urls: &[&str]) -> bool {
    urls.iter().find_map(|u| extension(node, u)).is_some_and(is_true)
}

/// Whether an extension is a `boolean` with the value true. A text "true" does not count.
pub fn is_true(of: &Node) -> bool {
    choice(of, "value").is_some_and(|v| v.type_name == "boolean" && v.text() == Some("true"))
}

/// Removes the extensions that match. The list goes too when nothing is left.
pub fn remove_extensions(node: &mut Node, matches: impl Fn(&str) -> bool) {
    if node.get("extension").is_none() {
        return;
    }
    let list = list_mut(node, "extension");
    list.retain(|e| !matches(e.str_at("url").unwrap_or_default()));
    if list.is_empty() {
        remove(node, "extension");
    }
}

pub fn add_extension(node: &mut Node, extension: Node) {
    list_mut(node, "extension").push(extension);
}

/// An extension with one value, such as `("valueCode", string("x"))`.
pub fn make_extension(url: &str, value: (&str, Node)) -> Node {
    with(&[("url", string(url)), value])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn repeating_primitives_keep_their_extensions() {
        let mut n = parse(r#"{"p":["a",null],"_p":[null,{"id":"x"}]}"#).unwrap();
        let mut list = primitives(&n, "p");
        assert_eq!((list[0].text(), list[1].text()), (Some("a"), None));
        list.push(Primitive::new("b"));
        set_primitives(&mut n, "p", list.clone());
        assert_eq!(primitives(&n, "p"), list);
        assert_eq!(texts(&n, "p"), ["a", "b"]);
    }

    #[test]
    fn compares_content_not_layout() {
        let a = parse(r#"{"min":0,"x":{"b":1,"a":"t"},"e":[]}"#).unwrap();
        let b = parse(r#"{"x":{"a":"t","b":1},  "min":0}"#).unwrap();
        assert!(same(&a, &b) && same_element(&a, &b, "x", false));
        assert!(!same_element(&a, &b, "e", false) && same_element(&a, &b, "e", true));
        let c = parse(r#"{"x":{"a":"t","b":2},"min":0}"#).unwrap();
        assert!(!same(&a, &c));
    }

    #[test]
    fn finds_choices() {
        let n = parse(r#"{"fixedUri":"u","patternDate":"2020","_minValueInteger":{"id":"i"}}"#).unwrap();
        assert_eq!(choice(&n, "fixed").unwrap().type_name, "uri");
        assert_eq!(choice(&n, "pattern").unwrap().text(), Some("2020"));
        assert_eq!(choice(&n, "minValue").unwrap().value, None);
        assert!(choice(&n, "maxValue").is_none());
    }

    /// Java's `hasExtension` looks at modifier extensions too, everywhere; what reads one does so only for parts of a resource.
    #[test]
    fn modifier_extensions_count_as_extensions() {
        let node = parse(r#"{"extension":[{"url":"a","valueString":"1"}],"modifierExtension":[{"url":"a","valueString":"2"},{"url":"b","valueString":"3"}]}"#).unwrap();
        assert!(["a", "b"].iter().all(|url| has_extension(&node, url)) && !has_extension(&node, "c"));
        assert_eq!((extension_text(&node, "a"), extension_text(&node, "b")), (Some("1"), None));
        assert_eq!(stated_extension_text(&node, "a"), Ok(Some("1")));
        assert_eq!(stated_extension_text_of_part(&node, "b"), Ok(Some("3")));
        assert!(stated_extension_text_of_part(&node, "a").is_err());
        assert_eq!(only_extension(&node, "b"), Ok(None));
    }

    #[test]
    fn extensions_that_have_to_be_canonical() {
        let read = |v: &str| canonical_value(&crate::json::parse(v).unwrap()).map(|u| u.map(str::to_string));
        assert_eq!(read(r#"{"url":"x","valueCanonical":"y"}"#), Ok(Some("y".into())));
        assert_eq!(read(r#"{"url":"x"}"#), Ok(None));
        let refused = |v: &str| read(v).unwrap_err().rsplit("core.").next().unwrap().to_string();
        assert_eq!(refused(r#"{"valueUri":"y"}"#), "UriType was encountered");
        assert_eq!(refused(r#"{"valueCoding":{"code":"y"}}"#), "Coding was encountered");
    }
}
