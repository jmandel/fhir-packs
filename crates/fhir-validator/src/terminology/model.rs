//! CodeSystem and ValueSet, read into typed form from R5/R6-shaped JSON.

use crate::fhirpath::text::ParseNumber;
use crate::timezone::TimeZone;
use crate::tree;
use crate::fhirpath::temporal::{self, DateTime};
use crate::context::Resource;
use crate::json::{Array, Kind, Loc, Node, Object, Property as JsonProperty};
use crate::package::{PackageInfo, Unread};
pub use crate::resolution::Rule;
use crate::terminology::content::{self, Digest};
use crate::terminology::failure::Failure;
use crate::terminology::java;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

pub mod url {
    pub const ALTERNATE_USE: &str = "http://hl7.org/fhir/StructureDefinition/alternate-code-use";
    pub const ALTERNATE_STATUS: &str =
        "http://hl7.org/fhir/StructureDefinition/alternate-code-status";
    pub const CONCEPT_DEFINITION: &str =
        "http://hl7.org/fhir/StructureDefinition/valueset-concept-definition";
    pub const CONCEPT_PROPERTIES: &str = "http://hl7.org/fhir/concept-properties#";
    pub const EXPANSION_ISSUE: &str = "http://hl7.org/fhir/StructureDefinition/expansion-issue";
    pub const EXPANSION_PARAMETER: [&str; 2] = [
        "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter",
        "http://hl7.org/fhir/tools/StructureDefinition/valueset-expansion-parameter",
    ];
    pub const ISSUE_SERVER: &str =
        "http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-server";
    pub const MESSAGE_ID: &str =
        "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id";
    pub const RESERVED_CODE_SPACE: &str =
        "http://hl7.org/fhir/StructureDefinition/codesystem-reservedCodeSpace";
    pub const STANDARDS_STATUS: &str =
        "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status";
    pub const SUPPLEMENT_GLOBAL: &str =
        "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-global";
    pub const SUPPLEMENT_NEEDED: &str =
        "http://hl7.org/fhir/StructureDefinition/valueset-supplement";
    pub const SUPPLEMENT_TYPE: &str =
        "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type";
    pub const TOO_COSTLY: &str = "http://hl7.org/fhir/StructureDefinition/valueset-toocostly";
    pub const TX_ISSUE_TYPE: &str = "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type";
    pub const UNCLOSED: &str = "http://hl7.org/fhir/StructureDefinition/valueset-unclosed";
    pub const UNCLOSED_REASON: &str =
        "http://hl7.org/fhir/StructureDefinition/valueset-unclosed-reason";
    pub const VALUESET_DEPRECATED: &str =
        "http://hl7.org/fhir/StructureDefinition/valueset-deprecated";
    pub const VALUESET_SYSTEM: &str = "http://hl7.org/fhir/StructureDefinition/valueset-system";
}

// ---- building JSON

fn node(kind: Kind) -> Node {
    Node { kind, start: Loc::default(), end: Loc::default(), comments: Vec::new() }
}

pub fn string(s: impl Into<String>) -> Node {
    node(Kind::String(s.into()))
}

pub fn boolean(b: bool) -> Node {
    node(Kind::Boolean(b))
}

pub fn number(n: impl ToString) -> Node {
    node(Kind::Number(n.to_string()))
}

pub fn array(items: Vec<Node>) -> Node {
    let unquoted = vec![false; items.len()];
    node(Kind::Array(Array { items, unquoted, extra_comma: false }))
}

pub fn object<'a>(props: impl IntoIterator<Item = (&'a str, Node)>) -> Node {
    let mut result = node(Kind::Object(Object::default()));
    for (name, value) in props {
        set(&mut result, name, value);
    }
    result
}

/// Sets a property, replacing one of the same name.
pub fn set(target: &mut Node, name: &str, value: Node) {
    let Kind::Object(o) = &mut target.kind else { return };
    if let Some(p) = o.props.iter_mut().find(|p| p.name == name) {
        p.value = value;
        return;
    }
    o.props.push(JsonProperty {
        name: name.to_string(),
        value,
        no_comma: false,
        unquoted_name: false,
        unquoted_value: false,
    });
}

pub fn set_text(target: &mut Node, name: &str, value: Option<&str>) {
    if let Some(v) = value {
        set(target, name, string(v));
    }
}

/// Sets a list, unless it is empty.
pub fn set_list(target: &mut Node, name: &str, items: Vec<Node>) {
    if !items.is_empty() {
        set(target, name, array(items));
    }
}

pub fn remove(target: &mut Node, name: &str) {
    if let Kind::Object(o) = &mut target.kind {
        o.props.retain(|p| p.name != name && p.name.strip_prefix('_') != Some(name));
    }
}

// ---- values and extensions

/// A choice element: the type suffix of its property name, and its content.
#[derive(Debug, Clone)]
pub struct Value {
    /// `Code`, `Coding`, `String`, and so on.
    pub kind: String,
    pub node: Node,
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        self.kind == other.kind && same_content(&self.node, &other.node)
    }
}

/// Whether two nodes say the same, wherever they were read from.
pub fn same_content(a: &Node, b: &Node) -> bool {
    match (&a.kind, &b.kind) {
        (Kind::Object(a), Kind::Object(b)) => {
            let same = |p: &JsonProperty| b.get(&p.name).is_some_and(|v| same_content(&p.value, v));
            a.props.len() == b.props.len() && a.props.iter().all(same)
        }
        (Kind::Array(a), Kind::Array(b)) => {
            let mut pairs = a.items.iter().zip(&b.items);
            a.items.len() == b.items.len() && pairs.all(|(a, b)| same_content(a, b))
        }
        (a, b) => a == b,
    }
}

impl Value {
    pub fn new(kind: &str, node: Node) -> Value {
        Value { kind: kind.to_string(), node }
    }

    pub fn string(s: &str) -> Value {
        Value::new("String", string(s))
    }

    pub fn code(s: &str) -> Value {
        Value::new("Code", string(s))
    }

    pub fn uri(s: &str) -> Value {
        Value::new("Uri", string(s))
    }

    pub fn boolean(b: bool) -> Value {
        Value::new("Boolean", boolean(b))
    }

    pub fn integer(i: i64) -> Value {
        Value::new("Integer", number(i))
    }

    pub fn read(owner: &Node, prefix: &str) -> Option<Value> {
        let props = &owner.as_object()?.props;
        let p = props.iter().find(|p| {
            p.name.strip_prefix(prefix).is_some_and(|k| k.starts_with(|c: char| c.is_ascii_uppercase()))
        })?;
        Some(Value::new(&p.name[prefix.len()..], p.value.clone()))
    }

    /// Java's `primitiveValue()`.
    pub fn text(&self) -> Option<&str> {
        self.node.primitive_text()
    }

    pub fn is_primitive(&self) -> bool {
        self.node.as_object().is_none()
    }

    pub fn is_true(&self) -> bool {
        self.text() == Some("true")
    }

    pub fn coding(&self) -> Option<Coding> {
        (self.kind == "Coding").then(|| Coding::read(&self.node))
    }

    /// Adds this value to its owner, such as `valueCode`.
    pub fn write(&self, owner: &mut Node) {
        set(owner, &format!("value{}", self.kind), self.node.clone());
    }
}

pub fn extension<'a>(extensions: &'a [Node], url: &str) -> Option<&'a Node> {
    extensions.iter().find(|e| e.str_at("url") == Some(url))
}

pub fn extensions_with<'a>(extensions: &'a [Node], urls: &'a [&str]) -> impl Iterator<Item = &'a Node> {
    extensions.iter().filter(|e| e.str_at("url").is_some_and(|u| urls.contains(&u)))
}

pub fn extension_value(extension: &Node) -> Option<Value> {
    Value::read(extension, "value")
}

pub fn extension_text(extensions: &[Node], url: &str) -> Option<String> {
    extension_value(extension(extensions, url)?)?.text().map(str::to_string)
}

/// The primitive value of a part of a complex extension.
pub fn part(extension: &Node, name: &str) -> Option<Value> {
    extension_value(self::extension(extension.list("extension"), name)?)
}

pub fn make_extension(url: &str, value: &Value) -> Node {
    let mut e = object([("url", string(url))]);
    value.write(&mut e);
    e
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardsStatus {
    Draft,
    Normative,
    TrialUse,
    Informative,
    Deprecated,
    External,
    Withdrawn,
}

impl StandardsStatus {
    /// What the extension for it says on a definition as a whole.
    pub fn at_top(extensions: &[Node]) -> Result<Option<StandardsStatus>, String> {
        tree::text_at_top(extensions, url::STANDARDS_STATUS).map_or(Ok(None), StandardsStatus::of)
    }

    /// What the extension for it says on an element. Java refuses other codes.
    pub fn read(extensions: &[Node]) -> Result<Option<StandardsStatus>, String> {
        extension_text(extensions, url::STANDARDS_STATUS).map_or(Ok(None), |code| StandardsStatus::of(&code))
    }

    pub fn of(code: &str) -> Result<Option<StandardsStatus>, String> {
        use StandardsStatus::*;
        if code.is_empty() {
            return Ok(None);
        }
        Ok(Some(match code.to_lowercase().as_str() {
            "draft" => Draft,
            "normative" => Normative,
            "trial-use" | "trial_use" | "trial use" => TrialUse,
            "informative" => Informative,
            "deprecated" => Deprecated,
            "external" => External,
            "withdrawn" => Withdrawn,
            _ => return Err(format!("Incorrect Standards Status '{code}'")),
        }))
    }

    pub fn code(self) -> &'static str {
        match self {
            StandardsStatus::Draft => "draft",
            StandardsStatus::Normative => "normative",
            StandardsStatus::TrialUse => "trial-use",
            StandardsStatus::Informative => "informative",
            StandardsStatus::Deprecated => "deprecated",
            StandardsStatus::External => "external",
            StandardsStatus::Withdrawn => "withdrawn",
        }
    }
}

// ---- codings

#[derive(Debug, Clone, Default)]
pub struct Coding {
    pub system: Option<String>,
    pub version: Option<String>,
    pub code: Option<String>,
    pub display: Option<String>,
    /// The element as given, if it has more than the fields above.
    pub node: Option<Node>,
    /// Java marks a coding when it reports that it has no system, so as to report it only once.
    pub reported: bool,
    /// The code with the spaces around it, if it is without them in Java's copy. What an older version of FHIR gets is made
    /// from the text as written.
    pub written: Option<String>,
    /// Whether there is an element for the code, but with only an id or extensions. Java then takes it that there is a code.
    pub hollow_code: bool,
    /// A concept can have very many.
    pub copied: crate::budget::Copied,
}

fn text(n: &Node, name: &str) -> Option<String> {
    n.get(name)?.primitive_text().filter(|s| !s.is_empty()).map(str::to_string)
}

impl Coding {
    pub fn new(system: Option<&str>, version: Option<&str>, code: Option<&str>) -> Coding {
        let own = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_string);
        Coding { system: own(system), version: own(version), code: own(code), ..Coding::default() }
    }

    pub fn with_written(self, written: Option<String>) -> Coding {
        Coding { written, ..self }
    }

    pub fn with_hollow_code(self, hollow_code: bool) -> Coding {
        Coding { hollow_code, ..self }
    }

    pub fn with_display(mut self, display: Option<&str>) -> Coding {
        self.display = display.filter(|s| !s.is_empty()).map(str::to_string);
        self
    }

    pub fn read(n: &Node) -> Coding {
        let props = n.as_object().map_or(&[][..], |o| &o.props);
        let plain = |p: &JsonProperty| matches!(&*p.name, "system" | "version" | "code" | "display");
        Coding {
            system: text(n, "system"),
            version: text(n, "version"),
            code: text(n, "code"),
            display: text(n, "display"),
            node: props.iter().any(|p| !plain(p)).then(|| n.clone()),
            reported: false,
            written: None,
            hollow_code: false,
            copied: crate::budget::Copied,
        }
    }

    pub fn to_node(&self) -> Node {
        let mut n = self.node.clone().unwrap_or_else(|| object([]));
        for (name, value) in [
            ("system", &self.system),
            ("version", &self.version),
            ("code", &self.code),
            ("display", &self.display),
        ] {
            // One without text is not written.
            match value.as_ref().filter(|v| !v.is_empty()) {
                Some(v) => set(&mut n, name, string(v)),
                None => remove(&mut n, name),
            }
        }
        n
    }

    /// As a server gets it, which may need the form of an older version of FHIR.
    pub fn to_send(&self, is_converted: bool) -> Node {
        let mut n = self.to_node();
        if let Some(code) = self.written.as_ref().filter(|_| is_converted) {
            set(&mut n, "code", string(code));
        }
        n
    }

    pub fn is_empty(&self) -> bool {
        self.to_node().as_object().is_none_or(|o| o.props.is_empty())
    }

    pub fn has_display(&self) -> bool {
        self.display.is_some()
    }
}

impl Coding {
    /// The coding as Java shows it, which has `null` for an element without a value.
    pub fn with_nulls(&self, node: &Node) -> Coding {
        let mut shown = self.clone();
        let parts = [
            ("system", &mut shown.system),
            ("version", &mut shown.version),
            ("code", &mut shown.code),
            ("display", &mut shown.display),
        ];
        for (name, part) in parts {
            if part.is_none() && is_blank(node, name) {
                *part = Some("null".into());
            } else if part.is_none() && name == "code" && node.str_at(name) == Some("") {
                *part = Some(String::new());
            }
        }
        shown
    }
}

impl std::fmt::Display for Coding {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.system.as_deref().unwrap_or(""))?;
        if let Some(v) = &self.version {
            write!(f, "|{v}")?;
        }
        write!(f, "#{}", self.code.as_deref().unwrap_or("null"))?;
        match &self.display {
            Some(d) => write!(f, " ('{d}')"),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Default)]
pub struct CodeableConcept {
    pub codings: Vec<Coding>,
    pub text: Option<String>,
    /// The element as given, if it has more than the fields above.
    pub node: Option<Node>,
    /// What was asked about it, as Java's cache knows the question, and the answers.
    pub asked: Vec<(String, super::ValidationResult)>,
}

impl Clone for CodeableConcept {
    fn clone(&self) -> CodeableConcept {
        let codings = crate::budget::copy(&self.codings);
        CodeableConcept { codings, text: self.text.clone(), node: self.node.clone(), asked: self.asked.clone() }
    }
}

impl CodeableConcept {
    pub fn new(codings: Vec<Coding>, text: Option<String>) -> CodeableConcept {
        CodeableConcept { codings, text, ..Default::default() }
    }

    pub fn read(n: &Node) -> CodeableConcept {
        let props = n.as_object().map_or(&[][..], |o| &o.props);
        CodeableConcept {
            codings: n.list("coding").iter().map(Coding::read).collect(),
            text: text(n, "text"),
            node: props.iter().any(|p| !matches!(&*p.name, "coding" | "text")).then(|| n.clone()),
            asked: Vec::new(),
        }
    }

    pub fn to_node(&self) -> Node {
        let mut n = self.node.clone().unwrap_or_else(|| object([]));
        remove(&mut n, "coding");
        set_list(&mut n, "coding", crate::budget::collect(self.codings.iter().map(Coding::to_node)));
        set_text(&mut n, "text", self.text.as_deref());
        n
    }

    pub fn to_send(&self, is_converted: bool) -> Node {
        let mut n = self.to_node();
        set_list(&mut n, "coding", crate::budget::collect(self.codings.iter().map(|c| c.to_send(is_converted))));
        n
    }

    pub fn is_empty(&self) -> bool {
        self.codings.is_empty() && self.text.is_none() && self.node.is_none()
    }
}

// ---- modifier extensions

/// Where a modifier extension was found, and its URLs.
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub path: String,
    pub urls: String,
}

const RULES_UNDERSTOOD: &str =
    "https://hl7.org/fhir/implicit-rules/omitted-mandatory-interversion-code";

/// The resource's implicit rules, unless they are understood.
pub fn unknown_rules(resource: &Node) -> Option<&str> {
    resource.str_at("implicitRules").filter(|r| *r != RULES_UNDERSTOOD)
}

pub fn find_modifier(n: &Node, path: &str) -> Option<Modifier> {
    match &n.kind {
        Kind::Object(o) => {
            let mut urls: Vec<&str> = Vec::new();
            for m in n.list("modifierExtension") {
                let url = m.str_at("url").unwrap_or("null");
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
            if !urls.is_empty() {
                return Some(Modifier { path: path.to_string(), urls: urls.join(", ") });
            }
            let skip = |name: &str| name == "extension" || name.starts_with('_');
            o.props.iter().filter(|p| !skip(&p.name)).find_map(|p| {
                find_modifier(&p.value, &format!("{path}.{}", p.name))
            })
        }
        Kind::Array(a) => a
            .items
            .iter()
            .enumerate()
            .filter(|(_, n)| n.as_object().is_some())
            .find_map(|(i, n)| find_modifier(n, &format!("{path}[{i}]"))),
        _ => None,
    }
}

// ---- code systems

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    NotPresent,
    Example,
    Fragment,
    Complete,
    Supplement,
}

impl Content {
    pub fn read(code: Option<&str>) -> Option<Content> {
        Some(match code? {
            "not-present" => Content::NotPresent,
            "example" => Content::Example,
            "fragment" => Content::Fragment,
            "complete" => Content::Complete,
            "supplement" => Content::Supplement,
            _ => return None,
        })
    }

    pub fn code(self) -> &'static str {
        match self {
            Content::NotPresent => "not-present",
            Content::Example => "example",
            Content::Fragment => "fragment",
            Content::Complete => "complete",
            Content::Supplement => "supplement",
        }
    }
}

/// Text for a concept in some language or for some use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Designation {
    pub language: Option<String>,
    pub usage: Option<Use>,
    pub additional: Vec<Use>,
    pub value: Option<String>,
    pub extensions: Vec<Node>,
    /// From a supplement that does not say what language it is in.
    pub unknown_language: bool,
}

/// The use of a designation. The element is kept as given.
#[derive(Debug, Clone)]
pub struct Use(pub Node);

impl PartialEq for Use {
    fn eq(&self, other: &Use) -> bool {
        same_content(&self.0, &other.0)
    }
}

impl Use {
    pub fn new(system: &str, code: &str) -> Use {
        Use(object([("system", string(system)), ("code", string(code))]))
    }

    pub fn system(&self) -> Option<&str> {
        self.0.str_at("system")
    }

    pub fn code(&self) -> Option<&str> {
        self.0.str_at("code")
    }

    pub fn is(&self, system: &str, code: &str) -> bool {
        self.system() == Some(system) && self.code() == Some(code)
    }
}

impl Designation {
    pub fn read(n: &Node) -> Designation {
        Designation {
            language: text(n, "language"),
            usage: n.get("use").cloned().map(Use),
            additional: n.list("additionalUse").iter().cloned().map(Use).collect(),
            value: text(n, "value"),
            extensions: n.list("extension").to_vec(),
            unknown_language: false,
        }
    }

    pub fn to_node(&self) -> Node {
        let mut n = object([]);
        set_list(&mut n, "extension", self.extensions.clone());
        set_text(&mut n, "language", self.language.as_deref());
        if let Some(u) = &self.usage {
            set(&mut n, "use", u.0.clone());
        }
        set_list(&mut n, "additionalUse", self.additional.iter().map(|a| a.0.clone()).collect());
        set_text(&mut n, "value", self.value.as_deref());
        n
    }
}

/// A property of a concept, in a code system or an expansion.
#[derive(Debug, Clone, PartialEq)]
pub struct ConceptProperty {
    pub code: Option<String>,
    pub value: Option<Value>,
    pub extensions: Vec<Node>,
}

impl ConceptProperty {
    pub fn new(code: &str, value: Value) -> ConceptProperty {
        ConceptProperty { code: Some(code.into()), value: Some(value), extensions: Vec::new() }
    }

    pub fn read(n: &Node) -> ConceptProperty {
        ConceptProperty {
            code: n.str_at("code").map(str::to_string),
            value: Value::read(n, "value"),
            extensions: n.list("extension").to_vec(),
        }
    }

    pub fn to_node(&self) -> Node {
        let mut n = object([]);
        set_list(&mut n, "extension", self.extensions.clone());
        set_text(&mut n, "code", self.code.as_deref());
        if let Some(v) = &self.value {
            v.write(&mut n);
        }
        n
    }

    pub fn text(&self) -> Option<&str> {
        self.value.as_ref()?.text()
    }

    pub fn is(&self, code: &str) -> bool {
        self.code.as_deref() == Some(code)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Concept {
    pub code: Option<String>,
    /// There is an element for the code, without a value.
    pub code_is_blank: bool,
    pub display: Option<String>,
    /// There is an element for the display, without a value.
    pub display_is_blank: bool,
    pub definition: Option<String>,
    pub designations: Vec<Designation>,
    pub properties: Vec<ConceptProperty>,
    pub extensions: Vec<Node>,
    /// Positions of nested concepts in the code system.
    pub children: Vec<usize>,
    /// Concepts that name this one as their parent in a property.
    pub linked: Vec<usize>,
    /// Where the display of a code in a reserved code space came from.
    pub reserved: Option<ReservedDisplay>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservedDisplay {
    /// The code space's placeholder.
    Default,
    /// A global supplement, as if the code system defined it.
    Global,
    /// A supplement that was asked for, so not the only correct display.
    Referenced,
}

impl Concept {
    pub fn new(code: &str) -> Concept {
        Concept { code: Some(code.to_string()), ..Concept::default() }
    }

    pub fn property(&self, code: &str) -> Option<&ConceptProperty> {
        self.properties.iter().find(|p| p.is(code))
    }
}

pub const NO_FLAG: &str = "Cannot invoke \"java.lang.Boolean.booleanValue()\" because the return value of \"org.hl7.fhir.model.core.BooleanType.getValue()\" is null";

const PROPERTY_WITHOUT_A_CODE: &str = "Cannot invoke \"String.equalsIgnoreCase(String)\" because the return value of \"org.hl7.fhir.model.core.CodeSystem$PropertyComponent.getCode()\" is null";

/// The same where Java looks for the one that a filter names.
const FILTER_PROPERTY_WITHOUT_A_CODE: &str = "Cannot invoke \"String.equals(Object)\" because the return value of \"org.hl7.fhir.model.core.CodeSystem$PropertyComponent.getCode()\" is null";

/// A property a code system or an expansion declares.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PropertyDefinition {
    pub code: Option<String>,
    pub uri: Option<String>,
}

impl PropertyDefinition {
    fn read(n: &Node) -> PropertyDefinition {
        // An empty code, which only R6 has, is one that Java can compare.
        PropertyDefinition { code: n.str_at("code").map(str::to_string), uri: text(n, "uri") }
    }
}

/// Fields shared by the canonical resources used here.
#[derive(Debug, Clone, Default)]
pub struct Canonical {
    pub resource_type: &'static str,
    pub url: Option<String>,
    pub version: Option<String>,
    pub id: Option<String>,
    pub language: Option<String>,
    pub status: Option<String>,
    pub experimental: bool,
    /// There is an element for the version, without a value.
    pub version_is_blank: bool,
    /// There is an element for `experimental`, without a value.
    pub experimental_is_blank: bool,
    pub extensions: Vec<Node>,
    pub modifier_extensions: Vec<Node>,
    pub package: Option<Arc<PackageInfo>>,
}

/// Whether a value is missing where there is something else, such as an extension: Java has an element then.
fn is_blank(n: &Node, name: &str) -> bool {
    n.get(name).is_none() && n.get(&format!("_{name}")).is_some()
}

impl Canonical {
    pub fn read(resource_type: &'static str, n: &Node, package: Option<Arc<PackageInfo>>) -> Canonical {
        Canonical {
            resource_type,
            url: text(n, "url"),
            version: text(n, "version"),
            version_is_blank: is_blank(n, "version"),
            id: text(n, "id"),
            language: text(n, "language"),
            status: text(n, "status"),
            experimental: n.get("experimental").and_then(Node::as_bool) == Some(true),
            experimental_is_blank: is_blank(n, "experimental"),
            extensions: n.list("extension").to_vec(),
            modifier_extensions: n.list("modifierExtension").to_vec(),
            package,
        }
    }

    /// Fails as Java does if the element has no value, but only extensions.
    pub fn is_experimental(&self) -> Result<bool, String> {
        match self.experimental_is_blank {
            true => Err(NO_FLAG.into()),
            false => Ok(self.experimental),
        }
    }

    pub fn versioned_url(&self) -> String {
        versioned(self.url.as_deref().unwrap_or("null"), self.version.as_deref().or(self.version_is_blank.then_some("null")))
    }

    pub fn standards_status(&self) -> Result<Option<StandardsStatus>, String> {
        StandardsStatus::at_top(&self.extensions)
    }

    pub fn is_draft(&self) -> Result<bool, String> {
        Ok(self.status.as_deref() == Some("draft") || self.standards_status()? == Some(StandardsStatus::Draft))
    }
}

/// The same for a definition as it was read. A version without a text counts, if there is something else, and an empty
/// text does not.
pub fn versioned_url(n: &Node) -> String {
    let null = || is_blank(n, "version").then(|| "null".to_string());
    versioned(n.str_at("url").unwrap_or("null"), text(n, "version").or_else(null).as_deref())
}

pub fn versioned(url: &str, version: Option<&str>) -> String {
    match version {
        Some(v) => format!("{url}|{v}"),
        None => url.to_string(),
    }
}

/// How the versions of a code system are ordered and matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionAlgorithm {
    #[default]
    Unknown,
    SemVer,
    Integer,
    Text,
}

impl VersionAlgorithm {
    pub fn guess(version: &str) -> VersionAlgorithm {
        if crate::version::is_semver_with_wildcards(version) {
            VersionAlgorithm::SemVer
        } else {
            VersionAlgorithm::Text
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct CodeIndex {
    codes: HashMap<String, usize>,
    /// Codes and alternate codes, first occurrence of either.
    all: HashMap<String, usize>,
    folded: HashMap<String, usize>,
    folded_all: HashMap<String, usize>,
    without_code: Option<usize>,
    blank_code: Option<usize>,
}

/// What a concept takes, about.
pub const CONCEPT_SIZE: usize = 600;

/// The concepts of a code system. Those of a large one from a package are read when somebody looks at them for the first time:
/// whoever only asks for its version or status does not need them.
#[derive(Debug, Default)]
pub struct Concepts {
    read: OnceLock<Listed>,
    unread: Option<Unread>,
}

#[derive(Debug, Default)]
struct Listed {
    /// In document order.
    all: Vec<Concept>,
    roots: Vec<usize>,
}

impl Concepts {
    fn new(all: Vec<Concept>, roots: Vec<usize>) -> Concepts {
        Concepts { read: OnceLock::from(Listed { all, roots }), unread: None }
    }

    fn listed(&self) -> &Listed {
        if let Some(l) = self.read.get() {
            return l;
        }
        let Some(unread) = &self.unread else { return self.read.get_or_init(Listed::default) };
        // Others may wait for it.
        crate::budget::apart(|| {
            self.read.get_or_init(|| {
                let whole = CodeSystem::read(&Resource { node: Arc::new(unread.read()), package: None });
                unread.count(whole.concepts.len() * CONCEPT_SIZE);
                whole.concepts.read.into_inner().unwrap_or_default()
            })
        })
    }

    fn listed_mut(&mut self) -> &mut Listed {
        self.listed();
        self.read.get_mut().expect("read above")
    }

    /// How many there are, or none if they have not been read.
    pub fn count_read(&self) -> usize {
        self.read.get().map_or(0, |l| l.all.len())
    }
}

impl std::ops::Deref for Concepts {
    type Target = Vec<Concept>;

    fn deref(&self) -> &Vec<Concept> {
        &self.listed().all
    }
}

impl std::ops::DerefMut for Concepts {
    fn deref_mut(&mut self) -> &mut Vec<Concept> {
        &mut self.listed_mut().all
    }
}

#[derive(Debug, Default)]
pub struct CodeSystem {
    pub meta: Canonical,
    /// Without the concepts if they are not read yet: see [`CodeSystem::whole`].
    pub node: Option<Arc<Node>>,
    pub content: Option<Content>,
    /// What this supplements. Empty if there is an element for it with only an id or extensions.
    pub supplements: Option<String>,
    pub case_sensitive: Option<bool>,
    /// There is an element for it without a value.
    pub case_is_blank: bool,
    pub version_needed: bool,
    pub version_algorithm: VersionAlgorithm,
    pub hierarchy_meaning: Option<String>,
    pub properties: Vec<PropertyDefinition>,
    /// All concepts, in document order.
    pub concepts: Concepts,
    /// Any absolute URL is a valid code.
    pub any_uri: bool,
    /// Supplements merged into this code system, and the code system before that.
    pub merged: Vec<Arc<CodeSystem>>,
    pub base: Option<Arc<CodeSystem>>,
    /// Where the whole of it is, if `node` is not.
    pub(super) unread: Option<Unread>,
    /// Read from a terminology server, so not to be sent back to it.
    pub from_server: bool,
    pub(super) index: OnceLock<CodeIndex>,
    pub(super) modifier: OnceLock<Option<Modifier>>,
}

impl CodeSystem {
    pub fn read(resource: &Resource) -> CodeSystem {
        let n = &*resource.node;
        let algorithm = Value::read(n, "versionAlgorithm");
        let algorithm = algorithm.and_then(|v| match v.coding() {
            Some(c) => c.code,
            None => v.text().map(str::to_string),
        });
        let mut cs = CodeSystem {
            meta: Canonical::read("CodeSystem", n, resource.package.clone()),
            node: Some(resource.node.clone()),
            content: Content::read(n.str_at("content")),
            supplements: text(n, "supplements")
                .or_else(|| n.get("_supplements").is_some_and(|s| !tree::is_empty(s)).then(String::new)),
            case_sensitive: n.get("caseSensitive").and_then(Node::as_bool),
            case_is_blank: is_blank(n, "caseSensitive"),
            version_needed: n.get("versionNeeded").and_then(Node::as_bool) == Some(true),
            version_algorithm: match algorithm.as_deref() {
                Some("semver") => VersionAlgorithm::SemVer,
                Some("integer") => VersionAlgorithm::Integer,
                Some("alpha" | "date" | "natural") => VersionAlgorithm::Text,
                _ => VersionAlgorithm::Unknown,
            },
            hierarchy_meaning: text(n, "hierarchyMeaning"),
            properties: n.list("property").iter().map(PropertyDefinition::read).collect(),
            ..CodeSystem::default()
        };
        let roots = cs.read_concepts(n.list("concept"));
        cs.concepts.listed_mut().roots = roots;
        cs.link_concepts();
        cs
    }

    /// The same for one whose concepts may be left out of the resource.
    pub fn read_part(resource: &Resource, unread: Option<Unread>) -> CodeSystem {
        let cs = CodeSystem::read(resource);
        match unread {
            Some(u) => CodeSystem { concepts: Concepts { read: OnceLock::new(), unread: Some(u.clone()) }, unread: Some(u), ..cs },
            None => cs,
        }
    }

    /// All of the resource, as it is sent to a server.
    pub fn whole(&self) -> Option<Arc<Node>> {
        self.unread.as_ref().map(Unread::whole).or_else(|| self.node.clone())
    }

    /// The concepts that are in no other one.
    pub fn roots(&self) -> &[usize] {
        &self.concepts.listed().roots
    }

    fn read_concepts(&mut self, list: &[Node]) -> Vec<usize> {
        let mut positions = Vec::with_capacity(list.len());
        for n in list {
            let i = self.concepts.len();
            self.concepts.push(Concept {
                // An empty code, which only R6 has, is one like others.
                code: n.str_at("code").map(str::to_string),
                display: text(n, "display"),
                code_is_blank: is_blank(n, "code"),
                display_is_blank: is_blank(n, "display"),
                definition: text(n, "definition"),
                designations: n.list("designation").iter().map(Designation::read).collect(),
                properties: n.list("property").iter().map(ConceptProperty::read).collect(),
                extensions: n.list("extension").to_vec(),
                ..Concept::default()
            });
            self.concepts[i].children = self.read_concepts(n.list("concept"));
            positions.push(i);
        }
        positions
    }

    /// Adds a concept made from something else, such as an element of a structure.
    pub fn add_concept(&mut self, parent: Option<usize>, concept: Concept) -> usize {
        let i = self.concepts.len();
        self.concepts.push(concept);
        match parent {
            Some(p) => self.concepts[p].children.push(i),
            None => self.concepts.listed_mut().roots.push(i),
        }
        i
    }

    /// Links concepts to those that name them in a parent property.
    fn link_concepts(&mut self) {
        // JAVA-BUG(child-property): the property `child` is not used. Right would be to link with it too, in the other
        // direction.
        let parent = format!("{}parent", url::CONCEPT_PROPERTIES);
        let declared = self.properties.iter().find(|p| p.uri.as_deref() == Some(&parent));
        let Some(code) = declared.and_then(|p| p.code.clone()) else { return };
        let mut links = Vec::new();
        for (i, c) in self.concepts.iter().enumerate() {
            for p in c.properties.iter().filter(|p| p.is(&code)) {
                if let Some(target) = p.text().and_then(|t| self.find(t)) {
                    links.push((target, i));
                }
            }
        }
        for (target, i) in links {
            self.concepts[target].linked.push(i);
        }
    }

    pub fn url(&self) -> &str {
        self.meta.url.as_deref().unwrap_or("null")
    }

    pub fn version(&self) -> Option<&str> {
        self.meta.version.as_deref()
    }

    /// The version as messages have it: "null" if there is an element for it without a value.
    pub fn shown_version(&self) -> Option<&str> {
        self.version().or(self.meta.version_is_blank.then_some("null"))
    }

    pub fn versioned_url(&self) -> String {
        self.meta.versioned_url()
    }

    pub fn is_case_sensitive(&self) -> bool {
        self.case_sensitive == Some(true)
    }

    /// Fails where Java asks whether case matters, if there is an element for it without a value.
    pub fn check_case(&self) -> Result<(), Failure> {
        if self.case_is_blank { Err(Failure::Other(NO_FLAG.into())) } else { Ok(()) }
    }

    /// Whether local answers about codes can be given.
    pub fn is_usable(&self) -> bool {
        matches!(self.content, Some(Content::Complete | Content::Fragment))
    }

    pub fn is_supplement(&self) -> bool {
        self.supplements.is_some()
    }

    fn index(&self) -> &CodeIndex {
        self.index.get_or_init(|| {
            let mut index = CodeIndex::default();
            index.without_code = self.concepts.iter().position(|c| c.code.is_none());
            index.blank_code = self.concepts.iter().position(|c| c.code_is_blank);
            for (i, c) in self.concepts.iter().enumerate() {
                if let Some(code) = &c.code {
                    index.codes.entry(code.clone()).or_insert(i);
                    index.all.entry(code.clone()).or_insert(i);
                    index.folded.entry(java::fold_case(code)).or_insert(i);
                    index.folded_all.entry(java::fold_case(code)).or_insert(i);
                }
                for alternate in alternates(c) {
                    index.all.entry(alternate.to_string()).or_insert(i);
                }
            }
            index
        })
    }

    /// The first concept with this exact code.
    pub fn find(&self, code: &str) -> Option<usize> {
        if self.index.get().is_none() && self.concepts.len() < 16 {
            return self.concepts.iter().position(|c| c.code.as_deref() == Some(code));
        }
        self.index().codes.get(code).copied()
    }

    /// The first concept that has no code.
    pub fn without_code(&self) -> Option<usize> {
        self.index().without_code
    }

    /// The first concept with an element for its code that has no value.
    pub fn blank_code(&self) -> Option<usize> {
        self.index().blank_code
    }

    /// The first concept with this code, or this alternate code.
    pub fn find_or_alternate(&self, code: &str) -> Option<usize> {
        self.index().all.get(code).copied()
    }

    /// The concept a value set lists by this code.
    pub fn find_listed(&self, code: &str) -> Result<Option<usize>, String> {
        if code.is_empty() && self.concepts.iter().any(|c| alternates(c).next().is_some()) {
            // JAVA-BUG(null-pointer-as-message): a listed code that is empty is compared with the alternate codes of
            // the code system. Right would be to say that the value set lists an empty code.
            return Err("Cannot invoke \"String.equals(Object)\" because \"code\" is null".into());
        }
        Ok(self.find_or_alternate(code))
    }

    /// As above, ignoring case if the code system does.
    pub fn find_code(&self, code: &str) -> Option<usize> {
        let exact = self.find_or_alternate(code);
        if self.is_case_sensitive() {
            return exact;
        }
        let folded = self.index().folded.get(&java::fold_case(code)).copied();
        [exact, folded].into_iter().flatten().min()
    }

    /// The concept a code names whatever its case, if the code system ignores case.
    pub fn find_any_case(&self, code: &str) -> Option<usize> {
        if self.is_case_sensitive() {
            return None;
        }
        self.index().folded.get(&java::fold_case(code)).copied()
    }

    /// The code as the code system writes it, if the code system ignores case.
    pub fn own_form<'a>(&'a self, code: &'a str) -> &'a str {
        self.find_any_case(code).and_then(|i| self.concepts[i].code.as_deref()).unwrap_or(code)
    }

    /// Nested and linked children.
    pub fn children(&self, concept: usize) -> impl Iterator<Item = usize> + '_ {
        let c = &self.concepts[concept];
        c.children.iter().chain(&c.linked).copied()
    }

    /// Property lookup ignores case, as Java's does.
    /// The definition of a property. Java fails when it passes one without a code on the way.
    pub fn property(&self, code: &str) -> Result<Option<&PropertyDefinition>, String> {
        for p in &self.properties {
            let own = p.code.as_deref().ok_or(PROPERTY_WITHOUT_A_CODE)?;
            if java::eq_ignore_case(own, code) {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }

    pub fn modifier(&self) -> Option<&Modifier> {
        let find = || find_modifier(self.node.as_ref()?, "CodeSystem");
        self.modifier.get_or_init(find).as_ref()
    }

    pub fn supplement_type(&self) -> Option<String> {
        let value = extension_value(extension(&self.meta.extensions, url::SUPPLEMENT_TYPE)?)?;
        // Java accepts a string or one of its subtypes.
        let text = matches!(&*value.kind, "String" | "Code" | "Markdown" | "Id");
        value.text().filter(|_| text).map(str::to_string)
    }

    /// Used for the code system it supplements whether or not it is asked for.
    pub fn is_global_supplement(&self) -> bool {
        let global = extension(&self.meta.extensions, url::SUPPLEMENT_GLOBAL).and_then(extension_value);
        matches!(self.supplement_type().as_deref(), Some("lang-pack" | "extension-codes"))
            && global.is_some_and(|v| v.is_true())
    }

    pub fn supplements_system(&self, cs: &CodeSystem) -> bool {
        self.supplements.as_ref().is_some_and(|s| {
            Some(s) == cs.meta.url.as_ref() || *s == cs.versioned_url()
        })
    }

    /// Whether this or another version of the supplement has been merged already.
    pub fn has_merged(&self, supplement: &CodeSystem) -> bool {
        self.merged.iter().any(|m| m.meta.url == supplement.meta.url)
    }

    /// A supplement that has the URL of the code system it supplements.
    pub fn is_misnamed_supplement(&self) -> Result<bool, String> {
        let (Some(s), Some(url)) = (&self.supplements, &self.meta.url) else { return Ok(false) };
        if s.is_empty() {
            // JAVA-BUG(null-pointer-as-message): what it supplements is only an id or extensions. Right would be to take it for none.
            return Err("Cannot invoke \"String.indexOf(int)\" because \"supplements\" is null".into());
        }
        Ok(s.split('|').next() == Some(url))
    }

    /// A copy with the content of these supplements added.
    pub fn with_supplements(self: &Arc<CodeSystem>, supplements: &[Arc<CodeSystem>]) -> CodeSystem {
        let mut merged = self.merged.clone();
        let mut fresh: Vec<&Arc<CodeSystem>> = Vec::new();
        for s in supplements {
            let same = |m: &Arc<CodeSystem>| {
                Arc::ptr_eq(m, s) || (m.meta.url.is_some() && m.versioned_url() == s.versioned_url())
            };
            if !merged.iter().any(same) {
                merged.push(s.clone());
                fresh.push(s);
            }
        }
        let mut concepts = self.concepts.to_vec();
        let mut properties = self.properties.clone();
        for c in &mut concepts {
            let Some(code) = c.code.clone() else { continue };
            for s in &fresh {
                if let Some(i) = s.find(&code) {
                    merge_concept(c, s, &s.concepts[i], &mut properties);
                }
            }
        }
        CodeSystem {
            meta: self.meta.clone(),
            node: self.node.clone(),
            content: self.content,
            supplements: self.supplements.clone(),
            case_sensitive: self.case_sensitive,
            case_is_blank: self.case_is_blank,
            version_needed: self.version_needed,
            version_algorithm: self.version_algorithm,
            hierarchy_meaning: self.hierarchy_meaning.clone(),
            properties,
            concepts: Concepts::new(concepts, self.roots().to_vec()),
            any_uri: self.any_uri,
            merged,
            base: Some(self.base.clone().unwrap_or_else(|| self.clone())),
            unread: self.unread.clone(),
            from_server: self.from_server,
            index: OnceLock::new(),
            modifier: OnceLock::new(),
        }
    }

    // ---- standard properties

    fn is_standard(&self, code: Option<&str>, name: &str, aliases: &[&str]) -> Result<bool, String> {
        let Some(code) = code else { return Ok(false) };
        if let Some(uri) = self.property(code)?.and_then(|p| p.uri.as_deref()) {
            return Ok(uri.strip_prefix(url::CONCEPT_PROPERTIES) == Some(name));
        }
        Ok(code == name || aliases.contains(&code))
    }

    /// Whether the code system uses a standard property's code for something else.
    pub fn redefines(&self, name: &str) -> Result<bool, String> {
        let uri = self.property(name)?.and_then(|p| p.uri.as_deref());
        Ok(uri.is_some_and(|u| u.strip_prefix(url::CONCEPT_PROPERTIES) != Some(name)))
    }

    pub fn not_selectable_property<'a>(&self, c: &'a Concept) -> Result<Option<&'a ConceptProperty>, String> {
        for p in &c.properties {
            if self.is_not_selectable_code(p.code.as_deref())? {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }

    fn is_not_selectable_code(&self, code: Option<&str>) -> Result<bool, String> {
        self.is_standard(code, "notSelectable", &["abstract", "not-selectable"])
    }

    pub fn is_abstract(&self, c: &Concept) -> Result<bool, String> {
        for p in &c.properties {
            if p.value.as_ref().is_some_and(|v| v.kind == "Boolean" && v.is_true())
                && self.is_not_selectable_code(p.code.as_deref())?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether any concept of the code system has a property that is looked up in vain: Java compares its code with that of each definition.
    fn has_property_without_a_code(&self) -> bool {
        self.properties.iter().any(|p| p.code.is_none())
    }

    pub fn is_inactive(&self, c: &Concept) -> Result<bool, String> {
        self.inactive(c, false)
    }

    fn inactive(&self, c: &Concept, ignore_status: bool) -> Result<bool, String> {
        let standards = match StandardsStatus::read(&c.extensions) {
            Ok(status) => status,
            // Java catches that, and does not look at the properties then.
            Err(_) => return Ok(false),
        };
        if standards == Some(StandardsStatus::Withdrawn) {
            return Ok(true);
        }
        // Java looks the property up before it looks at the value, which only matters when that fails.
        let first = self.has_property_without_a_code();
        for p in &c.properties {
            let code = p.code.as_deref();
            let flagged = p.value.as_ref().is_some_and(|v| matches!(&*v.kind, "Boolean" | "Code") && v.is_true());
            let retired = matches!(p.text(), Some("inactive" | "retired"));
            if (flagged || first) && self.is_standard(code, "inactive", &[])? && flagged {
                return Ok(true);
            }
            if !ignore_status && (retired || first) && self.is_standard(code, "status", &[])? && retired {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether use of the concept is discouraged, though it is still valid.
    pub fn is_deprecated(&self, c: &Concept, ignore_status: bool, zone: TimeZone) -> Result<bool, String> {
        let first = self.has_property_without_a_code();
        for p in &c.properties {
            let code = p.code.as_deref();
            let stated = p.text() == Some("deprecated");
            if !ignore_status && (stated || first) && self.is_standard(code, "status", &[])? && stated {
                return Ok(true);
            }
            let applies = p.value.as_ref().is_some_and(|v| match &*v.kind {
                "DateTime" => v.text().is_some_and(|t| is_past(t, zone)),
                "Boolean" => v.is_true(),
                _ => false,
            });
            if (applies || first)
                && (self.is_standard(code, "deprecationDate", &[])? || self.is_standard(code, "deprecated", &[])?)
                && applies
            {
                return Ok(true);
            }
        }
        Ok(StandardsStatus::read(&c.extensions) == Ok(Some(StandardsStatus::Deprecated)))
    }

    pub fn status(&self, c: &Concept, zone: TimeZone) -> Result<Option<String>, String> {
        let standards = StandardsStatus::read(&c.extensions)?;
        if let Some(s @ (StandardsStatus::Deprecated | StandardsStatus::Withdrawn)) = standards {
            return Ok(Some(s.code().to_string()));
        }
        for p in &c.properties {
            if let Some(stated) = p.text().filter(|v| !v.is_empty()) {
                if self.is_standard(p.code.as_deref(), "status", &[])? {
                    return Ok(Some(stated.to_string()));
                }
            }
        }
        let retired = |p: &ConceptProperty| p.is("retired") && p.text() == Some("true");
        Ok(if c.properties.iter().any(retired) {
            Some("retired".into())
        } else if self.inactive(c, true)? {
            Some("inactive".into())
        } else if self.is_deprecated(c, true, zone)? {
            Some("deprecated".into())
        } else {
            standards.map(|s| s.code().to_string())
        })
    }

    /// The definition of a property named in a value set filter.
    pub fn property_definition(&self, name: &str) -> Result<Option<&PropertyDefinition>, String> {
        if self.redefines(name)? {
            return self.property(name);
        }
        let standard = standard_uri(name).and_then(|uri| {
            self.properties.iter().find(|p| p.uri.as_deref() == Some(&uri))
        });
        match standard {
            Some(p) => Ok(Some(p)),
            None => self.property_of_a_filter(name, |_| true),
        }
    }

    fn property_of_a_filter(&self, name: &str, fits: impl Fn(&PropertyDefinition) -> bool) -> Result<Option<&PropertyDefinition>, String> {
        for p in &self.properties {
            // JAVA-BUG(null-pointer-as-message): a definition without a code is asked for it. Right would be to pass over it.
            if p.code.as_deref().ok_or(FILTER_PROPERTY_WITHOUT_A_CODE)? == name && fits(p) {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }

    pub fn defines_property(&self, name: &str) -> Result<bool, String> {
        let uri = standard_uri(name);
        let standard = |p: &PropertyDefinition| uri.is_some() && p.uri == uri;
        Ok(self.properties.iter().any(standard)
            || self.property_of_a_filter(name, |p| uri.is_none() || p.uri.is_none())?.is_some())
    }

    /// What Java works out for each concept that it comes to, wanted or not, as far as that can fail.
    pub fn check_concept(&self, c: &Concept, zone: TimeZone) -> Result<(), String> {
        if !c.extensions.is_empty() || self.has_property_without_a_code() {
            self.is_abstract(c)?;
            self.is_inactive(c)?;
            self.is_deprecated(c, false, zone)?;
            self.status(c, zone)?;
        }
        Ok(())
    }

    /// The value a concept has for a property named in a value set filter.
    pub fn property_value(&self, code: &str, name: &str) -> Result<Option<&Value>, String> {
        let Some(concept) = self.find(code).map(|i| &self.concepts[i]) else { return Ok(None) };
        let name = self.property_definition(name)?.and_then(|p| p.code.as_deref()).unwrap_or(name);
        Ok(concept.property(name).and_then(|p| p.value.as_ref()))
    }

    // ---- codes reserved for users to define

    fn reserved_spaces(&self) -> impl Iterator<Item = (&Node, String)> {
        extensions_with(&self.meta.extensions, &[url::RESERVED_CODE_SPACE]).filter_map(|e| {
            let expression = part(e, "reservedCodeSpace")?.text()?.to_string();
            (!expression.is_empty()).then_some((e, expression))
        })
    }

    pub fn has_reserved_spaces(&self) -> bool {
        self.reserved_spaces().next().is_some()
    }

    pub fn is_reserved(&self, code: &str) -> bool {
        self.reserved_display(code).is_some()
    }

    fn reserved_display(&self, code: &str) -> Option<String> {
        if code.is_empty() {
            return None;
        }
        // An expression that cannot be used matches nothing.
        let matching = |(_, x): &(&Node, String)| java::regex_matches(code, x).unwrap_or(false);
        let (space, _) = self.reserved_spaces().find(matching)?;
        let display = part(space, "default-display").and_then(|v| v.text().map(str::to_string));
        Some(display.filter(|d| !d.is_empty()).unwrap_or_else(|| "User-assigned".into()))
    }

    /// A concept for a code that is not defined, but is in a reserved code space.
    pub fn reserved_concept(&self, code: &str) -> Option<Concept> {
        let placeholder = self.reserved_display(code)?;
        let mut concept = Concept::new(code);
        for (global, source) in [(true, ReservedDisplay::Global), (false, ReservedDisplay::Referenced)] {
            for s in &self.merged {
                let applies = s.supplement_type().as_deref() == Some("extension-codes")
                    && s.is_global_supplement() == global;
                if concept.display.is_none() && applies {
                    concept.display = s.find(code).and_then(|i| s.concepts[i].display.clone());
                    concept.reserved = concept.display.is_some().then_some(source);
                }
            }
        }
        if concept.display.is_none() {
            concept.display = Some(placeholder);
            concept.reserved = Some(ReservedDisplay::Default);
        }
        Some(concept)
    }
}

fn alternates(c: &Concept) -> impl Iterator<Item = &str> {
    c.properties.iter().filter(|p| p.is("alternateCode")).filter_map(ConceptProperty::text)
}

fn standard_uri(name: &str) -> Option<String> {
    let known = matches!(
        name,
        "status" | "inactive" | "effectiveDate" | "deprecationDate" | "retirementDate"
            | "notSelectable" | "parent" | "child" | "partOf" | "synonym" | "comment" | "itemWeight"
    );
    known.then(|| format!("{}{name}", url::CONCEPT_PROPERTIES))
}

fn merge_concept(
    target: &mut Concept,
    supplement: &CodeSystem,
    source: &Concept,
    properties: &mut Vec<PropertyDefinition>,
) {
    target.extensions.extend(source.extensions.iter().cloned());
    if source.display.is_some() && source.display != target.display {
        target.designations.push(Designation {
            language: supplement.meta.language.clone(),
            value: source.display.clone(),
            ..Designation::default()
        });
    }
    for d in &source.designations {
        let mut d = d.clone();
        if d.language.is_none() {
            d.language = supplement.meta.language.clone();
            d.unknown_language = d.language.is_none();
        }
        target.designations.push(d);
    }
    for p in &source.properties {
        let known = |list: &[PropertyDefinition]| list.iter().find(|d| d.code == p.code).cloned();
        if known(properties).is_none() {
            let uri = p.code.as_ref().map(|c| format!("{}{c}", url::CONCEPT_PROPERTIES));
            let declared = known(&supplement.properties);
            properties.push(declared.unwrap_or(PropertyDefinition { code: p.code.clone(), uri }));
        }
        let mut p = p.clone();
        p.extensions.retain(|e| {
            matches!(e.str_at("url"), Some(url::ALTERNATE_USE | url::ALTERNATE_STATUS))
        });
        target.properties.push(p);
    }
}

/// Whether a FHIR date or dateTime, taken from its start, is before now.
fn is_past(date: &str, zone: TimeZone) -> bool {
    DateTime::parse(temporal::Kind::DateTime, date, zone).is_ok_and(|d| d.starts_before(&DateTime::now(zone)))
}

// ---- value sets

#[derive(Debug, Clone, Default)]
pub struct ListedConcept {
    pub code: String,
    /// There is no code, not even an empty text.
    pub lacks_code: bool,
    /// The code is only an id or extensions.
    pub hollow_code: bool,
    pub display: Option<String>,
    /// There is an element for the display, without a value.
    pub display_is_blank: bool,
    pub designations: Vec<Designation>,
    pub extensions: Vec<Node>,
}

/// A text for messages, where Java has none for an empty one.
pub(super) fn stated(text: &str) -> Option<&str> {
    Some(text).filter(|t| !t.is_empty())
}

impl ListedConcept {
    /// The code as Java shows it.
    pub fn shown_code(&self) -> Option<&str> {
        Some(&*self.code).filter(|_| !self.lacks_code)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub property: String,
    /// There is no property, not even an empty text.
    pub lacks_property: bool,
    pub op: String,
    /// There is an element for the operator, without a value.
    pub op_is_blank: bool,
    pub value: Option<String>,
    /// There is nothing in it that Java reads.
    pub is_empty: bool,
}

impl Filter {
    /// Fails if there is no operator, where Java calls a method of it.
    pub fn has_op_for(&self, method: &str) -> Result<(), String> {
        if !self.op.is_empty() {
            return Ok(());
        }
        // JAVA-BUG(null-pointer-as-message): a filter without an operator is asked for its code. Right would be to say so.
        let call = format!("org.hl7.fhir.model.core.Enumerations$FilterOperator.{method}()");
        let source = "org.hl7.fhir.model.core.ValueSet$ConceptSetFilterComponent.getOp()";
        Err(format!("Cannot invoke \"{call}\" because the return value of \"{source}\" is null"))
    }

    /// The property as Java shows it.
    pub fn shown_property(&self) -> Option<&str> {
        Some(&*self.property).filter(|_| !self.lacks_property)
    }

    /// Fails if there is no property, where Java looks for the definition of one.
    pub fn has_property(&self) -> Result<(), String> {
        match self.lacks_property {
            // JAVA-BUG(null-pointer-as-message): no property is looked for in the list of properties. Right would be to say so.
            true => Err("Cannot invoke \"String.hashCode()\" because \"<local1>\" is null".into()),
            false => Ok(()),
        }
    }
}

/// The rule for resolving a reference, or why Java fails when it does.
pub type Stated = Result<Rule, String>;

/// A canonical reference and the rule for resolving it.
#[derive(Debug, Clone)]
pub struct Reference {
    pub url: String,
    pub rule: Stated,
}

/// A value set in an include. One that has only an extension or an id has no address.
#[derive(Debug, Clone)]
pub struct Import {
    pub url: Option<String>,
    pub rule: Stated,
}

/// `ValueSet.compose.include` or `exclude`.
#[derive(Debug, Clone)]
pub struct Include {
    pub node: Node,
    pub system: Option<String>,
    /// There is an element for the system, with only an id or extensions.
    pub hollow_system: bool,
    /// The `valueset-system` extension, which names a contained code system.
    pub contained_system: Option<String>,
    pub version: Option<String>,
    /// Whether there is a version, and be it one with only an id or extensions.
    pub has_version: bool,
    pub concepts: Vec<ListedConcept>,
    /// There are only concepts that say nothing. Most of Java's code sees none then, but the expansion sees them.
    pub has_empty_concepts: bool,
    pub filters: Vec<Filter>,
    pub value_sets: Vec<Import>,
    /// Rules on the include itself and on its system.
    pub rule: Stated,
    pub system_rule: Stated,
    alone: OnceLock<Arc<ValueSet>>,
}

impl Include {
    pub fn read(n: &Node) -> Include {
        let system_extensions = n.get("_system").map_or(&[][..], |s| s.list("extension"));
        let (urls, companions) = (n.list("valueSet"), n.list("_valueSet"));
        let value_set = |i: usize| Import {
            url: urls.get(i).and_then(Node::as_str).map(str::to_string),
            rule: companions.get(i).map_or(Ok(Rule::Default), Rule::read),
        };
        Include {
            node: n.clone(),
            system: text(n, "system"),
            hollow_system: text(n, "system").is_none() && n.get("_system").is_some_and(|s| !tree::is_empty(s)),
            contained_system: extension_text(system_extensions, url::VALUESET_SYSTEM),
            // A string keeps an empty text, unlike a code or a URL.
            version: n.get("version").and_then(|v| Some(v.primitive_text()?.to_string())),
            has_version: text(n, "version").is_some() || n.get("_version").is_some_and(|v| !tree::is_empty(v)),
            has_empty_concepts: !n.list("concept").is_empty() && n.list("concept").iter().all(tree::is_empty),
            // A list of nothing but empty elements is none.
            concepts: Some(n.list("concept"))
                .filter(|list| !list.iter().all(tree::is_empty))
                .unwrap_or_default()
                .iter()
                .map(|c| ListedConcept {
                    code: text(c, "code").unwrap_or_default(),
                    lacks_code: c.get("code").and_then(Node::primitive_text).is_none(),
                    hollow_code: text(c, "code").is_none() && tree::has(c, "code"),
                    display: text(c, "display"),
                    display_is_blank: is_blank(c, "display"),
                    designations: c.list("designation").iter().map(Designation::read).collect(),
                    extensions: c.list("extension").to_vec(),
                })
                .collect(),
            filters: n
                .list("filter")
                .iter()
                .map(|f| Filter {
                    property: text(f, "property").unwrap_or_default(),
                    lacks_property: f.get("property").and_then(Node::primitive_text).is_none(),
                    op: text(f, "op").unwrap_or_default(),
                    op_is_blank: is_blank(f, "op"),
                    value: text(f, "value"),
                    is_empty: !["id", "extension", "property", "_property", "op", "_op", "value", "_value"]
                        .iter()
                        .any(|n| f.get(n).is_some_and(|v| !crate::tree::is_empty(v))),
                })
                .collect(),
            value_sets: (0..urls.len().max(companions.len())).map(value_set).collect(),
            rule: Rule::read(n),
            system_rule: Rule::of(n, "system"),
            alone: OnceLock::new(),
        }
    }

    /// The concepts as the expansion sees them.
    pub fn concepts_to_expand(&self) -> Cow<'_, [ListedConcept]> {
        match self.has_empty_concepts {
            true => Cow::Owned(vec![ListedConcept { lacks_code: true, ..ListedConcept::default() }]),
            false => Cow::Borrowed(&self.concepts),
        }
    }

    /// Whether Java's `hasFilter` finds one that says something.
    pub fn has_filter(&self) -> bool {
        self.filters.iter().any(|f| !f.is_empty)
    }

    /// A value set with only this include, to ask whether a code is in it. Its URL comes from its
    /// content, so that the question is the same in every run.
    pub fn alone(&self) -> Arc<ValueSet> {
        let make = || {
            let compose = object([("include", array(vec![self.node.clone()]))]);
            let content = object([("resourceType", string("ValueSet")), ("compose", compose.clone())]);
            let text = crate::compose::compose_dense(&content, "ValueSet");
            Arc::new(ValueSet::from_node(
                Arc::new(object([
                    ("resourceType", string("ValueSet")),
                    ("url", string(format!("urn:uuid:{}", java::name_uuid(text.as_bytes())))),
                    ("version", string("1")),
                    ("status", string("active")),
                    ("compose", compose),
                ])),
                None,
            ))
        };
        self.alone.get_or_init(make).clone()
    }

    /// The system, with the version that is stated.
    pub fn system_and_version(&self) -> String {
        let system = self.system.as_deref().unwrap_or("null");
        match self.has_version {
            true => format!("{system}#{}", self.version.as_deref().unwrap_or("null")),
            false => system.to_string(),
        }
    }

    pub fn is_for(&self, system: &str) -> bool {
        self.system.as_deref() == Some(system)
    }

    /// For looking at all the listed codes, one after the other.
    pub fn check_codes(&self, is_case_sensitive: bool) -> Result<(), String> {
        if self.concepts.iter().all(|c| !c.code.is_empty()) {
            return Ok(());
        }
        // JAVA-BUG(null-pointer-as-message): a listed code without a value is asked whether it is the one of the content.
        // Right would be to say that the value set lists an empty code.
        let call = if is_case_sensitive { "equals(Object)" } else { "equalsIgnoreCase(String)" };
        let getter = "org.hl7.fhir.model.core.ValueSet$ConceptReferenceComponent.getCode()";
        Err(format!("Cannot invoke \"String.{call}\" because the return value of \"{getter}\" is null"))
    }

    pub fn listed(&self, code: &str) -> Option<&ListedConcept> {
        self.concepts.iter().find(|c| c.code == code)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Compose {
    pub includes: Vec<Include>,
    pub excludes: Vec<Include>,
    pub inactive: Option<bool>,
    pub properties: Vec<String>,
    pub extensions: Vec<Node>,
}

impl Compose {
    pub fn all(&self) -> impl Iterator<Item = &Include> {
        self.includes.iter().chain(&self.excludes)
    }

    /// Expansion parameters the value set declares for itself.
    pub fn parameters(&self) -> impl Iterator<Item = (String, Value)> + '_ {
        extensions_with(&self.extensions, &url::EXPANSION_PARAMETER)
            .filter_map(|e| Some((part(e, "name")?.text()?.to_string(), part(e, "value")?)))
    }

    /// What Java says when it reads the parameters and one has its name or its value twice.
    pub fn check_parameters(&self) -> Result<(), String> {
        for e in extensions_with(&self.extensions, &url::EXPANSION_PARAMETER) {
            let count = |name: &str| {
                e.list("extension").iter().filter(|p| p.str_at("url") == Some(name)).count()
            };
            if count("name") > 1 {
                return Err("Multiple matching extensions found for extension 'name'".into());
            }
            if count("value") > 1 {
                // Java's text: DomainResource.getExtensionByUrl, with the URL.
                return Err("Url value must have only one match".into());
            }
        }
        Ok(())
    }
}

/// A code in an expansion, or a group of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contains {
    pub system: Option<String>,
    pub version: Option<String>,
    pub code: Option<String>,
    /// Whether there is a code, and be it one with only an id.
    pub has_code: bool,
    /// The id or extensions of a code without a text.
    pub hollow_code: Option<Node>,
    pub display: Option<String>,
    pub is_abstract: bool,
    pub inactive: bool,
    /// Which of the two are there as `false`.
    pub denied: [bool; 2],
    pub designations: Vec<Designation>,
    pub properties: Vec<ConceptProperty>,
    pub extensions: Vec<Node>,
    pub contains: Vec<Contains>,
}

impl Contains {
    pub fn read(n: &Node) -> Contains {
        let flag = |name: &str| n.get(name).and_then(Node::as_bool) == Some(true);
        Contains {
            system: text(n, "system"),
            version: text(n, "version"),
            code: text(n, "code"),
            has_code: crate::tree::has(n, "code"),
            hollow_code: n.get("_code").filter(|c| n.get("code").is_none() && !tree::is_empty(c)).cloned(),
            display: text(n, "display"),
            is_abstract: flag("abstract"),
            inactive: flag("inactive"),
            denied: ["abstract", "inactive"].map(|name| n.get(name).and_then(Node::as_bool) == Some(false)),
            designations: n.list("designation").iter().map(Designation::read).collect(),
            properties: n.list("property").iter().map(ConceptProperty::read).collect(),
            extensions: n.list("extension").to_vec(),
            contains: n.list("contains").iter().map(Contains::read).collect(),
        }
    }

    pub fn to_node(&self) -> Node {
        let mut n = object([]);
        set_list(&mut n, "extension", self.extensions.clone());
        set_text(&mut n, "system", self.system.as_deref());
        if self.is_abstract || self.denied[0] {
            set(&mut n, "abstract", boolean(self.is_abstract));
        }
        if self.inactive || self.denied[1] {
            set(&mut n, "inactive", boolean(self.inactive));
        }
        set_text(&mut n, "version", self.version.as_deref());
        set_text(&mut n, "code", self.code.as_deref());
        if let Some(c) = &self.hollow_code {
            set(&mut n, "_code", c.clone());
        }
        set_text(&mut n, "display", self.display.as_deref());
        set_list(&mut n, "designation", self.designations.iter().map(Designation::to_node).collect());
        set_list(&mut n, "property", self.properties.iter().map(ConceptProperty::to_node).collect());
        set_list(&mut n, "contains", self.contains.iter().map(Contains::to_node).collect());
        n
    }

    pub fn is(&self, system: &str, code: &str) -> bool {
        self.system.as_deref() == Some(system) && self.code.as_deref() == Some(code)
    }
}

pub fn count_contains(list: &[Contains]) -> usize {
    list.iter().map(|c| 1 + count_contains(&c.contains)).sum()
}

#[derive(Debug, Clone, Default)]
pub struct Expansion {
    pub total: Option<i64>,
    pub offset: Option<i64>,
    /// Which of the two are there without a value.
    pub without_value: Vec<&'static str>,
    /// Shared, since an expansion has those of all that it imports.
    pub parameters: Vec<Arc<(String, Value)>>,
    pub properties: Vec<PropertyDefinition>,
    pub extensions: Vec<Node>,
    pub contains: Vec<Contains>,
}

impl Expansion {
    fn read(n: &Node) -> Expansion {
        let number = |name: &str| n.get(name)?.primitive_text()?.parse_number().ok();
        let parameter = |p: &Node| Some(Arc::new((text(p, "name")?, Value::read(p, "value")?)));
        Expansion {
            total: number("total"),
            offset: number("offset"),
            without_value: ["offset", "total"].into_iter().filter(|name| tree::has(n, name) && !tree::has_value(n, name)).collect(),
            parameters: n.list("parameter").iter().filter_map(parameter).collect(),
            properties: n.list("property").iter().map(PropertyDefinition::read).collect(),
            extensions: n.list("extension").to_vec(),
            contains: n.list("contains").iter().map(Contains::read).collect(),
        }
    }

    pub fn to_node(&self) -> Node {
        let mut n = object([]);
        set_list(&mut n, "extension", self.extensions.clone());
        for (name, value) in [("total", self.total), ("offset", self.offset)] {
            if let Some(v) = value {
                set(&mut n, name, number(v));
            }
        }
        let parameter = |p: &Arc<(String, Value)>| {
            let (name, value) = &**p;
            let mut p = object([("name", string(name))]);
            value.write(&mut p);
            p
        };
        set_list(&mut n, "parameter", self.parameters.iter().map(parameter).collect());
        let property = |p: &PropertyDefinition| {
            let mut n = object([]);
            set_text(&mut n, "code", p.code.as_deref());
            set_text(&mut n, "uri", p.uri.as_deref());
            n
        };
        set_list(&mut n, "property", self.properties.iter().map(property).collect());
        set_list(&mut n, "contains", self.contains.iter().map(Contains::to_node).collect());
        n
    }

    pub fn parameter<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.parameters.iter().filter(move |p| p.0 == name).filter_map(|p| p.1.text())
    }
}

#[derive(Debug)]
pub struct ValueSet {
    pub meta: Canonical,
    pub node: Arc<Node>,
    pub compose: Option<Compose>,
    pub expansion: Option<Expansion>,
    /// Supplements the value set requires.
    pub supplements: Vec<Reference>,
    /// The resource a contained value set is in.
    pub container: Option<Arc<Node>>,
    /// How a contained value set is named in messages: `[container url]#[id]`.
    pub contained_as: Option<String>,
    /// A generated value set that servers know by its URL.
    pub sent_by_url: bool,
    /// Something in it has a `system` that has only extensions.
    lacks_system: bool,
    /// Something in it has a `code` that is only an id or extensions.
    has_hollow_code: bool,
    pub(super) modifier: OnceLock<Option<Modifier>>,
    digest: OnceLock<Digest>,
}

fn has_hollow_code(list: &[Contains]) -> bool {
    list.iter().any(|c| c.has_code && c.code.is_none() || has_hollow_code(&c.contains))
}

/// Java names the file for an answer after the systems, and fails on a `system` that has only extensions.
pub fn check_systems(value_set: &Node) -> Result<(), String> {
    let compose = value_set.get("compose");
    let includes = ["include", "exclude"].iter().flat_map(|name| compose.map_or(&[][..], |c| c.list(name)));
    let contains = value_set.get("expansion").map_or(&[][..], |e| e.list("contains"));
    let lacks =
        |n: &Node| n.str_at("system").is_none_or(str::is_empty) && tree::extra(n, "system").is_some_and(|e| !tree::is_empty(e));
    match includes.chain(contains).any(lacks) {
        // JAVA-BUG(system-with-only-an-extension): the name for an answer is made from the systems, and one with only
        // an extension has no text. Right would be to leave it out of the name.
        true => Err("Cannot invoke \"String.lastIndexOf(int)\" because \"system\" is null".into()),
        false => Ok(()),
    }
}

impl ValueSet {
    /// The resource itself, or the one it is in with its id there: the same whenever it is looked up.
    pub fn identity(&self) -> (usize, Option<&str>) {
        match &self.container {
            Some(c) => (Arc::as_ptr(c) as usize, self.node.str_at("id")),
            None => (Arc::as_ptr(&self.node) as usize, None),
        }
    }

    /// A key for what is in it. Another one can have the same URL and version.
    pub(super) fn digest(&self) -> &Digest {
        self.digest.get_or_init(|| content::of_value_set(self))
    }

    /// Java's fault when it looks for a code among the codes that are listed, and comes to one that is only an id or
    /// extensions first.
    pub fn check_listed_codes(&self, system: Option<&str>, code: Option<&str>, uses_expansion: bool) -> Result<(), String> {
        // JAVA-BUG(null-pointer-as-message): such a code is asked for its text. Right would be to pass over it.
        fn walk(list: &[Contains], system: Option<&str>, code: Option<&str>) -> Result<bool, String> {
            for c in list {
                if c.system.is_some() && c.has_code && c.system.as_deref() == system {
                    let own = c.code.as_deref().ok_or_else(|| absent("ValueSetExpansionContainsComponent"))?;
                    if Some(own) == code {
                        return Ok(true);
                    }
                }
                if walk(&c.contains, system, code)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        fn absent(component: &str) -> String {
            let source = format!("org.hl7.fhir.model.core.ValueSet${component}.getCode()");
            format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{source}\" is null")
        }
        if !self.has_hollow_code {
            return Ok(());
        }
        if uses_expansion {
            return walk(self.contains(), system, code).map(|_| ());
        }
        let (Some(system), Some(code)) = (system, code) else { return Ok(()) };
        for i in self.excludes().iter().chain(self.includes()).filter(|i| i.is_for(system)) {
            for c in &i.concepts {
                if c.hollow_code {
                    return Err(absent("ConceptReferenceComponent"));
                }
                if c.code == code {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Whether both have the same content and expansion.
    pub(super) fn is_same(&self, other: &ValueSet) -> bool {
        let made = |v: &ValueSet| format!("{:?} {:?} {:?} {}", v.expansion, v.supplements, v.contained_as, v.sent_by_url);
        self.node == other.node && self.container == other.container && made(self) == made(other)
    }

    pub fn read(resource: &Resource) -> ValueSet {
        ValueSet::from_node(resource.node.clone(), resource.package.clone())
    }

    /// Java makes the key for its cache from the content if a value set has no URL, or, except for a single coding, no version.
    /// It asks for the first include then, and if a compose has none, that adds an empty one, which has every code.
    pub(super) fn once_asked_for(self: &Arc<ValueSet>, is_for_coding: bool) -> Arc<ValueSet> {
        let has_version = is_for_coding || self.meta.version.is_some() || self.meta.version_is_blank;
        let is_keyed_by_name = self.meta.url.is_some() && has_version;
        if is_keyed_by_name || self.compose.as_ref().is_none_or(|c| !c.includes.is_empty()) {
            return self.clone();
        }
        // JAVA-BUG(compose-without-an-include): to ask for the first include adds an empty one, and that has every
        // code. Right would be to look without a change.
        let mut node = (*self.node).clone();
        if let Some(compose) = tree::get_mut(&mut node, "compose") {
            tree::set(compose, "include", tree::array(vec![tree::object()]));
        }
        Arc::new(ValueSet {
            container: self.container.clone(),
            contained_as: self.contained_as.clone(),
            sent_by_url: self.sent_by_url,
            ..ValueSet::from_node(Arc::new(node), self.meta.package.clone())
        })
    }

    pub fn from_node(source: Arc<Node>, package: Option<Arc<PackageInfo>>) -> ValueSet {
        let n = &*source;
        let supplements = extensions_with(n.list("extension"), &[url::SUPPLEMENT_NEEDED]);
        let supplements = supplements.filter_map(|e| {
            let url = extension_value(e)?.text()?.to_string();
            Some(Reference { url, rule: Rule::of(e, "valueCanonical") })
        });
        // One in which nothing is left of what the model knows is none.
        let compose = n.get("compose").filter(|c| !tree::is_empty(c)).map(|c| Compose {
            includes: c.list("include").iter().map(Include::read).collect(),
            excludes: c.list("exclude").iter().map(Include::read).collect(),
            inactive: c.get("inactive").and_then(Node::as_bool),
            properties: c
                .list("property")
                .iter()
                .filter_map(|p| p.primitive_text().map(str::to_string))
                .collect(),
            extensions: c.list("extension").to_vec(),
        });
        let expansion = n.get("expansion").map(Expansion::read);
        let is_hollow = |i: &Include| i.concepts.iter().any(|c| c.hollow_code);
        ValueSet {
            meta: Canonical::read("ValueSet", n, package),
            has_hollow_code: compose.iter().flat_map(Compose::all).any(is_hollow)
                || expansion.as_ref().is_some_and(|e| has_hollow_code(&e.contains)),
            compose,
            expansion,
            supplements: supplements.collect(),
            container: None,
            contained_as: None,
            sent_by_url: false,
            lacks_system: check_systems(n).is_err(),
            modifier: OnceLock::new(),
            digest: OnceLock::new(),
            node: source,
        }
    }

    pub fn check_systems(&self) -> Result<(), String> {
        if self.lacks_system { check_systems(&self.node) } else { Ok(()) }
    }

    /// Java describes the value set in its log before it asks a server, and fails on an operator that has only extensions.
    pub fn check_operators(&self) -> Result<(), String> {
        let described = self.includes().iter().chain(self.excludes()).filter(|i| i.concepts.is_empty());
        let mut filters = described.flat_map(|i| &i.filters);
        filters.find(|f| f.op_is_blank).map_or(Ok(()), |f| f.has_op_for("toCode"))
    }

    pub fn url(&self) -> &str {
        self.meta.url.as_deref().unwrap_or("null")
    }

    pub fn versioned_url(&self) -> String {
        self.meta.versioned_url()
    }

    pub fn includes(&self) -> &[Include] {
        self.compose.as_ref().map_or(&[], |c| &c.includes)
    }

    pub fn excludes(&self) -> &[Include] {
        self.compose.as_ref().map_or(&[], |c| &c.excludes)
    }

    /// Whether it uses code systems that are contained in the resources around the coding.
    pub(super) fn names_contained_systems(&self) -> bool {
        self.includes().iter().chain(self.excludes()).any(|i| i.contained_system.is_some())
    }

    pub fn contains(&self) -> &[Contains] {
        self.expansion.as_ref().map_or(&[], |e| &e.contains)
    }

    /// Whether the compose says to leave inactive codes out.
    pub fn excludes_inactive(&self) -> bool {
        self.compose.as_ref().is_some_and(|c| c.inactive == Some(false))
    }

    pub fn modifier(&self) -> Option<&Modifier> {
        self.modifier.get_or_init(|| find_modifier(&self.node, "ValueSet")).as_ref()
    }

    /// Before 2022-03-31, the publisher's packages treated several imports as a union.
    pub fn unions_imports(&self) -> bool {
        let Some(package) = &self.meta.package else { return false };
        match package.date.as_deref() {
            // Java takes what it cannot read for the present.
            Some(d) => seconds_of(d).is_some_and(|s| s < seconds_of("20220331000000").unwrap_or_default()),
            // The core packages have no date; Java supplies early ones.
            None => crate::version::is_core_package(&package.id) && package.id != "hl7.fhir.r6.core",
        }
    }
}

/// The date of a package as Java reads it with `yyyyMMddHHmmss`, in seconds without a time zone. Each part takes so many characters, of which
/// blanks before the number are passed over, and the last takes all digits. A part that is too large counts into the next one.
fn seconds_of(date: &str) -> Option<i64> {
    let text: Vec<char> = date.chars().collect();
    let mut at = 0;
    let mut part = |width: Option<usize>| {
        let end = width.map_or(text.len(), |w| at + w);
        let mut here = at + text.get(at..)?.iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        if end > text.len() || here >= end {
            return None;
        }
        let is_negative = text[here] == '-';
        here += usize::from(is_negative);
        let digits: String = text[here..end].iter().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        at = here + digits.len();
        // As Java's `intValue` of a long, or of a double if it is too large for one.
        let value = digits.parse::<i64>().map_or(i32::MAX, |n| n as i32);
        Some(i64::from(if is_negative { value.wrapping_neg() } else { value }))
    };
    let (year, month, day) = (part(Some(4))?, part(Some(2))? - 1, part(Some(2))?);
    let (hour, minute, second) = (part(Some(2))?, part(Some(2))?, part(None)?);
    let (year, month) = (year + month.div_euclid(12), month.rem_euclid(12));
    // The days before this month, in years that begin with March.
    let (y, m) = if month < 2 { (year - 1, month + 10) } else { (year, month - 2) };
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day;
    Some(((days * 24 + hour) * 60 + minute) * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_java_reads_before_it_asks_has_to_be_there() {
        let set = |include: &str| {
            let text = format!(r#"{{"resourceType":"ValueSet","url":"http://x","compose":{{"include":[{include}]}}}}"#);
            ValueSet::from_node(Arc::new(crate::json::parse(&text).unwrap()), None)
        };
        assert!(set(r#"{"_system":{"id":"x"}}"#).check_systems().unwrap_err().contains("\"system\" is null"));
        let hollow = r#""filter":[{"property":"concept","_op":{"id":"x"},"value":"a"}]"#;
        assert!(set(&format!("{{{hollow}}}")).check_operators().unwrap_err().contains("FilterOperator.toCode()"));
        // Of an include with codes, Java's description only says how many.
        assert_eq!(set(&format!(r#"{{"concept":[{{"code":"a"}}],{hollow}}}"#)).check_operators(), Ok(()));
        assert_eq!(set(r#"{"filter":[{"property":"concept","value":"a"}]}"#).check_operators(), Ok(()));
    }

    #[test]
    fn imports_are_united_only_for_packages_with_an_old_date_of_the_usual_form() {
        let unions = |id: &str, date: Option<&str>| {
            let package = PackageInfo { id: id.into(), date: date.map(str::to_string), ..PackageInfo::default() };
            let node = crate::json::parse(r#"{"resourceType":"ValueSet","url":"http://x"}"#).unwrap();
            ValueSet::from_node(Arc::new(node), Some(Arc::new(package))).unions_imports()
        };
        assert!(unions("a.b", Some("20210101000000")));
        assert!(!unions("a.b", Some("20220331000000")));
        // Java takes what it cannot read for the present.
        assert!(!unions("a.b", Some("2021-01-01")) && !unions("a.b", Some("20210101")) && !unions("a.b", None));
        let old = ["2021010100000", "20210101000000Z", " 20210101000000", "-20210101000000", "2021 1 1000000", "202101010000-5", "20220330235959", "2022033000000"];
        let not_old = ["99990101000000", "20211532000000", "20210101T000000", "", "20220330240000"];
        assert_eq!(old.map(|d| unions("a.b", Some(d))), [true; 8]);
        assert_eq!(not_old.map(|d| unions("a.b", Some(d))), [false; 5]);
        assert!(unions("hl7.fhir.r4.core", None) && !unions("hl7.fhir.r6.core", None));
    }

    #[test]
    fn a_version_without_text_is_kept_but_not_written() {
        let coding = Coding { version: Some(String::new()), ..Coding::new(Some("http://x"), None, Some("a")) };
        assert_eq!(coding.to_node().to_string(), Coding::new(Some("http://x"), Some(""), Some("a")).to_node().to_string());
    }

    #[test]
    fn a_version_with_only_an_id_is_shown_as_null() {
        let read = |version: &str| {
            let text = format!(r#"{{"resourceType":"CodeSystem","url":"http://x.org/s",{version}"content":"complete"}}"#);
            let meta = Canonical::read("CodeSystem", &crate::json::parse(&text).unwrap(), None);
            let cs = CodeSystem { meta, ..CodeSystem::default() };
            (cs.version().map(str::to_string), cs.shown_version().map(str::to_string))
        };
        assert_eq!(read(r#""_version":{"id":"v"},"#), (None, Some("null".into())));
        assert_eq!(read(r#""version":"1","#), (Some("1".into()), Some("1".into())));
        assert_eq!(read(""), (None, None));
    }
}
