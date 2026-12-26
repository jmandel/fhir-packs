//! The parsed content being validated: a tree of elements tied to their definitions.

use crate::bounded::LONG;
use crate::context::{is_for_all, Context, Needed};
use crate::convert::{choices, Release};
use crate::definitions::{
    ext, extension, extension_text, has_extension, is_absolute_url, type_url, ElementDefinition, SdKind,
    StructureDefinition, TypeRef,
};
use crate::json::{self, Kind, Node};
use crate::tree;
use crate::xhtml::XhtmlNode;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

/// What the definitions of 1.4 say of a resource, and of nothing else, is a list.
pub const SINGLE_IN_R2B: [&str; 4] = ["meta", "implicitRules", "language", "text"];

/// The definition of a type that a typed parser knows. In the oldest releases the kinds of quantities are profiles.
pub fn type_in_model(context: &Context, name: &str) -> Option<Arc<StructureDefinition>> {
    let is_quantity = matches!(name, "Age" | "Count" | "Distance" | "Duration" | "Money" | "SimpleQuantity");
    context.fetch_type(name).or_else(|| if is_quantity { context.fetch_type("Quantity") } else { None })
}

/// The structure that content is of has no snapshot, since it is not possible to make one.
const NO_ELEMENTS: &str = "Index 0 out of bounds for length 0";

/// Definition extensions for XML and CDA content. Each lists its current URL, then any deprecated
/// one.
const XML_NAME: &[&str] = &[
    "http://hl7.org/fhir/tools/StructureDefinition/xml-name",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-xml-name",
];
const XML_NAMESPACE: &[&str] = &[
    "http://hl7.org/fhir/tools/StructureDefinition/xml-namespace",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-namespace",
];
const XML_CHOICE_GROUP: &[&str] = &["http://hl7.org/fhir/tools/StructureDefinition/xml-choice-group"];
const DATE_FORMAT: &[&str] =
    &["http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-date-format"];

pub const FHIR_NS: &str = "http://hl7.org/fhir";
const CDA_ROOT: &str = "http://hl7.org/cda/stds/core";

/// The XML namespace a structure states for its content.
pub fn xml_namespace(structure: &StructureDefinition) -> Option<&str> {
    extension_text(&structure.source, XML_NAMESPACE)
}

/// Whether a structure has the extension for its XML namespace, even if that has no value.
pub fn has_xml_namespace(structure: &StructureDefinition) -> bool {
    has_extension(&structure.source, XML_NAMESPACE)
}

/// The XML element name a logical model states for itself.
pub fn xml_name(structure: &StructureDefinition) -> Option<&str> {
    extension_text(&structure.source, &XML_NAME[..1])
}

/// How an element appears in XML, when not as a child element.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Representation {
    pub attribute: bool,
    pub text: bool,
    /// The type of a choice is given by `xsi:type` rather than by the element name.
    pub type_attribute: bool,
    pub cda_text: bool,
}

/// An element definition in the structure that provides it.
#[derive(Debug, Clone)]
pub struct Property {
    pub definition: Arc<ElementDefinition>,
    pub structure: Arc<StructureDefinition>,
    /// Set when one type has been chosen from several.
    pub chosen: Option<TypeRef>,
    pub representation: Representation,
    pub xml_name: Option<String>,
    /// None if the extension for it has no value. Java then stops where it compares it, as with the name.
    pub xml_namespace: Option<String>,
    /// The children of this element are alternatives that may repeat in any order in XML.
    pub is_choice_group: bool,
    /// Format of date values outside FHIR.
    pub date_format: Option<String>,
    is_resource: OnceLock<bool>,
}

/// The properties an element can have.
#[derive(Debug, Default)]
pub struct Properties {
    list: Vec<Arc<Property>>,
    /// Indexes in `list`, longest name first, so that `requestOrganization` is tried before
    /// `request[x]`.
    longest_first: Vec<usize>,
    /// Whether the element that has them is not one of the structure, as a reference to content can lead to another
    /// version of it.
    is_strange: bool,
}

impl std::ops::Deref for Properties {
    type Target = [Arc<Property>];
    fn deref(&self) -> &[Arc<Property>] {
        &self.list
    }
}

impl Properties {
    fn new(list: Vec<Arc<Property>>) -> Properties {
        let mut longest_first: Vec<usize> = (0..list.len()).collect();
        longest_first.sort_by_key(|i| std::cmp::Reverse(list[*i].name().encode_utf16().count()));
        Properties { list, longest_first, is_strange: false }
    }

    pub fn longest_first(&self) -> impl Iterator<Item = &Arc<Property>> {
        self.longest_first.iter().map(|i| &self.list[*i])
    }

    pub fn choice_group(&self) -> Option<&Arc<Property>> {
        self.iter().find(|p| p.is_choice_group)
    }

    /// The property that holds the element's own text.
    pub fn text(&self) -> Option<&Arc<Property>> {
        self.iter().find(|p| p.representation.text)
    }
}

/// Properties by the property they belong to, and by the name and stated type if those matter. With the snapshots that
/// finding them needed.
pub(crate) type PropertyCache = Mutex<HashMap<PropertyKey, (Kept, Arc<Properties>, Needed)>>;

/// The addresses of the structure and the element, the name, the stated type, and whether only the content of the type
/// counts.
type PropertyKey = (usize, usize, String, Option<String>, bool);

/// What an entry keeps alive so that its addresses stay unique.
type Kept = (Arc<StructureDefinition>, Arc<ElementDefinition>);

fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_ascii_lowercase()).into_iter().chain(chars).collect()
}

impl Property {
    pub fn new(definition: Arc<ElementDefinition>, structure: Arc<StructureDefinition>) -> Property {
        let source = &definition.source;
        let codes: Vec<&str> =
            source.list("representation").iter().filter_map(|r| r.as_str()).collect();
        let tail = definition.json_name.as_deref().unwrap_or_else(|| definition.tail());
        // An extension without a value is there for Java, and so is one that modifies the element.
        let stated = |node: &Node, urls: &[&str]| has_extension(node, urls).then(|| extension_text(node, urls).map(str::to_string));
        let namespace = stated(source, XML_NAMESPACE).or_else(|| stated(&structure.source, XML_NAMESPACE));
        Property {
            representation: Representation {
                attribute: codes.contains(&"xmlAttr"),
                text: codes.contains(&"xmlText"),
                type_attribute: codes.contains(&"typeAttr"),
                cda_text: codes.contains(&"cdaText"),
            },
            xml_name: stated(source, XML_NAME).unwrap_or(Some(tail.to_string())),
            xml_namespace: namespace.unwrap_or(Some(FHIR_NS.to_string())),
            is_choice_group: has_extension(source, XML_CHOICE_GROUP),
            date_format: stated(source, DATE_FORMAT).map(|text| text.unwrap_or("null".into())),
            chosen: None,
            is_resource: OnceLock::new(),
            definition,
            structure,
        }
    }

    /// The start of content of a structure, or what Java says if it has no elements or its first one no path.
    pub fn started(structure: Arc<StructureDefinition>) -> Result<Property, String> {
        // JAVA-BUG(model-without-a-path): the first element is used without a look whether there is a snapshot, which
        // ends the validation. Right would be an error that the model has none.
        let property = Property::root(structure.for_content()).ok_or(NO_ELEMENTS)?;
        if property.definition.types.is_empty() && !property.definition.has_path() {
            let get = "org.hl7.fhir.model.core.ElementDefinition.getPath()";
            return Err(format!("Cannot invoke \"String.contains(java.lang.CharSequence)\" because the return value of \"{get}\" is null"));
        }
        Ok(property)
    }

    /// The start of content of a structure, if it has any elements.
    pub fn root(structure: Arc<StructureDefinition>) -> Option<Property> {
        Some(Property::new(structure.root_or_none()?.clone(), structure))
    }

    pub fn with_type(&self, code: &str) -> Property {
        let chosen = self.definition.types.iter().rev().find(|t| t.code == code).cloned();
        Property { chosen, is_resource: OnceLock::new(), ..self.clone() }
    }

    /// The same element restricted to the type `structure` defines. As in Java, that structure also
    /// becomes the one the property belongs to.
    pub fn retyped(&self, structure: Arc<StructureDefinition>) -> Property {
        self.retyped_as(&structure.url.clone(), structure)
    }

    /// The same with another name for the type: simple types are known by their short names.
    fn retyped_as(&self, code: &str, structure: Arc<StructureDefinition>) -> Property {
        let node = |kind| Node {
            kind,
            start: Default::default(),
            end: Default::default(),
            comments: Vec::new(),
        };
        let property = |name: &str, value| json::Property {
            name: name.into(),
            value,
            no_comma: false,
            unquoted_name: false,
            unquoted_value: false,
        };
        let code = property("code", node(Kind::String(code.into())));
        let code = json::Object { props: vec![code], extra_comma: false };
        let types =
            json::Array { items: vec![node(Kind::Object(code))], ..json::Array::default() };
        let mut source = self.definition.source.clone();
        if let Kind::Object(o) = &mut source.kind {
            o.props.retain(|p| p.name != "type");
            o.props.push(property("type", node(Kind::Array(types))));
        }
        Property::new(Arc::new(ElementDefinition::read(source)), structure)
    }

    /// The property for an element of this name in the typed parser for a version, whose choices also take types that the
    /// definition does not name: those that are special cases of its types, and up to R4 any where all are named.
    pub fn in_typed_model(self: &Arc<Property>, context: &Context, name: &str, release: Release) -> Arc<Property> {
        let base = self.name().strip_suffix("[x]").unwrap_or(self.name());
        let Some(suffix) = name.strip_prefix(base).filter(|s| choices::rank(s, release) < usize::MAX) else { return self.clone() };
        if self.definition.types.iter().any(|t| t.code.eq_ignore_ascii_case(suffix)) {
            return self.clone();
        }
        let lower = lower_first(suffix);
        let kind = if Context::has_primitive(&lower) { &lower } else { suffix };
        let retyped = |sd: Arc<StructureDefinition>| if kind == lower { self.retyped_as(kind, sd) } else { self.retyped(sd) };
        type_in_model(context, kind).map_or_else(|| self.clone(), |sd| Arc::new(retyped(sd)))
    }

    /// Whether the typed parser for a version does not look at what types this choice names.
    pub fn takes_any_type(&self, release: Release) -> bool {
        release <= Release::R4 && self.definition.types.len() > 30
    }

    /// Element name; choices keep their `[x]`.
    pub fn name(&self) -> &str {
        self.definition.json_name.as_deref().unwrap_or_else(|| self.definition.tail())
    }

    pub fn is_choice(&self) -> bool {
        let types = &self.definition.types;
        self.chosen.is_some() || types.iter().any(|t| t.raw_code != types[0].raw_code)
    }

    pub fn is_list(&self) -> bool {
        self.definition.repeats()
    }

    /// Whether the definitions of a release say that the element repeats, and the model of the same release does not. Those of 1.4
    /// have a wrong `base.max` for some.
    pub fn is_single_in_model(&self, release: Release) -> bool {
        let path = &self.definition.path;
        release == Release::R2B && (path.ends_with(".id") || path.split_once('.').is_some_and(|(_, name)| SINGLE_IN_R2B.contains(&name)))
    }

    /// Whether JSON must use an array. A property with its own JSON name follows its own maximum
    /// rather than the base definition's.
    // JAVA-BUG(meta-as-a-list-in-2016): the definitions of 1.4 have a wrong `base.max` for five elements, so content is asked for a list where
    // its own format has none. Right would be to correct these, as Java does for other mistakes of old definitions.
    pub fn is_json_list(&self) -> bool {
        match self.definition.json_name {
            Some(_) => self.definition.max.as_deref() != Some("1"),
            None => self.is_list(),
        }
    }

    pub fn is_logical(&self) -> bool {
        self.structure.kind == SdKind::Logical
    }

    /// Whether both were made from the same definition. Each contained resource has a property of its own.
    fn is_same(self: &Arc<Self>, other: &Arc<Self>) -> bool {
        let same_source = || Arc::ptr_eq(&self.definition, &other.definition) && Arc::ptr_eq(&self.structure, &other.structure);
        Arc::ptr_eq(self, other) || self.chosen.is_none() && other.chosen.is_none() && same_source()
    }

    pub fn is_resource(&self, context: &Context) -> bool {
        *self.is_resource.get_or_init(|| self.is_one(|t| context.is_resource(t)))
    }

    /// The same for Java's typed parsers, whose classes have a resource only where FHIR itself says so: it is nothing to
    /// them that a loaded definition makes a data type a resource.
    pub fn holds_resource(&self) -> bool {
        self.is_one(|_| false)
    }

    fn is_one(&self, is_resource: impl Fn(&str) -> bool) -> bool {
        let is = |t: &str| t == "Resource" || t == "DomainResource" || is_resource(t);
        match (&self.chosen, self.definition.types.as_slice()) {
            (Some(t), _) => is(&t.raw_code),
            (None, [t]) => is(&t.raw_code),
            (None, []) => !self.definition.path.contains('.') && self.structure.kind == SdKind::Resource,
            _ => false,
        }
    }

    /// The declared type, if there is only one.
    pub fn single_type(&self) -> Option<&str> {
        match &self.chosen {
            Some(t) => Some(&t.code),
            None => self.definition.single_type(),
        }
    }

    /// Whether a JSON value of this simple type is allowed for a choice of primitive types.
    pub fn has_type(&self, code: &str) -> bool {
        self.chosen.is_none() && self.definition.types.iter().any(|t| t.code == code)
    }

    /// Whether a JSON value of this simple type can stand for a declared type.
    pub fn is_consistent_with(&self, code: &str) -> bool {
        let special: &[&str] = match code {
            "string" => &["uri", "oid", "canonical", "url", "uuid", "id", "markdown"],
            "integer" => &["positiveInt", "unsignedInt"],
            _ => &[],
        };
        self.definition.types.iter().any(|t| t.code == code || special.contains(&t.code.as_str()))
    }

    /// Declared type codes, for messages.
    pub fn type_summary(&self) -> String {
        let codes = self.definition.types.iter().map(|t| t.raw_code.as_str());
        let codes: Vec<&str> = codes.filter(|c| !c.is_empty()).collect();
        codes.join(" | ")
    }

    /// Type of an element called `element_name` that uses this property.
    pub fn type_name(&self, context: &Context, element_name: &str) -> Result<Option<String>, String> {
        if let Some(t) = &self.chosen {
            return Ok(Some(t.code.clone()));
        }
        if !self.definition.path.contains('.') {
            return Ok(Some(self.definition.path.clone()));
        }
        let definition = match &self.definition.content_reference {
            Some(r) => self.referenced(context, r)?.1,
            None => self.definition.clone(),
        };
        let types = &definition.types;
        let Some(first) = types.first() else { return Ok(None) };
        if types.len() == 1 {
            return Ok(match (first.source.str_at("code"), first.code.as_str()) {
                // Without a code, what an extension says instead does not count.
                (None, _) if matches!(definition.id.as_str(), "Element.id" | "Extension.url") => Some("string".into()),
                (None, _) => self.structure.id.clone(),
                // Java's getWorkingCode takes an empty code, which only definitions of R6 keep, for none.
                (Some(_), "") => None,
                (Some(_), code) => Some(code.into()),
            });
        }
        if !self.definition.types.is_empty() && types.iter().all(|t| t.raw_code == first.raw_code) {
            return Ok(Some(first.raw_code.clone()));
        }
        let suffix =
            definition.tail().strip_suffix("[x]").and_then(|base| element_name.strip_prefix(base));
        if let Some(suffix) = suffix {
            let lower = lower_first(suffix);
            return Ok(Some(if context.is_primitive(&lower) { lower } else { suffix.into() }));
        }
        // Without a default Java throws an Error here, which ends the run (`short-name-of-a-choice`).
        Ok(extension(&definition.source, ext::DEFAULT_TYPE).and_then(tree::value_text).map(str::to_string))
    }

    /// Resolves a content reference to the structure and element it names.
    fn referenced(
        &self,
        context: &Context,
        reference: &str,
    ) -> Result<(Arc<StructureDefinition>, Arc<ElementDefinition>), String> {
        let (url, id) = reference
            .split_once('#')
            .ok_or_else(|| format!("Illegal content reference '{reference}'"))?;
        let structure = if url.is_empty() || url == self.structure.url {
            self.structure.clone()
        } else {
            context
                .fetch_structure(url, self.structure.package.as_deref())
                .map(StructureDefinition::for_content)
                .ok_or_else(|| format!("Unknown Type in content reference '{id}'"))?
        };
        let element = structure.elements_or_none().iter().rev().find(|e| e.id == id).cloned();
        let element = element.ok_or_else(|| {
            format!(
                "Unable to resolve {reference} at {} on {}",
                self.definition.path, structure.url
            )
        })?;
        Ok((structure, element))
    }

    /// Properties an element with this property can have. `element_name` selects the type of a
    /// choice, and `stated` is the type XML content gives in `xsi:type`.
    pub fn children(
        &self,
        context: &Context,
        element_name: &str,
        stated: Option<&str>,
    ) -> Result<Arc<Properties>, String> {
        self.known_children(context, element_name, stated, false)
    }

    /// The same, but if `of_type`, without what the structure says itself about the content.
    fn known_children(
        &self,
        context: &Context,
        element_name: &str,
        stated: Option<&str>,
        of_type: bool,
    ) -> Result<Arc<Properties>, String> {
        let name_matters = self.definition.types.len() > 1;
        let key = (
            Arc::as_ptr(&self.structure) as usize,
            Arc::as_ptr(&self.definition) as usize,
            if name_matters { element_name.to_string() } else { String::new() },
            stated.map(str::to_string),
            of_type,
        );
        let known = context.properties().lock().unwrap().get(&key).map(|(_, found, needed)| (found.clone(), needed.clone()));
        if let Some((found, needed)) = known {
            context.note_needed(&needed);
            return Ok(found);
        }
        let (list, needed) = context.noting(|| self.find_children(context, element_name, stated, of_type));
        context.note_needed(&needed);
        let is_strange = self.definition.content_reference.is_none() && self.structure.index_of(&self.definition).is_none();
        let found = Arc::new(Properties { is_strange, ..Properties::new(list?) });
        let entry = ((self.structure.clone(), self.definition.clone()), found.clone(), needed);
        if is_for_all() && key.2.len() + key.3.as_ref().map_or(0, String::len) <= LONG {
            context.properties().lock().unwrap().insert(key, entry);
        }
        Ok(found)
    }

    /// The type that the name of an element ends with, after that of this property without its last three characters.
    fn type_in(&self, context: &Context, element_name: &str) -> Option<String> {
        let skip = self.definition.tail().len().checked_sub(3)?;
        let suffix = element_name.get(skip..).unwrap_or_default();
        let lower = lower_first(suffix);
        Some(if context.is_primitive(&lower) { lower } else { suffix.to_string() })
    }

    /// Whether an element whose name begins like that of this choice is one of it: its type is one of those that are allowed,
    /// or what is in it is known without its type.
    pub(crate) fn is_name_of_choice(&self, context: &Context, element_name: &str) -> bool {
        let types = &self.definition.types;
        types.len() < 2
            || self.type_in(context, element_name).is_some_and(|code| types.iter().any(|t| t.code == code || t.is_unknown()))
            || self.children(context, element_name, None).is_ok()
    }

    fn find_children(
        &self,
        context: &Context,
        element_name: &str,
        stated: Option<&str>,
        of_type: bool,
    ) -> Result<Vec<Arc<Property>>, String> {
        let list = |structure: &Arc<StructureDefinition>, element: &ElementDefinition| {
            let children = structure.index_of(element).map(|i| structure.children(i));
            let property = |d| Arc::new(Property::new(d, structure.clone()));
            children.into_iter().flatten().map(property).collect::<Vec<_>>()
        };
        let mut own = if of_type { Vec::new() } else { list(&self.structure, &self.definition) };
        if own.is_empty() && self.definition.stated_reference().is_some() {
            // JAVA-BUG(content-from-another-model): what is found in another structure is kept with this one, where it is
            // not found again. So such an element only has the content of its type. Right would be to keep the structure
            // that it is from.
            let found = context.child_map_for_content(&self.structure, &self.definition)?.list;
            own = found.into_iter().map(|d| Arc::new(Property::new(d, self.structure.clone()))).collect();
        }
        let types = &self.definition.types;
        let only_extensions = own.iter().all(|p| p.definition.path.contains("extension"));
        if !own.is_empty() && (types.is_empty() || !only_extensions) {
            return Ok(own);
        }
        let first = types.first().ok_or_else(|| {
            format!("types == 0, and no children found on {}", self.definition.path)
        })?;
        let is_cda = self.structure.url.starts_with(CDA_ROOT);
        let mut url = None;
        let code = if self.definition.single_type().is_some() && !(is_cda && stated.is_some()) {
            first.code.clone()
        } else if self.representation.type_attribute || is_cda {
            let stated = stated.or(extension_text(&self.definition.source, ext::DEFAULT_TYPE));
            // Java logs an unacceptable type and goes on as if the element had no properties.
            let Some(stated) = stated else { return Ok(Vec::new()) };
            let Some(found) = self.acceptable_type(context, stated) else { return Ok(Vec::new()) };
            url = found;
            stated.to_string()
        } else {
            // Java stops where the name of the property has fewer than three characters.
            let Some(code) = self.type_in(context, element_name) else { return Ok(Vec::new()) };
            // JAVA-BUG(choice-without-a-type): Java makes the first letter of the type small, also where there is none. Right would be to say
            // that the type is missing.
            if code.is_empty() {
                return Err("begin 0, end 1, length 0".into());
            }
            code
        };
        if code == "xhtml" {
            return Ok(own);
        }
        let chosen = types.iter().find(|t| t.code == code || t.is_unknown());
        if chosen.is_some_and(TypeRef::is_unknown) {
            // JAVA-BUG(only-type-without-a-code): a type without a code is compared all the same. Right would be to
            // pass over it.
            let of = "org.hl7.fhir.model.core.ElementDefinition$TypeRefComponent.getWorkingCode()";
            return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{of}\" is null"));
        }
        let url = match chosen.map(|t| t.profiles.as_slice()) {
            Some([only]) => only.clone(),
            Some(_) => type_url(&code),
            None => url.ok_or_else(|| {
                format!(
                    "Unable to find type {code} for element {element_name} with path {}",
                    self.definition.path
                )
            })?,
        };
        let source = self.structure.package.as_deref();
        let structure = context.fetch_structure(&url, source).map(StructureDefinition::for_content).ok_or_else(|| {
            format!(
                "Unable to find definition '{url}' for type '{code}' for name '{element_name}' on property {}",
                self.definition.path
            )
        })?;
        let root = structure.root_or_none().cloned();
        Ok(root.map(|root| list(&structure, &root)).unwrap_or_default())
    }

    /// Whether `stated` is one of the declared types or specializes one, with the URL of its
    /// definition if the declared type is given by URL.
    fn acceptable_type(&self, context: &Context, stated: &str) -> Option<Option<String>> {
        let source = self.structure.package.as_deref();
        for t in &self.definition.types {
            if t.code == stated && !is_absolute_url(&t.code) {
                return Some(None);
            }
            if !is_absolute_url(&t.code) {
                continue;
            }
            let Some(declared) = context.fetch_structure(&t.code, source) else { continue };
            if t.code == stated || declared.type_tail() == stated {
                return Some(Some(t.code.clone()));
            }
            if let Some(found) = context.fetch_type(stated) {
                if context.specializes(&found, &declared) {
                    return Some(Some(found.url.clone()));
                }
            }
        }
        None
    }

    /// Conditions that decide the type of the element from its content, with the types they give.
    pub fn type_specifiers(&self) -> Vec<(String, Option<String>)> {
        let all = self.definition.source.list("extension").iter();
        let specifiers = all.filter(|e| e.str_at("url").is_some_and(|u| ext::TYPE_SPECIFIER.contains(&u)));
        let part = |e: &Node, name: &str| extension_text(e, &[name]).map(str::to_string);
        specifiers.map(|e| (part(e, "condition").unwrap_or_default(), part(e, "type"))).collect()
    }

    /// Name of the type `xsi:type` would give for this element. Fails if there is no such type.
    pub fn xml_type_name(&self, context: &Context) -> Result<Option<String>, String> {
        let path = |sd: Arc<StructureDefinition>| sd.root_or_none().map(|e| e.path.clone()).filter(|p| !p.is_empty());
        let Some(first) = self.chosen.as_ref().or(self.definition.types.first()) else {
            // JAVA-BUG(root-with-a-type): the root of a resource has no type of its own. Java looks for the type without a
            // name, which stops it unless one definition without a type was loaded. Right would be the type of the root.
            return Ok(match context.type_stated(None) {
                Ok(Some(sd)) => path(sd),
                _ => Some(self.definition.path.clone()),
            });
        };
        let sd = context.fetch_type(&first.code).ok_or("Cannot invoke \"org.hl7.fhir.model.core.StructureDefinition.getSnapshot()\" because \"sd\" is null")?;
        Ok(path(sd))
    }
}

/// Why a resource appears inside another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Contained,
    BundleEntry,
    BundleOutcome,
    BundleIssues,
    Parameter,
    Logical,
}

impl Special {
    pub fn from_property(p: &Property) -> Option<Special> {
        Some(match (p.structure.type_name.as_str(), p.name()) {
            ("Parameters", _) => Special::Parameter,
            ("Bundle", "resource") => Special::BundleEntry,
            ("Bundle", "outcome") => Special::BundleOutcome,
            ("Bundle", "issues") => Special::BundleIssues,
            (_, "contained") => Special::Contained,
            _ if p.is_logical() => Special::Logical,
            _ => return None,
        })
    }
}

pub type Id = usize;

#[derive(Debug, Clone)]
pub struct Element {
    pub name: String,
    pub property: Arc<Property>,
    /// For a nested resource, the property that holds it.
    pub holder: Option<Arc<Property>>,
    pub special: Option<Special>,
    /// Type, if it is not simply the one the property declares; see `fhir_type`.
    pub type_name: Option<String>,
    /// Value of a primitive other than `xhtml`.
    pub value: Option<String>,
    /// Narrative, unless it could not be parsed.
    pub xhtml: Option<Arc<XhtmlNode>>,
    pub path: String,
    pub line: i32,
    pub col: i32,
    /// Position among same-named siblings, if the element can repeat.
    pub index: Option<usize>,
    pub is_null: bool,
    pub rare: Rare,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
}

/// What only few elements have. Large content has hundreds of thousands of elements.
#[derive(Debug, Clone, Default)]
pub struct Rare(Option<Box<RareParts>>);

#[derive(Debug, Clone, Default)]
pub struct RareParts {
    /// Type stated in XML with `xsi:type`.
    pub explicit_type: Option<String>,
    /// Narrative as written, if it was a string.
    pub xhtml_source: Option<String>,
    /// Definition a resource names for itself.
    pub resource_definition: Option<String>,
    pub comments: Vec<String>,
}

impl std::ops::Deref for Rare {
    type Target = RareParts;
    fn deref(&self) -> &RareParts {
        static NONE: RareParts = RareParts { explicit_type: None, xhtml_source: None, resource_definition: None, comments: Vec::new() };
        self.0.as_deref().unwrap_or(&NONE)
    }
}

impl std::ops::DerefMut for Rare {
    fn deref_mut(&mut self) -> &mut RareParts {
        self.0.get_or_insert_default()
    }
}

impl Element {
    /// Whether the property that holds it may repeat. That of a nested resource is its definition, not the holder.
    pub fn is_in_list(&self) -> bool {
        self.holder.as_ref().unwrap_or(&self.property).is_list()
    }

    pub fn new(name: &str, property: impl Into<Arc<Property>>) -> Element {
        Element {
            name: name.into(),
            property: property.into(),
            holder: None,
            special: None,
            type_name: None,
            value: None,
            xhtml: None,
            path: String::new(),
            line: 0,
            col: 0,
            index: None,
            is_null: false,
            rare: Rare::default(),
            parent: None,
            children: Vec::new(),
        }
    }

    pub fn at(mut self, line: i32, col: i32, path: impl Into<String>) -> Element {
        (self.line, self.col, self.path) = (line, col, path.into());
        self
    }

    /// The element's type: its own, or the one its property gives.
    pub fn fhir_type(&self, context: &Context) -> Result<Option<String>, String> {
        match &self.type_name {
            Some(t) => Ok(Some(t.clone())),
            None => self.property.type_name(context, &self.name),
        }
    }

    pub fn is_primitive(&self, context: &Context) -> Result<bool, String> {
        Ok(self.fhir_type(context)?.is_some_and(|t| context.is_primitive(&t)))
    }

    /// The value as a string. Narrative is given as written, or composed if it came from XML.
    pub fn primitive_value(&self) -> Option<String> {
        match (&self.value, &self.rare.xhtml_source, &self.xhtml) {
            (Some(v), ..) | (_, Some(v), _) => Some(v.clone()),
            (_, _, Some(x)) => Some(x.compose()),
            _ => None,
        }
    }
}

/// How content is written. Trees are only ever in the first five.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    #[default]
    Json,
    Xml,
    Turtle,
    /// The FHIR mapping language.
    Fml,
    /// v2 messages.
    VerticalBar,
    NdJson,
    HealthCard,
    HealthLink,
    /// Text of no known format.
    Text,
}

/// Element 0 is the root.
#[derive(Debug, Clone, Default)]
pub struct Tree {
    pub format: Format,
    pub elements: Vec<Element>,
    /// The JSON that the content was read from, if it was JSON.
    pub source: Option<Arc<crate::json::Node>>,
    pub(crate) blank_values: std::sync::OnceLock<bool>,
    pub(crate) runs: Runs,
    /// Elements that were looked for in a structure that does not have them, before the one of the same name that it has:
    /// the structure with its version, and the id.
    pub(crate) strange: HashSet<(String, String)>,
    /// Elements whose content could not be read, about which there is an error already. Nothing more is said about them, nor about
    /// what fails for want of their content.
    pub unread: Vec<Id>,
}

/// For elements with many children: which of them follow each other with the same name and property, as positions among the
/// children. A Bundle with thousands of entries has a handful of these, and each entry may ask for the type of the Bundle.
pub(crate) type Runs = std::sync::OnceLock<HashMap<Id, Vec<std::ops::Range<usize>>>>;

/// How many children are many.
const MANY: usize = 20;

impl std::ops::Index<Id> for Tree {
    type Output = Element;
    fn index(&self, id: Id) -> &Element {
        &self.elements[id]
    }
}

impl std::ops::IndexMut<Id> for Tree {
    fn index_mut(&mut self, id: Id) -> &mut Element {
        self.runs.take();
        &mut self.elements[id]
    }
}

impl Tree {
    /// Whether some value is only spaces and control characters, or is empty. Asked once the tree is complete.
    pub fn has_blank_values(&self) -> bool {
        let is_blank = |e: &Element| e.value.as_ref().is_some_and(|v| v.chars().all(|c| c.is_whitespace() || c <= ' '));
        *self.blank_values.get_or_init(|| self.elements.iter().any(is_blank))
    }

    /// The children for which something holds that depends on nothing but their name and property.
    pub fn children_where<'t, F>(&'t self, parent: Id, holds: F) -> impl Iterator<Item = Id> + 't
    where
        F: Fn(&Element) -> bool + Copy + 't,
    {
        let children = &self[parent].children;
        let runs = if children.len() > MANY { self.runs.get_or_init(|| self.find_runs()).get(&parent) } else { None };
        let single = if runs.is_none() { &children[..] } else { &[] };
        let runs = runs.into_iter().flatten().filter(move |r| holds(&self[children[r.start]]));
        single.iter().copied().filter(move |c| holds(&self[*c])).chain(runs.flat_map(|r| children[r.clone()].iter().copied()))
    }

    fn find_runs(&self) -> HashMap<Id, Vec<std::ops::Range<usize>>> {
        let is_same = |a: &Id, b: &Id| self[*a].name == self[*b].name && self[*a].property.is_same(&self[*b].property);
        let of = |children: &[Id]| {
            let mut end = 0;
            let next = |run: &[Id]| {
                end += run.len();
                end - run.len()..end
            };
            children.chunk_by(is_same).map(next).collect()
        };
        let many = self.elements.iter().enumerate().filter(|(_, e)| e.children.len() > MANY);
        many.map(|(id, e)| (id, of(&e.children))).collect()
    }

    pub fn is_unread(&self, id: Id) -> bool {
        self.unread.contains(&id)
    }

    /// The elements around one, from the inside to the outside.
    fn around(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors(self[id].parent, |up| self[*up].parent)
    }

    /// Whether a child could not be read whose name begins like this: the names of choices have the type too.
    pub(crate) fn has_unread_child(&self, parent: Id, name: &str) -> bool {
        self.unread.iter().any(|id| self[*id].parent == Some(parent) && self[*id].name.starts_with(name))
    }

    /// Whether a part of this resource could not be read. Another resource inside it does not count.
    pub(crate) fn has_unread_part(&self, resource: Id) -> bool {
        let is_part = |unread: &Id| {
            let inner = self.around(*unread).take_while(|up| *up != resource);
            self.around(*unread).any(|up| up == resource) && !inner.chain([*unread]).any(|up| self[up].special.is_some())
        };
        self.unread.iter().any(is_part)
    }

    /// Every element in which something could not be read.
    pub(crate) fn holders_of_unread(&self) -> impl Iterator<Item = Id> + '_ {
        self.unread.iter().flat_map(|id| self.around(*id))
    }

    /// Whether this is such an element.
    pub(crate) fn holds_unread(&self, id: Id) -> bool {
        self.holders_of_unread().any(|up| up == id)
    }

    /// Notes that the content of an element could not be read.
    pub(crate) fn leave_unread(&mut self, id: Id) {
        if !self.is_unread(id) {
            self.unread.push(id);
        }
    }

    /// The same for a child that was being read when its parent had `before` children. If it is not there yet, it is added, as
    /// otherwise it would seem to be missing.
    pub(crate) fn leave_child_unread(&mut self, parent: Id, before: usize, child: impl FnOnce() -> Element) {
        let id = match self[parent].children.get(before..).and_then(|new| new.last()) {
            Some(id) => *id,
            None => self.add(Some(parent), child()),
        };
        self.leave_unread(id);
    }

    pub fn add(&mut self, parent: Option<Id>, mut element: Element) -> Id {
        self.runs.take();
        let id = self.elements.len();
        element.parent = parent;
        crate::budget::push(&mut self.elements, element);
        if let Some(p) = parent {
            self.elements[p].children.push(id);
        }
        id
    }

    /// The properties that what is in an element can have, while it is parsed.
    ///
    /// Java's parser keeps the content of an element by the names of the structure and the element. A reference to content
    /// can lead to an element of another version of the structure, for which Java finds no content here and takes that of
    /// the type. Of the two with the same id, what is looked for first decides for the rest of the file.
    pub(crate) fn properties(&mut self, context: &Context, id: Id, stated: Option<&str>) -> Result<Arc<Properties>, String> {
        let Element { property, name, .. } = &self[id];
        let found = property.children(context, name, stated)?;
        if !found.is_strange && self.strange.is_empty() {
            return Ok(found);
        }
        let key = (property.structure.versioned_url(), property.definition.id_or_path().to_string());
        if !found.is_strange {
            let is_known = property.definition.content_reference.is_none() && self.strange.contains(&key);
            return if is_known { property.known_children(context, name, stated, true) } else { Ok(found) };
        }
        let is_same = |p: &Property| p.definition.id_or_path() == key.1 && p.structure.versioned_url() == key.0;
        if !self.strange.contains(&key) {
            if let Some(before) = self.elements[..id].iter().map(|e| &e.property).find(|p| is_same(p)) {
                return before.children(context, name, stated);
            }
            self.strange.insert(key);
        }
        Ok(found)
    }

    /// Numbers repeating elements among their siblings.
    pub fn number_children(&mut self) {
        for parent in 0..self.elements.len() {
            let mut last: Option<(String, usize)> = None;
            for child in self.elements[parent].children.clone() {
                self.runs.take();
                let element = &mut self.elements[child];
                element.index = element.property.is_list().then(|| {
                    let index = match &last {
                        Some((name, i)) if *name == element.name => i + 1,
                        _ => 0,
                    };
                    last = Some((element.name.clone(), index));
                    index
                });
            }
        }
    }

    pub fn child(&self, id: Id, name: &str) -> Option<Id> {
        self.children_where(id, |c| c.name == name).next()
    }
}

/// Last segment of a URL-based type name.
pub fn type_tail(name: &str) -> &str {
    if is_absolute_url(name) {
        name.rsplit('/').next().unwrap_or(name)
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_xml::tests::context;

    /// A tree whose root has these children: names, with the definition of each in a type.
    fn tree(context: &Context, children: &[(&str, &str)]) -> Tree {
        let sd = context.fetch_structure("Thing", None).unwrap();
        let property = |path: &str| {
            let definition = sd.elements_or_none().iter().find(|e| e.path == path).unwrap();
            Arc::new(Property::new(definition.clone(), sd.clone()))
        };
        let of = ["Thing.name", "Thing.kind", "Thing.value[x]"].map(|path| (path, property(path)));
        let mut tree = Tree::default();
        let root = tree.add(None, Element::new("Thing", Property::root(sd.clone()).unwrap()));
        for (name, path) in children {
            let property = of.iter().find(|(p, _)| p == path).unwrap().1.clone();
            // Sometimes of its own, as a choice has when one of its types was chosen.
            let property = if *name == "valuePeriod" { Arc::new(property.with_type("Period")) } else { property };
            let id = tree.add(Some(root), Element::new(name, property));
            tree[id].value = Some(format!("{id}"));
        }
        tree
    }

    /// Children are found as by looking at each of them, in whatever order they are.
    fn check(tree: &Tree) {
        let tests: [fn(&Element) -> bool; 6] = [
            |_| true,
            |_| false,
            |e| e.name == "name",
            |e| e.name == "valueString",
            |e| e.name.starts_with("value") && e.property.definition.tail() == "value[x]",
            |e| e.property.chosen.is_some() || e.name == "kind",
        ];
        for holds in tests {
            let found: Vec<Id> = tree.children_where(0, holds).collect();
            let expected: Vec<Id> = tree[0].children.iter().copied().filter(|c| holds(&tree[*c])).collect();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn finds_children_in_any_order() {
        let context = context();
        let (name, kind) = (("name", "Thing.name"), ("kind", "Thing.kind"));
        let (string, period) = (("valueString", "Thing.value[x]"), ("valuePeriod", "Thing.value[x]"));
        // The same name with another definition, and another name with the same definition.
        let (foreign, other) = (("name", "Thing.kind"), ("valueOther", "Thing.value[x]"));
        let mixed = [name, name, kind, name, string, period, string, foreign, name, other, period, period, name];
        for repeated in 0..5 {
            check(&tree(&context, &mixed.repeat(repeated)));
        }
        for count in [0, 1, MANY - 1, MANY, MANY + 1, 100] {
            check(&tree(&context, &[name].repeat(count)));
            let ends: Vec<_> = [kind].into_iter().chain([name].repeat(count)).chain([kind]).collect();
            check(&tree(&context, &ends));
        }
    }

    #[test]
    fn finds_children_after_a_change() {
        let context = context();
        let mut tree = tree(&context, &[("name", "Thing.name")].repeat(30));
        check(&tree);
        tree[7].name = "valueString".into();
        check(&tree);
        tree[0].children.swap(3, 20);
        check(&tree);
        let property = tree[1].property.clone();
        tree.add(Some(0), Element::new("other", property));
        check(&tree);
        tree.number_children();
        check(&tree);
    }
}
