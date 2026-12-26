//! StructureDefinitions and ElementDefinitions, read into typed form for the validator.
//!
//! The source JSON is kept alongside, for content the validator only passes through or compares. It
//! has the R6 shape: see `convert`.

use crate::fhirpath::text::{renew_base64, ParseNumber};
use crate::json::Node;
use crate::package::PackageInfo;
use crate::resolution::Rule;
use crate::snapshot::{Message, UncheckedBinding};
use crate::tree::{self, Choice};
use std::sync::Arc;

pub const FHIR_SD: &str = "http://hl7.org/fhir/StructureDefinition/";

/// Definition extensions that change how content is read. Each lists its current URL, then any
/// deprecated one.
pub mod ext {
    pub const ADDITIONAL_RESOURCE: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/additional-resource"];
    pub const FHIR_TYPE: &[&str] =
        &["http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type"];
    pub const JSON_NAME: &[&str] = &[
        "http://hl7.org/fhir/tools/StructureDefinition/json-name",
        "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-json-name",
    ];
    pub const JSON_KEY: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/json-property-key"];
    pub const JSON_EMPTY: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/json-empty-behavior"];
    pub const JSON_NULLABLE: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/json-nullable"];
    pub const JSON_PRIMITIVE_CHOICE: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/json-primitive-choice"];
    pub const IMPLIED_PREFIX: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/implied-string-prefix"];
    pub const TYPE_SPECIFIER: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/type-specifier"];
    pub const DEFAULT_TYPE: &[&str] =
        &["http://hl7.org/fhir/StructureDefinition/elementdefinition-defaulttype"];
    /// On a type's profile: the element of the profile that is meant, rather than its root.
    pub const PROFILE_ELEMENT: &[&str] =
        &["http://hl7.org/fhir/StructureDefinition/elementdefinition-profile-element"];
    /// On a type's profile: how much of the profile's root was merged into this element (`full`,
    /// `partial` or `none`).
    pub const TYPE_PROFILE_CONSTRAINTS: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/type-profile-constraints"];
    /// Marks a type slice that was added so that closing the slicing excludes no type.
    pub const IMPLIED_TYPE_SLICE: &[&str] =
        &["http://hl7.org/fhir/tools/StructureDefinition/implied-type-slice"];
    pub const IMPOSE_PROFILE: &[&str] =
        &["http://hl7.org/fhir/StructureDefinition/structuredefinition-imposeProfile"];
    pub const TYPE_CHARACTERISTICS: &[&str] =
        &["http://hl7.org/fhir/StructureDefinition/structuredefinition-type-characteristics"];
}

/// Canonical URL for a type name; absolute URLs are returned as they are.
pub fn type_url(name: &str) -> String {
    if is_absolute_url(name) {
        name.to_string()
    } else {
        format!("{FHIR_SD}{name}")
    }
}

/// Whether text is a URL with a scheme, by Java's rather loose rule.
pub fn is_absolute_url(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, details)| {
        let known = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_[]".contains(c);
        let token = scheme.starts_with(|c: char| c.is_ascii_lowercase()) && scheme.chars().all(known);
        token && !details.is_empty() && !details.contains(' ')
    })
}

/// The extension with the first of these URLs that is present.
pub fn extension<'a>(node: &'a Node, urls: &[&str]) -> Option<&'a Node> {
    let list = node.list("extension");
    urls.iter().find_map(|u| list.iter().find(|e| e.str_at("url") == Some(u)))
}

/// The primitive `value[x]` of an extension.
pub fn extension_text<'a>(node: &'a Node, urls: &[&str]) -> Option<&'a str> {
    tree::value_text(extension(node, urls)?)
}

/// Why Java cannot tell the name in JSON. One without a value is like none (`json-name-without-a-value`).
fn json_name_fault(node: &Node) -> Option<String> {
    tree::stated_extension_text(node, ext::JSON_NAME[0]).err()
}

/// Whether one of these extensions is there, and be it one that modifies the element.
pub fn has_extension(node: &Node, urls: &[&str]) -> bool {
    urls.iter().any(|u| tree::has_extension(node, u))
}

fn text(node: &Node, name: &str) -> Option<String> {
    node.get(name)?.primitive_text().filter(|s| !s.is_empty()).map(str::to_string)
}

/// The text, even if it is empty: `""`, which only definitions of R6 keep.
fn raw_text(node: &Node, name: &str) -> Option<String> {
    node.get(name)?.primitive_text().map(str::to_string)
}

/// How Java writes a value that is not there. It is also what it then looks for, and does not find.
pub const NULL: &str = "null";

/// The text, or `null` for a property that is there with an id or extensions alone.
fn text_or_null(node: &Node, name: &str) -> Option<String> {
    text(node, name).or_else(|| tree::has(node, name).then(|| NULL.to_string()))
}

/// The texts of a list, which is not there for Java if all its items are empty. Otherwise an item can be an empty text,
/// or have no value, for which `null` stands.
fn texts_or(node: &Node, name: &str, null: &str) -> Vec<String> {
    let items = tree::primitives(node, name);
    let is_there = |p: &tree::Primitive| p.text().is_some_and(|t| !t.is_empty()) || p.extra.as_ref().is_some_and(|e| !tree::is_empty(e));
    match items.iter().any(is_there) {
        true => items.iter().map(|p| p.text().unwrap_or(null).to_string()).collect(),
        false => Vec::new(),
    }
}

fn is_true(node: &Node, name: &str) -> bool {
    node.get(name).and_then(Node::primitive_text) == Some("true")
}

fn integer(node: &Node, name: &str) -> Option<i32> {
    node.get(name)?.primitive_text()?.parse_number().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdKind {
    Primitive,
    Complex,
    Resource,
    Logical,
}

/// Where an extension may be used.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionContext {
    /// `fhirpath`, `element` or `extension`.
    pub kind: String,
    pub expression: String,
    pub source: Node,
}

/// Snapshot generation outcome, for a structure published without a snapshot.
#[derive(Debug, Default)]
pub struct Generated {
    /// Why there is no snapshot, or why one with content should not be relied on.
    pub error: Option<String>,
    pub messages: Vec<Message>,
    /// Changes of required bindings that were not checked, for want of terminology. For what is in
    /// the context, Java only logs such messages, so nobody needs to look at this.
    pub unchecked: Vec<UncheckedBinding>,
    /// Identities of mappings that derived profiles inherit even if they do not use them.
    pub(crate) lasting_mappings: Vec<String>,
    /// Whether it failed after Java had put a new snapshot in place of the one before, which it then removes.
    pub(crate) is_removed: bool,
    /// The structure with the snapshot that it would have if Java did not fail for a type without a name or a minimum without
    /// a value, if that is all that is wrong.
    pub(crate) mended: Option<Arc<StructureDefinition>>,
}

#[derive(Debug, Clone)]
pub struct StructureDefinition {
    pub url: String,
    pub version: Option<String>,
    pub name: String,
    pub title: Option<String>,
    pub id: Option<String>,
    pub status: Option<String>,
    pub experimental: bool,
    pub fhir_version: Option<String>,
    pub kind: SdKind,
    /// Type name, or a URL for logical models.
    pub type_name: String,
    pub is_abstract: bool,
    pub constraint: bool,
    pub base: Option<String>,
    pub context: Vec<ExtensionContext>,
    pub context_invariants: Vec<String>,
    pub package: Option<Arc<PackageInfo>>,
    /// Empty if there was none and it could not be generated. Whoever asks says with the name of the method what becomes of that.
    snapshot: Arc<Vec<Arc<ElementDefinition>>>,
    pub differential: Arc<Vec<Arc<ElementDefinition>>>,
    /// Set if the snapshot was generated here.
    pub generated: Option<Arc<Generated>>,
    /// Made here for an extension that stands for an element of another version (`snapshot/xver.rs`), and not read.
    pub is_for_other_version: bool,
    /// The rest of the resource: `snapshot.element` and `differential.element` are moved out of it.
    pub source: Node,
}

/// What there is of a structure's snapshot.
pub enum Snapshot<'a> {
    Elements(&'a Arc<Vec<Arc<ElementDefinition>>>),
    /// The structure is there, but no snapshot could be made of it, and why.
    Unreadable(&'a str),
    /// There is none, and none was asked for yet, or there is nothing to say about that.
    None,
}

/// The ways to its elements. Java differs from place to place where a snapshot could not be made, and so do these.
impl StructureDefinition {
    pub fn snapshot(&self) -> Snapshot<'_> {
        match self.generated.as_ref().and_then(|g| g.error.as_deref()) {
            _ if !self.snapshot.is_empty() => Snapshot::Elements(&self.snapshot),
            Some(why) => Snapshot::Unreadable(why),
            None => Snapshot::None,
        }
    }

    pub fn lacks_snapshot(&self) -> bool {
        self.snapshot.is_empty()
    }

    /// For what Java does with each element or looks up by a path or an id: without a snapshot there is nothing to do or to find.
    pub fn elements_or_none(&self) -> &Arc<Vec<Arc<ElementDefinition>>> {
        &self.snapshot
    }

    /// For places where Java asks whether there is a snapshot, or where ours says what Java does without one.
    pub fn root_or_none(&self) -> Option<&Arc<ElementDefinition>> {
        self.snapshot.first()
    }

    /// `getSnapshot().getElementFirstRep()`: without a snapshot, an element without anything, not even a path.
    pub fn root_or_empty(&self) -> Arc<ElementDefinition> {
        self.snapshot.first().cloned().unwrap_or_else(|| Arc::new(ElementDefinition::read(tree::object())))
    }

    /// `getSnapshot().getElementList().get(0)`, which fails without a snapshot.
    pub fn root_or_fail(&self) -> Result<&Arc<ElementDefinition>, String> {
        self.snapshot.first().ok_or_else(|| "Index 0 out of bounds for length 0".to_string())
    }

    /// The same structure with other elements in its snapshot.
    pub(crate) fn with_elements(&self, elements: Vec<Arc<ElementDefinition>>) -> StructureDefinition {
        StructureDefinition { snapshot: Arc::new(elements), ..self.clone() }
    }

    pub fn set_elements(&mut self, elements: Arc<Vec<Arc<ElementDefinition>>>) {
        self.snapshot = elements;
    }

    /// What the structure it is based on is looked for from: nothing if it is the latest version of all.
    pub fn source_for_base(&self) -> Result<Option<&StructureDefinition>, String> {
        Ok(Rule::stated_of(&self.source, "baseDefinition")?.from(self))
    }
}

/// What has to be known about all types, so that not all of them have to be read.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub url: String,
    pub version: Option<String>,
    pub name: String,
    pub type_name: String,
    pub has_type: bool,
    pub base: Option<String>,
    pub kind: SdKind,
    pub constraint: bool,
    pub has_derivation: bool,
    pub is_specialization: bool,
    pub is_abstract: bool,
    pub has_null_version: bool,
}

/// What structures are looked for by, other than their URL.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Traits {
    /// The URL of the structure that it is based on, without a version.
    pub base: Option<String>,
    /// The type that it is for.
    pub type_name: String,
    /// The values of its identifiers.
    pub identifiers: Vec<String>,
}

impl Outline {
    pub fn type_tail(&self) -> &str {
        type_tail(&self.type_name)
    }

    /// `url|version`, or the URL alone when there is no version.
    pub fn versioned_url(&self) -> String {
        versioned(or_null(&self.url), self.version.as_deref(), self.has_null_version)
    }
}

/// What Java writes for a property that is not there.
fn or_null(text: &str) -> &str {
    if text.is_empty() { NULL } else { text }
}

fn type_tail(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn versioned(url: &str, version: Option<&str>, has_null_version: bool) -> String {
    match version {
        Some(v) => format!("{url}|{v}"),
        None if has_null_version => format!("{url}|null"),
        None => url.to_string(),
    }
}

impl StructureDefinition {
    /// The whole resource, with the elements in it.
    pub fn to_node(&self) -> Node {
        let mut all = self.source.clone();
        for (name, elements) in [("snapshot", &self.snapshot), ("differential", &self.differential)] {
            if !elements.is_empty() {
                let elements = elements.iter().map(|e| e.source.clone()).collect();
                tree::set(tree::child_mut(&mut all, name), "element", tree::array(elements));
            }
        }
        all
    }

    pub fn read(mut source: Node, package: Option<Arc<PackageInfo>>) -> StructureDefinition {
        let mut elements = |list: &str| -> Arc<Vec<Arc<ElementDefinition>>> {
            // For R2 and R6 there is no table of the shapes, so nothing has looked at this one.
            let Some(view) = tree::get_mut(&mut source, list).filter(|v| matches!(v.kind, crate::json::Kind::Object(_))) else { return Arc::default() };
            let items = std::mem::take(tree::list_mut(view, "element"));
            tree::remove(view, "element");
            Arc::new(crate::budget::collect(items.into_iter().map(|e| Arc::new(ElementDefinition::read(e)))))
        };
        let (snapshot, differential) = (elements("snapshot"), elements("differential"));
        let text = |name: &str| text(&source, name);
        let contexts = source.list("context").iter().map(|c| ExtensionContext {
            kind: c.str_at("type").unwrap_or_default().to_string(),
            expression: c.str_at("expression").unwrap_or_default().to_string(),
            source: c.clone(),
        });
        // One without a value is an expression that cannot be read.
        let context_invariants = texts_or(&source, "contextInvariant", "");
        StructureDefinition {
            url: text("url").unwrap_or_default(),
            version: text("version"),
            name: text("name").unwrap_or_default(),
            title: text("title"),
            id: text("id"),
            status: text("status"),
            experimental: is_true(&source, "experimental"),
            fhir_version: text("fhirVersion"),
            kind: match source.str_at("kind") {
                Some("primitive-type") => SdKind::Primitive,
                Some("resource") => SdKind::Resource,
                Some("logical") => SdKind::Logical,
                _ => SdKind::Complex,
            },
            type_name: text("type").unwrap_or_default(),
            is_abstract: is_true(&source, "abstract"),
            constraint: source.str_at("derivation") == Some("constraint"),
            base: text("baseDefinition"),
            context: contexts.collect(),
            context_invariants,
            package,
            snapshot,
            differential,
            generated: None,
            is_for_other_version: false,
            source,
        }
    }

    /// The whole resource, with its elements.
    pub fn resource(&self) -> Node {
        let mut node = self.source.clone();
        for (name, elements) in [("snapshot", &self.snapshot), ("differential", &self.differential)] {
            if !elements.is_empty() {
                let items = elements.iter().map(|e| e.source.clone()).collect();
                tree::set(tree::child_mut(&mut node, name), "element", tree::array(items));
            }
        }
        node
    }

    /// `url|version`, or the URL alone when there is no version.
    pub fn versioned_url(&self) -> String {
        versioned(self.shown_url(), self.version.as_deref(), self.has_null_version())
    }

    /// The URL for messages, in which Java writes `null` for one that is not there. The converters drop an empty one, but not
    /// every version is converted.
    pub fn shown_url(&self) -> &str {
        self.shown("url", &self.url)
    }

    pub fn shown_type(&self) -> &str {
        self.shown("type", &self.type_name)
    }

    pub fn shown_name(&self) -> &str {
        self.shown("name", &self.name)
    }

    fn shown<'s>(&'s self, name: &str, text: &'s str) -> &'s str {
        if self.source.str_at(name).is_some() { text } else { or_null(text) }
    }

    /// For Java there is a version, if it has an extension.
    fn has_null_version(&self) -> bool {
        self.version.is_none() && self.source.get("_version").is_some_and(|v| !tree::is_empty(v))
    }

    /// Whether it says that it defines a type. A definition may say neither this nor that it is a profile.
    pub fn is_specialization(&self) -> bool {
        self.source.str_at("derivation") == Some("specialization")
    }

    /// Whether it says what type it is for. An empty text, which only definitions of R6 keep, is a type like others.
    pub fn has_type(&self) -> bool {
        !self.type_name.is_empty() || self.source.str_at("type").is_some()
    }

    pub fn stated_type(&self) -> Option<&str> {
        Some(&*self.type_name).filter(|_| self.has_type())
    }

    pub fn type_tail(&self) -> &str {
        type_tail(&self.type_name)
    }

    /// The type as it begins the paths of the elements: that of a logical model without its address.
    pub fn simple_type(&self) -> &str {
        if self.kind == SdKind::Logical { self.type_tail() } else { &self.type_name }
    }

    pub(crate) fn traits(&self) -> Traits {
        let identifiers = self.source.list("identifier").iter().filter_map(|i| i.str_at("value")).map(str::to_string).collect();
        let base = self.base.as_deref().and_then(|b| b.split('|').next()).map(str::to_string);
        Traits { base, type_name: self.type_name.clone(), identifiers }
    }

    /// The keys and expressions in the snapshot, each key where it comes first.
    pub fn invariants(&self) -> Vec<(String, Option<String>)> {
        let mut known = std::collections::HashSet::new();
        let all = self.snapshot.iter().flat_map(|e| &e.constraints);
        all.filter(|c| known.insert(&c.key)).map(|c| (c.key.clone(), c.expression.clone())).collect()
    }

    pub fn outline(&self) -> Outline {
        let derivation = self.source.get("derivation");
        Outline {
            url: self.url.clone(),
            version: self.version.clone(),
            name: self.name.clone(),
            type_name: self.type_name.clone(),
            has_type: self.has_type(),
            base: self.base.clone(),
            kind: self.kind,
            constraint: self.constraint,
            has_derivation: derivation.is_some(),
            is_specialization: self.is_specialization(),
            is_abstract: self.is_abstract,
            has_null_version: self.has_null_version(),
        }
    }

    /// Title, name or URL, for messages.
    pub fn present(&self) -> String {
        tree::present("StructureDefinition", &self.versioned_url(), Some(&self.source))
    }

    pub fn has_extension(&self, urls: &[&str]) -> bool {
        has_extension(&self.source, urls)
    }

    pub fn is_extension_definition(&self) -> bool {
        self.constraint && self.type_name == "Extension"
    }

    fn extension_value(&self) -> Option<&Arc<ElementDefinition>> {
        let value = |e: &&Arc<ElementDefinition>| {
            e.path == "Extension.value" || e.path == "Extension.value[x]"
        };
        self.snapshot.iter().find(value)
    }

    /// The structure for content: the mended one, where Java's has no snapshot.
    pub(crate) fn for_content(self: Arc<Self>) -> Arc<Self> {
        let mended = self.generated.as_ref().filter(|_| self.snapshot.is_empty()).and_then(|g| g.mended.clone());
        mended.unwrap_or(self)
    }

    /// An extension that has a value rather than nested extensions.
    /// Whether there is a snapshot for Java, which then makes none: also one that has only an id or extensions.
    pub fn has_snapshot(&self) -> bool {
        !self.snapshot.is_empty() || self.generated.is_none() && tree::has(&self.source, "snapshot")
    }

    pub fn is_simple_extension(&self) -> bool {
        self.is_extension_definition() && self.extension_value().is_some_and(|v| !v.prohibited())
    }

    pub fn is_complex_extension(&self) -> bool {
        self.is_extension_definition() && self.extension_value().is_none_or(|v| v.prohibited())
    }

    pub fn is_modifier_extension(&self) -> bool {
        let elements = match self.snapshot.is_empty() {
            true => &self.differential,
            false => &self.snapshot,
        };
        elements.iter().find(|e| e.path == "Extension").is_some_and(|e| e.is_modifier)
    }

    pub fn index_of(&self, element: &ElementDefinition) -> Option<usize> {
        self.snapshot.iter().position(|e| std::ptr::eq(e.as_ref(), element))
    }

    /// As [`Self::index_of`], but an element of another copy of the structure is found by its id: the last one that has it.
    pub fn index_like(&self, element: &ElementDefinition) -> Option<usize> {
        let by_id = || self.snapshot.iter().rposition(|e| !e.id.is_empty() && e.id == element.id);
        self.index_of(element).or_else(by_id)
    }

    pub fn element_by_id(&self, id: &str) -> Option<&Arc<ElementDefinition>> {
        self.snapshot.iter().find(|e| e.id == id)
    }

    /// Direct children of the element at `index`, by path.
    pub fn children(&self, index: usize) -> Vec<Arc<ElementDefinition>> {
        // A structure whose snapshot could not be made has none.
        let Some(element) = self.snapshot.get(index) else { return Vec::new() };
        let prefix = format!("{}.", element.path);
        self.snapshot[index + 1..]
            .iter()
            .map_while(|e| e.path.strip_prefix(&prefix).map(|tail| (e, tail)))
            .filter(|(_, tail)| !tail.contains('.'))
            .map(|(e, _)| e.clone())
            .collect()
    }

    /// The slices of the element at `index`: later elements with the same path, up to the first
    /// element that is neither a slice nor inside one.
    pub fn slices(&self, index: usize) -> Vec<Arc<ElementDefinition>> {
        let Some(element) = self.snapshot.get(index) else { return Vec::new() };
        let path = &element.path;
        let tail = |e: &'_ Arc<ElementDefinition>| {
            e.path.strip_prefix(path.as_str()).map(|t| (e.clone(), t.is_empty(), t.starts_with('.')))
        };
        self.snapshot[index + 1..]
            .iter()
            .map_while(|e| tail(e).filter(|(_, same, inside)| *same || *inside))
            .filter(|(_, same, _)| *same)
            .map(|(e, _, _)| e)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeRef {
    /// Type name after resolving FHIRPath system types to the FHIR type they stand for.
    pub code: String,
    pub raw_code: String,
    pub profiles: Vec<String>,
    pub target_profiles: Vec<String>,
    /// `contained`, `referenced` or `bundled`.
    pub aggregation: Vec<String>,
    /// `either`, `independent` or `specific`.
    pub versioning: Option<String>,
    pub source: Node,
}

impl TypeRef {
    /// `getWorkingCode()`: nothing if none is stated.
    pub fn stated_code(&self) -> Option<&str> {
        Some(self.code.as_str()).filter(|c| !c.is_empty())
    }

    /// What one of its profiles or target profiles is looked for from: nothing if it is the latest version of all.
    pub fn source_for<'a>(&self, url: &str, sd: &'a StructureDefinition) -> Result<Option<&'a StructureDefinition>, String> {
        self.source_by(Rule::stated_at, url, sd)
    }

    /// The same while a snapshot is made, where Java shows what it says about an extension without a value.
    pub fn source_in_snapshot<'a>(&self, url: &str, sd: &'a StructureDefinition) -> Result<Option<&'a StructureDefinition>, String> {
        self.source_by(Rule::at, url, sd)
    }

    fn source_by<'a>(&self, read: impl Fn(&Node, &str, usize) -> Result<Rule, String>, url: &str, sd: &'a StructureDefinition) -> Result<Option<&'a StructureDefinition>, String> {
        let at = |list: &[String]| list.iter().position(|u| u == url);
        let rule = match (at(&self.profiles), at(&self.target_profiles)) {
            (Some(i), _) => read(&self.source, "profile", i)?,
            (None, Some(i)) => read(&self.source, "targetProfile", i)?,
            (None, None) => Rule::Default,
        };
        Ok(rule.from(sd))
    }

    /// The primitive value of an extension on the profile at `index`.
    pub fn profile_extension(&self, index: usize, urls: &[&str]) -> Option<&str> {
        extension_text(self.source.list("_profile").get(index)?, urls)
    }

    pub fn target_profile_extension(&self, index: usize, urls: &[&str]) -> Option<&str> {
        extension_text(self.source.list("_targetProfile").get(index)?, urls)
    }

    /// Whether nothing says which type this is. An extension that says "", which only R6 keeps, says something.
    pub fn is_unknown(&self) -> bool {
        self.code.is_empty() && working_code(&self.source).is_none()
    }

    /// `code{profiles}(targets)`, as used in messages.
    pub fn describe(&self) -> String {
        let mut text = self.raw_code.clone();
        if !self.profiles.is_empty() {
            text += &format!("{{{}}}", self.profiles.join("|"));
        }
        if !self.target_profiles.is_empty() {
            text += &format!("({})", self.target_profiles.join("|"));
        }
        text
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscriminatorKind {
    Value,
    Exists,
    Pattern,
    Type,
    Profile,
    Position,
}

impl DiscriminatorKind {
    pub fn code(self) -> &'static str {
        match self {
            DiscriminatorKind::Value => "value",
            DiscriminatorKind::Exists => "exists",
            DiscriminatorKind::Pattern => "pattern",
            DiscriminatorKind::Type => "type",
            DiscriminatorKind::Profile => "profile",
            DiscriminatorKind::Position => "position",
        }
    }

    fn from_code(code: &str) -> Option<DiscriminatorKind> {
        use DiscriminatorKind::*;
        [Value, Exists, Pattern, Type, Profile, Position].into_iter().find(|k| k.code() == code)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Discriminator {
    /// Absent if missing or not a known code.
    pub kind: Option<DiscriminatorKind>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlicingRules {
    Closed,
    Open,
    OpenAtEnd,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Slicing {
    pub discriminators: Vec<Discriminator>,
    pub description: Option<String>,
    pub ordered: Option<bool>,
    pub rules: Option<SlicingRules>,
}

/// The JSON of each is the item at the same index of `constraint` in the element's `source`.
#[derive(Debug, Clone, PartialEq)]
pub struct Constraint {
    pub key: String,
    /// `error` or `warning`.
    pub severity: Option<String>,
    pub human: Option<String>,
    pub expression: Option<String>,
    /// Whether the expression is there with an id or extensions alone, which Java tries to read.
    pub has_no_expression: bool,
    /// The structure that defines the constraint.
    pub source: Option<String>,
    pub suppress: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BindingStrength {
    Example,
    Preferred,
    Extensible,
    Required,
}

impl BindingStrength {
    pub fn code(self) -> &'static str {
        match self {
            BindingStrength::Example => "example",
            BindingStrength::Preferred => "preferred",
            BindingStrength::Extensible => "extensible",
            BindingStrength::Required => "required",
        }
    }

    pub fn from_code(code: &str) -> Option<BindingStrength> {
        use BindingStrength::*;
        [Example, Preferred, Extensible, Required].into_iter().find(|s| s.code() == code)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdditionalBinding {
    pub key: Option<String>,
    /// `maximum`, `minimum`, `required`, `extensible`, `candidate`, `current`, `preferred`, ...
    pub purpose: Option<String>,
    pub value_set: Option<String>,
    pub documentation: Option<String>,
    pub short_doco: Option<String>,
    /// UsageContexts in which the binding applies; always, if empty.
    pub usage: Vec<Node>,
    /// Whether one of the values has to meet the binding, rather than all of them.
    pub any: bool,
    pub source: Node,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub strength: Option<BindingStrength>,
    pub description: Option<String>,
    pub value_set: Option<String>,
    pub additional: Vec<AdditionalBinding>,
    pub source: Node,
}

#[derive(Debug, Clone)]
pub struct ElementDefinition {
    pub id: String,
    pub path: String,
    pub slice_name: Option<String>,
    /// Whether there is a name of a slice without a value, only with an id or extensions.
    has_empty_slice_name: bool,
    pub min: Option<i32>,
    pub max: Option<String>,
    pub base_path: Option<String>,
    pub base_min: Option<i32>,
    pub base_max: Option<String>,
    pub slicing: Option<Slicing>,
    pub short: Option<String>,
    pub types: Vec<TypeRef>,
    pub content_reference: Option<String>,
    pub max_length: Option<i32>,
    /// Keys of constraints in ancestors that this element affects.
    pub conditions: Vec<String>,
    pub constraints: Vec<Constraint>,
    pub binding: Option<Binding>,
    pub must_support: bool,
    pub must_have_value: bool,
    pub value_alternatives: Vec<String>,
    pub is_modifier: bool,
    pub is_modifier_reason: Option<String>,
    pub is_summary: bool,
    /// `xmlAttr`, `xmlText`, `typeAttr`, `cdaText` or `xhtml`.
    pub representation: Vec<String>,
    pub json_name: Option<String>,
    /// Why Java fails when it needs the name in JSON.
    pub json_name_fault: Option<String>,
    /// The child whose value is the name of the JSON property. It is empty if the extension says so without a value.
    pub json_key: Option<String>,
    pub implied_prefix: Option<String>,
    pub nullable: bool,
    pub can_be_empty: bool,
    pub primitive_choice: bool,
    pub has_type_specifier: bool,
    pub source: Node,
    /// The snapshot generator added the slicing, so it may still adjust this element's minimum.
    pub(crate) auto_added_slicing: bool,
}

impl ElementDefinition {
    pub fn additional_bindings(&self) -> &[AdditionalBinding] {
        self.binding.as_ref().map_or(&[], |b| &b.additional)
    }

    pub fn read(mut source: Node) -> ElementDefinition {
        renew_encoded(&mut source);
        drop_strangers(&mut source);
        let base = source.get("base");
        let texts = |name: &str| tree::texts(&source, name).into_iter().map(str::to_string).collect();
        ElementDefinition {
            id: text(&source, "id").unwrap_or_default(),
            path: text(&source, "path").unwrap_or_default(),
            slice_name: text(&source, "sliceName"),
            has_empty_slice_name: text(&source, "sliceName").is_none() && tree::has(&source, "sliceName"),
            min: integer(&source, "min"),
            max: raw_text(&source, "max"),
            base_path: base.and_then(|b| text(b, "path")),
            base_min: base.and_then(|b| integer(b, "min")),
            // One without a value is not 1.
            base_max: base.filter(|b| tree::has(b, "max")).map(|b| text(b, "max").unwrap_or_default()),
            slicing: source.get("slicing").map(read_slicing),
            short: text(&source, "short"),
            types: source.list("type").iter().map(read_type).collect(),
            content_reference: text(&source, "contentReference"),
            max_length: integer(&source, "maxLength"),
            conditions: texts("condition"),
            constraints: source.list("constraint").iter().map(read_constraint).collect(),
            binding: source.get("binding").map(read_binding),
            must_support: is_true(&source, "mustSupport"),
            must_have_value: is_true(&source, "mustHaveValue"),
            value_alternatives: texts("valueAlternatives"),
            is_modifier: is_true(&source, "isModifier"),
            is_modifier_reason: text(&source, "isModifierReason"),
            is_summary: is_true(&source, "isSummary"),
            representation: texts("representation"),
            json_name: extension_text(&source, ext::JSON_NAME).map(str::to_string),
            json_name_fault: json_name_fault(&source),
            json_key: has_extension(&source, ext::JSON_KEY).then(|| extension_text(&source, ext::JSON_KEY).unwrap_or_default().to_string()),
            // Java puts even one without a value before the text.
            implied_prefix: has_extension(&source, ext::IMPLIED_PREFIX).then(|| extension_text(&source, ext::IMPLIED_PREFIX).unwrap_or(NULL).to_string()),
            nullable: tree::is_flagged(&source, ext::JSON_NULLABLE),
            can_be_empty: has_extension(&source, ext::JSON_EMPTY)
                && extension_text(&source, ext::JSON_EMPTY) != Some("absent"),
            primitive_choice: tree::is_flagged(&source, ext::JSON_PRIMITIVE_CHOICE),
            has_type_specifier: has_extension(&source, ext::TYPE_SPECIFIER),
            source,
            auto_added_slicing: false,
        }
    }

    /// Whether it has a path. An empty text, which only definitions of R6 keep, is one like others.
    pub fn has_path(&self) -> bool {
        !self.path.is_empty() || self.source.str_at("path").is_some()
    }

    /// Whether it is a slice for Java, even if the name has no value.
    pub fn has_slice_name(&self) -> bool {
        self.slice_name.is_some() || self.has_empty_slice_name
    }

    /// The id for messages, in which Java writes `null` for one that is not there.
    pub fn shown_id(&self) -> &str {
        match self.id.is_empty() && self.source.str_at("id").is_none() {
            true => NULL,
            false => &self.id,
        }
    }

    pub fn tail(&self) -> &str {
        // Paths are short, and this is asked very often.
        let dot = self.path.as_bytes().iter().rposition(|b| *b == b'.');
        dot.map_or(&self.path, |at| &self.path[at + 1..])
    }

    /// The reference to the content of another element, also an empty one: where Java only asks whether there is one, it
    /// follows that, too. Only definitions of R6 keep it.
    pub fn stated_reference(&self) -> Option<&str> {
        let empty = || self.source.get("contentReference")?.primitive_text().filter(|text| text.is_empty());
        self.content_reference.as_deref().or_else(empty)
    }

    /// The type shared by all alternatives, if they agree.
    pub fn single_type(&self) -> Option<&str> {
        let first = &self.types.first()?.code;
        self.types.iter().all(|t| t.code == *first).then_some(first)
    }

    /// Type names, separated by commas.
    pub fn type_summary(&self) -> String {
        let codes: Vec<&str> =
            self.types.iter().map(|t| t.code.as_str()).filter(|c| !c.is_empty()).collect();
        codes.join(", ")
    }

    /// Whether the base definition lets this repeat.
    pub fn repeats(&self) -> bool {
        self.base_max.as_ref().or(self.max.as_ref()).map(String::as_str) != Some("1")
    }

    /// Minimum cardinality; 0 if not stated.
    pub fn min(&self) -> i32 {
        self.min.unwrap_or(0)
    }

    /// Maximum cardinality as a number. Fails if it is not one.
    pub fn max(&self) -> Result<i32, String> {
        parse_max(self.max.as_deref())
    }

    pub fn prohibited(&self) -> bool {
        self.max.as_deref() == Some("0")
    }

    pub fn id_or_path(&self) -> &str {
        if self.id.is_empty() { &self.path } else { &self.id }
    }

    pub fn has_extension(&self, urls: &[&str]) -> bool {
        has_extension(&self.source, urls)
    }

    pub fn extension_text(&self, urls: &[&str]) -> Option<&str> {
        extension_text(&self.source, urls)
    }

    pub fn fixed(&self) -> Option<Choice<'_>> {
        tree::choice(&self.source, "fixed")
    }

    pub fn pattern(&self) -> Option<Choice<'_>> {
        tree::choice(&self.source, "pattern")
    }

    pub fn default_value(&self) -> Option<Choice<'_>> {
        tree::choice(&self.source, "defaultValue")
    }

    pub fn min_value(&self) -> Option<Choice<'_>> {
        tree::choice(&self.source, "minValue")
    }

    pub fn max_value(&self) -> Option<Choice<'_>> {
        tree::choice(&self.source, "maxValue")
    }
}

/// The FHIR type that a type reference stands for, given that R4 and later describe the values of
/// primitives with FHIRPath or XML schema types.
pub fn working_code(node: &Node) -> Option<&str> {
    let raw = node.get("code").and_then(Node::primitive_text).filter(|code| !code.is_empty());
    if ext::FHIR_TYPE.iter().any(|u| tree::has_extension(node, u)) {
        return extension_text(node, ext::FHIR_TYPE);
    }
    // Java ignores case for most of these, and published definitions have `xsd:anyUri`.
    let xml = tree::extra(node, "code").and_then(|c| extension_text(c, &[XML_TYPE]));
    xml.and_then(known_xml_type).or(raw)
}

const XML_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-xml-type";

fn known_xml_type(name: &str) -> Option<&'static str> {
    Some(match name {
        "xsd:token" => "code",
        "xsd:boolean" => "boolean",
        "xsd:string" => "string",
        "xsd:time" => "time",
        "xsd:int" => "integer",
        "xsd:decimal OR xsd:double" => "decimal",
        _ => match name.to_lowercase().as_str() {
            // No text: names of formats.
            "xsd:gyear or xsd:gyearmonth or xsd:date or xsd:datetime" => "dateTime",
            "xsd:gyear or xsd:gyearmonth or xsd:date" => "date",
            "xsd:datetime" => "instant",
            "xsd:decimal" => "decimal",
            "xsd:base64binary" => "base64Binary",
            "xsd:positiveinteger" => "positiveInt",
            "xsd:nonnegativeinteger" => "unsignedInt",
            "xsd:anyuri" => "uri",
            "xhtml:div" => "xhtml",
            _ => return None,
        },
    })
}

/// Why Java cannot say what FHIR type a type reference stands for, and whether what it throws is an `Error`.
pub fn unclear_code(node: &Node) -> Option<(String, bool)> {
    unclear_code_by(node, tree::only_extension_text)
}

/// The same while content is validated, where an extension without a value says nothing.
pub fn unclear_code_in_use(node: &Node) -> Option<(String, bool)> {
    unclear_code_by(node, tree::stated_extension_text)
}

fn unclear_code_by<'a>(node: &'a Node, read: fn(&'a Node, &str) -> Result<Option<&'a str>, String>) -> Option<(String, bool)> {
    if let Some(url) = ext::FHIR_TYPE.iter().find(|u| tree::has_extension(node, u)) {
        return read(node, url).err().map(|text| (text, false));
    }
    let code = tree::extra(node, "code").filter(|c| tree::has_extension(c, XML_TYPE))?;
    match read(code, XML_TYPE) {
        Err(text) => Some((text, false)),
        Ok(name) => name.and_then(known_xml_type).is_none().then(|| (format!("Unknown xml type '{}'", name.unwrap_or("null")), true)),
    }
}

/// Takes names that FHIR does not have out of the parts of an element's definition. Java's classes have no place for them, so a part
/// with nothing else is empty for it.
fn drop_strangers(element: &mut Node) {
    /// What a part has beside an id and extensions.
    fn names_in(part: &str) -> &'static [&'static str] {
        match part {
            "slicing" => &["discriminator", "description", "ordered", "rules"],
            "discriminator" => &["type", "path"],
            "base" => &["path", "min", "max"],
            "type" => &["code", "profile", "targetProfile", "aggregation", "versioning"],
            "example" => &["label"],
            "constraint" => &["key", "requirements", "severity", "suppress", "human", "expression", "xpath", "source"],
            "binding" => &["strength", "description", "valueSet", "valueSetUri", "valueSetReference", "additional"],
            "additional" => &["key", "purpose", "valueSet", "documentation", "shortDoco", "usage", "any"],
            "mapping" => &["identity", "language", "map", "comment"],
            _ => &[],
        }
    }
    fn clean(part: &str, node: &mut Node) {
        if let Some(items) = tree::items_mut(node) {
            return items.iter_mut().for_each(|item| clean(part, item));
        }
        let known = names_in(part);
        let is_known = |name: &str| {
            let name = name.strip_prefix('_').unwrap_or(name);
            known.contains(&name) || matches!(name, "id" | "extension") || part == "example" && name.starts_with("value")
        };
        let Some(props) = tree::props(node) else { return };
        if !props.iter().all(|p| is_known(&p.name)) {
            props.retain(|p| is_known(&p.name));
        }
        let inner = match part {
            "slicing" => "discriminator",
            "binding" => "additional",
            _ => return,
        };
        props.iter_mut().filter(|p| p.name == inner).for_each(|p| clean(inner, &mut p.value));
    }
    let is_part = |name: &str| matches!(name, "slicing" | "base" | "type" | "example" | "constraint" | "binding" | "mapping");
    let props = tree::props(element).into_iter().flatten();
    props.filter(|p| is_part(&p.name)).for_each(|p| clean(&p.name, &mut p.value));
}

/// Encoded values of an element's definition, which are not kept as they were written.
fn renew_encoded(element: &mut Node) {
    let renew = |node: &mut Node, name: &str| {
        let Some(new) = node.str_at(name).map(renew_base64) else { return };
        if new.is_empty() {
            tree::remove(node, name);
        } else {
            tree::set(node, name, tree::string(&new));
        }
    };
    let named = |suffix: &str| {
        let names = element.as_object().into_iter().flat_map(|o| &o.props).map(|p| &p.name);
        names.filter(|n| n.ends_with(suffix)).cloned().collect::<Vec<_>>()
    };
    let (values, attachments) = (named("Base64Binary"), named("Attachment"));
    for name in values {
        renew(element, &name);
    }
    for name in attachments {
        let Some(attachment) = tree::get_mut(element, &name) else { continue };
        renew(attachment, "data");
        renew(attachment, "hash");
    }
}

fn read_type(node: &Node) -> TypeRef {
    let texts = |name: &str| texts_or(node, name, NULL);
    TypeRef {
        code: working_code(node).unwrap_or_default().to_string(),
        raw_code: text(node, "code").unwrap_or_default(),
        profiles: texts("profile"),
        target_profiles: texts("targetProfile"),
        aggregation: texts("aggregation"),
        versioning: text(node, "versioning"),
        source: node.clone(),
    }
}

fn read_slicing(node: &Node) -> Slicing {
    let discriminators = node.list("discriminator").iter().map(|d| Discriminator {
        kind: d.str_at("type").and_then(DiscriminatorKind::from_code),
        path: raw_text(d, "path"),
    });
    // Java does not count those without content, unless there are others.
    let has_any = node.list("discriminator").iter().any(|d| !tree::is_empty(d));
    Slicing {
        discriminators: if has_any { discriminators.collect() } else { Vec::new() },
        description: text(node, "description"),
        ordered: node.get("ordered").map(|_| is_true(node, "ordered")),
        rules: match node.str_at("rules") {
            Some("closed") => Some(SlicingRules::Closed),
            Some("open") => Some(SlicingRules::Open),
            Some("openAtEnd") => Some(SlicingRules::OpenAtEnd),
            _ => None,
        },
    }
}

fn read_constraint(node: &Node) -> Constraint {
    Constraint {
        // As Java writes a key that is missing.
        key: text(node, "key").unwrap_or_else(|| "null".into()),
        severity: text(node, "severity"),
        human: raw_text(node, "human"),
        expression: text(node, "expression"),
        has_no_expression: text(node, "expression").is_none() && tree::has(node, "expression"),
        source: text(node, "source"),
        suppress: is_true(node, "suppress"),
    }
}

fn read_binding(node: &Node) -> Binding {
    let additional = node.list("additional").iter().map(|a| AdditionalBinding {
        key: text(a, "key"),
        purpose: text(a, "purpose"),
        value_set: text_or_null(a, "valueSet"),
        documentation: text(a, "documentation"),
        short_doco: text(a, "shortDoco"),
        usage: a.list("usage").to_vec(),
        any: is_true(a, "any"),
        source: a.clone(),
    });
    Binding {
        strength: node.str_at("strength").and_then(BindingStrength::from_code),
        description: text(node, "description"),
        value_set: text_or_null(node, "valueSet"),
        additional: additional.collect(),
        source: node.clone(),
    }
}

/// Java's `getMaxAsInt`: `*` is the largest integer, and what is not a number is an exception.
pub fn parse_max(max: Option<&str>) -> Result<i32, String> {
    match max {
        Some("*") => Ok(i32::MAX),
        Some(text) => text.parse_number().map_err(|_| format!("For input string: \"{text}\"")),
        None => Err("Cannot parse null string".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn encoded_values_are_written_anew() {
        let read = |rest: &str| ElementDefinition::read(crate::json::parse(&format!(r#"{{"path":"P.x",{rest}}}"#)).unwrap());
        let fixed = read(r#""fixedBase64Binary":"Y R = =""#);
        assert_eq!(fixed.fixed().unwrap().text(), Some("YQ=="));
        assert!(read(r#""fixedBase64Binary":"=""#).fixed().is_none());
        let pattern = read(r#""patternAttachment":{"data":"a-_b","title":"a-_b"}"#);
        let value = pattern.pattern().unwrap().value.unwrap();
        assert_eq!((value.str_at("data"), value.str_at("title")), (Some("a+/b"), Some("a-_b")));
    }

    #[test]
    fn names_that_fhir_does_not_have_are_passed_over() {
        let read = |rest: &str| ElementDefinition::read(crate::json::parse(&format!(r#"{{"path":"P.x",{rest}}}"#)).unwrap()).source.to_string();
        let same = |given: &str, kept: &str| assert_eq!(read(given), read(kept));
        same(r#""type":[{"url":"u","valueString":"x"},{"code":"string","nope":1}]"#, r#""type":[{},{"code":"string"}]"#);
        same(r#""slicing":{"discriminator":[{"path":"url","nope":{}}],"nope":[]}"#, r#""slicing":{"discriminator":[{"path":"url"}]}"#);
        same(r#""binding":{"additional":[{"any":true,"x":1}],"code":"x"}"#, r#""binding":{"additional":[{"any":true}]}"#);
        let whole = r#""binding":{"id":"a","_strength":{"id":"b"},"extension":[{"url":"u"}]},"example":[{"label":"l","valueCoding":{"code":"x"}}]"#;
        assert!(read(whole).contains("valueCoding") && read(whole).contains("_strength"));
    }

    #[test]
    fn what_has_no_value_can_be_there() {
        let read = |rest: &str| ElementDefinition::read(crate::json::parse(&format!(r#"{{"path":"P.x",{rest}}}"#)).unwrap());
        let slice = read(r#""_sliceName":{"id":"a"}"#);
        assert_eq!((slice.has_slice_name(), slice.slice_name), (true, None));
        let key = "http://hl7.org/fhir/tools/StructureDefinition/json-property-key";
        assert_eq!(read(&format!(r#""extension":[{{"url":"{key}"}}]"#)).json_key.as_deref(), Some(""));
        let discriminators = |list: &str| read(&format!(r#""slicing":{{"discriminator":[{list}]}}"#)).slicing.unwrap().discriminators.len();
        // One without content counts only beside others.
        assert_eq!(["{}", "{},{}", r#"{},{"path":"a"}"#].map(discriminators), [0, 0, 2]);
    }

    #[test]
    fn reads_types_of_values() {
        let code = |xml: &str| {
            let url = "http://hl7.org/fhir/StructureDefinition/structuredefinition-xml-type";
            let text = format!(r#"{{"_code":{{"extension":[{{"url":"{url}","valueString":"{xml}"}}]}}}}"#);
            working_code(&crate::json::parse(&text).unwrap()).map(str::to_string)
        };
        assert_eq!(code("xsd:anyUri").as_deref(), Some("uri"));
        assert_eq!(code("xsd:Token"), None);
    }

    #[test]
    fn reads_elements() {
        let source = parse(
            r#"{"url":"u","type":"T","derivation":"constraint","snapshot":{"element":[
            {"id":"T","path":"T"},
            {"id":"T.a","path":"T.a","min":1,"max":"*","slicing":{"rules":"open",
              "discriminator":[{"type":"value","path":"url"}]},"fixedUri":"x"},
            {"id":"T.a:s","path":"T.a","sliceName":"s"},
            {"id":"T.a:s.b","path":"T.a.b","type":[{"code":"http://hl7.org/fhirpath/System.String",
              "extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type","valueUrl":"id"}]}]},
            {"id":"T.ab","path":"T.ab"}]}}"#,
        );
        let sd = StructureDefinition::read(source.unwrap(), None);
        let a = &sd.snapshot[1];
        assert_eq!((a.min(), a.max(), a.fixed().unwrap().type_name), (1, Ok(i32::MAX), "uri"));
        let slicing = a.slicing.as_ref().unwrap();
        assert_eq!(slicing.discriminators[0].kind, Some(DiscriminatorKind::Value));
        assert_eq!(sd.slices(1).len(), 1);
        assert_eq!(sd.children(0).len(), 3);
        assert_eq!(sd.snapshot[3].types[0].code, "id");
        assert!(sd.source.get("snapshot").unwrap().get("element").is_none());
    }
}
