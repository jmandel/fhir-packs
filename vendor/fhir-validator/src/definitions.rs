//! StructureDefinitions and ElementDefinitions, read into typed form for the validator.
//!
//! The source JSON is kept alongside, for content the validator only passes through or compares. It
//! has the R6 shape: see `convert`.

use crate::fhirpath::text::renew_base64;
use crate::json::Node;
use crate::package::PackageInfo;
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

fn flag(node: &Node, urls: &[&str]) -> bool {
    extension_text(node, urls) == Some("true")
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
    node.get(name)?.primitive_text()?.parse().ok()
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
    /// Empty if there was none and it could not be generated; see `generated`.
    pub snapshot: Arc<Vec<Arc<ElementDefinition>>>,
    pub differential: Arc<Vec<Arc<ElementDefinition>>>,
    /// Set if the snapshot was generated here.
    pub generated: Option<Arc<Generated>>,
    /// The rest of the resource: `snapshot.element` and `differential.element` are moved out of it.
    pub source: Node,
}

/// What has to be known about all types, so that not all of them have to be read.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub url: String,
    pub version: Option<String>,
    pub name: String,
    pub type_name: String,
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
        versioned(&self.url, self.version.as_deref(), self.has_null_version)
    }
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
            let Some(view) = tree::get_mut(&mut source, list) else { return Arc::default() };
            let items = std::mem::take(tree::list_mut(view, "element"));
            tree::remove(view, "element");
            Arc::new(items.into_iter().map(|e| Arc::new(ElementDefinition::read(e))).collect())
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
        versioned(&self.url, self.version.as_deref(), self.has_null_version())
    }

    /// For Java there is a version, if it has an extension.
    fn has_null_version(&self) -> bool {
        self.version.is_none() && self.source.get("_version").is_some_and(|v| !tree::is_empty(v))
    }

    /// Whether it says that it defines a type. A definition may say neither this nor that it is a profile.
    pub fn is_specialization(&self) -> bool {
        self.source.str_at("derivation") == Some("specialization")
    }

    pub fn type_tail(&self) -> &str {
        type_tail(&self.type_name)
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
        extension(&self.source, urls).is_some()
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
    /// The primitive value of an extension on the profile at `index`.
    pub fn profile_extension(&self, index: usize, urls: &[&str]) -> Option<&str> {
        extension_text(self.source.list("_profile").get(index)?, urls)
    }

    pub fn target_profile_extension(&self, index: usize, urls: &[&str]) -> Option<&str> {
        extension_text(self.source.list("_targetProfile").get(index)?, urls)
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

/// Java cannot read a minimum that has extensions and no value.
pub fn has_readable_min(node: &Node) -> Result<(), String> {
    if node.get("min").is_none() && tree::extra(node, "min").is_some_and(|e| !tree::is_empty(e)) {
        let call = "org.hl7.fhir.model.core.UnsignedIntType.getValue()";
        return Err(format!("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"{call}\" is null"));
    }
    Ok(())
}

impl ElementDefinition {
    pub fn read(mut source: Node) -> ElementDefinition {
        renew_encoded(&mut source);
        let base = source.get("base");
        let texts = |name: &str| tree::texts(&source, name).into_iter().map(str::to_string).collect();
        ElementDefinition {
            id: text(&source, "id").unwrap_or_default(),
            path: text(&source, "path").unwrap_or_default(),
            slice_name: text(&source, "sliceName"),
            has_empty_slice_name: text(&source, "sliceName").is_none() && tree::has(&source, "sliceName"),
            min: integer(&source, "min"),
            max: text(&source, "max"),
            base_path: base.and_then(|b| text(b, "path")),
            base_min: base.and_then(|b| integer(b, "min")),
            base_max: base.and_then(|b| text(b, "max")),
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
            json_key: extension(&source, ext::JSON_KEY).map(|_| extension_text(&source, ext::JSON_KEY).unwrap_or_default().to_string()),
            implied_prefix: extension_text(&source, ext::IMPLIED_PREFIX).map(str::to_string),
            nullable: flag(&source, ext::JSON_NULLABLE),
            can_be_empty: extension(&source, ext::JSON_EMPTY).is_some()
                && extension_text(&source, ext::JSON_EMPTY) != Some("absent"),
            primitive_choice: flag(&source, ext::JSON_PRIMITIVE_CHOICE),
            has_type_specifier: extension(&source, ext::TYPE_SPECIFIER).is_some(),
            source,
            auto_added_slicing: false,
        }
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
        extension(&self.source, urls).is_some()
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
    let raw = node.get("code").and_then(Node::primitive_text);
    if let Some(code) = extension_text(node, ext::FHIR_TYPE) {
        return Some(code);
    }
    let xml_type = tree::extra(node, "code").and_then(|c| {
        let url = "http://hl7.org/fhir/StructureDefinition/structuredefinition-xml-type";
        extension_text(c, &[url])
    });
    // Java ignores case for most of these, and published definitions have `xsd:anyUri`.
    let code = match xml_type {
        Some("xsd:token") => "code",
        Some("xsd:boolean") => "boolean",
        Some("xsd:string") => "string",
        Some("xsd:time") => "time",
        Some("xsd:int") => "integer",
        Some("xsd:decimal OR xsd:double") => "decimal",
        xml => match xml.map(str::to_lowercase).as_deref() {
            Some("xsd:gyear or xsd:gyearmonth or xsd:date or xsd:datetime") => "dateTime",
            Some("xsd:gyear or xsd:gyearmonth or xsd:date") => "date",
            Some("xsd:datetime") => "instant",
            Some("xsd:decimal") => "decimal",
            Some("xsd:base64binary") => "base64Binary",
            Some("xsd:positiveinteger") => "positiveInt",
            Some("xsd:nonnegativeinteger") => "unsignedInt",
            Some("xsd:anyuri") => "uri",
            Some("xhtml:div") => "xhtml",
            _ => return raw,
        },
    };
    Some(code)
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
        Some(text) => text.parse().map_err(|_| format!("For input string: \"{text}\"")),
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
