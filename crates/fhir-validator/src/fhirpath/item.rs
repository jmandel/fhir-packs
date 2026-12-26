//! The values expressions work on, and how content answers questions about them.
//!
//! Java evaluates over three kinds of object: the element model that the validator parses content
//! into, the generated classes that definitions are held in, and values the engine makes. They differ
//! in ways that reach results, so each is a separate variant here.

use crate::characters::JavaText;
use super::decimal::{decimal_error, BigDecimal};
use super::error::{Error, Result};
use super::model::Model;
use super::node::Quantity;
use super::temporal::{self, DateTime};
use super::text::{capitalize, ParseNumber};
use crate::timezone::TimeZone;
use crate::definitions::{SdKind, StructureDefinition};
use crate::element::{Element, Properties, Property, Tree};
use crate::json::{Kind, Node};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum Item {
    /// Content being validated.
    Element(ElementRef),
    /// A definition, or other content held as JSON.
    Object(Arc<Object>),
    Value(Value),
    /// The result of `type()`.
    TypeInfo(Arc<Item>),
}

/// An element with access to the tree it is in.
#[derive(Debug, Clone)]
pub struct ElementRef {
    pub tree: Arc<Tree>,
    pub id: usize,
}

impl ElementRef {
    pub fn new(tree: Arc<Tree>, id: usize) -> ElementRef {
        ElementRef { tree, id }
    }

    pub fn element(&self) -> &Element {
        &self.tree[self.id]
    }

    pub fn at(&self, id: usize) -> ElementRef {
        ElementRef { tree: self.tree.clone(), id }
    }

    /// A copy in which the child called `name` has another value.
    pub fn with_child_value(&self, name: &str, value: &str) -> ElementRef {
        fn copy(from: &Tree, id: usize, parent: Option<usize>, to: &mut Tree) -> usize {
            let new = to.elements.len();
            to.elements.push(Element { parent, children: Vec::new(), ..from[id].clone() });
            let children = from[id].children.iter().map(|c| copy(from, *c, Some(new), to)).collect();
            to[new].children = children;
            new
        }
        let mut tree = Tree { format: self.tree.format, ..Tree::default() };
        copy(&self.tree, self.id, None, &mut tree);
        let child = tree[0].children.iter().copied().find(|c| tree[*c].name == name);
        if let Some(child) = child {
            // An empty text makes a decimal without a value.
            tree[child].value = (!value.is_empty()).then(|| value.into());
        }
        ElementRef::new(Arc::new(tree), 0)
    }

    pub fn parent(&self) -> Option<ElementRef> {
        self.element().parent.map(|id| self.at(id))
    }

    pub fn is_same(&self, other: &ElementRef) -> bool {
        self.id == other.id && Arc::ptr_eq(&self.tree, &other.tree)
    }

    fn children(&self) -> impl Iterator<Item = (ElementRef, &Element)> {
        self.element().children.iter().map(|id| (self.at(*id), &self.tree[*id]))
    }
}

/// A value made by the engine.
#[derive(Debug, Clone)]
pub struct Value {
    pub data: Data,
    /// A FHIRPath System value, as opposed to a FHIR type.
    pub system: bool,
}

#[derive(Debug, Clone)]
pub enum Data {
    Boolean(bool),
    /// The text is given if it is not the canonical one, as `-0` or `007`.
    Integer(i32, Option<Arc<str>>),
    /// The text can differ from the canonical text of the value.
    Decimal(BigDecimal, Arc<str>),
    /// A string type, by name.
    Text(&'static str, Arc<str>),
    /// What has a type and no value: a string from Java's functions for keys, or a decimal whose last digit was cut.
    NoValue(&'static str),
    Date(Arc<DateTime>),
    Time(Arc<str>),
    Quantity(Arc<Quantity>),
}

impl Data {
    /// An integer made from its text, as `new IntegerType(String)` does.
    pub fn integer(text: &str) -> Option<Data> {
        let n: i32 = text.parse_number().ok()?;
        Some(Data::Integer(n, (n.to_string() != text).then(|| text.into())))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Data::Boolean(_) => "boolean",
            Data::Integer(..) => "integer",
            Data::Decimal(..) => "decimal",
            Data::Text(name, _) => name,
            Data::NoValue(name) => name,
            Data::Date(d) => d.kind.type_name(),
            Data::Time(_) => "time",
            Data::Quantity(_) => "Quantity",
        }
    }

    fn text(&self) -> Option<Cow<'_, str>> {
        Some(match self {
            Data::Boolean(b) => if *b { "true" } else { "false" }.into(),
            Data::Integer(_, Some(text)) => Cow::Borrowed(text.as_ref()),
            Data::Integer(n, None) => n.to_string().into(),
            Data::Decimal(_, text) | Data::Text(_, text) | Data::Time(text) => {
                Cow::Borrowed(text.as_ref())
            }
            Data::Date(d) => d.text().into(),
            Data::Quantity(_) | Data::NoValue(_) => return None,
        })
    }
}

impl From<Data> for Item {
    /// A System value.
    fn from(data: Data) -> Item {
        Item::Value(Value { data, system: true })
    }
}

impl From<bool> for Item {
    fn from(b: bool) -> Item {
        Data::Boolean(b).into()
    }
}

impl From<i32> for Item {
    fn from(n: i32) -> Item {
        Data::Integer(n, None).into()
    }
}

impl From<&str> for Item {
    fn from(s: &str) -> Item {
        Data::Text("string", s.into()).into()
    }
}

impl From<String> for Item {
    fn from(s: String) -> Item {
        Data::Text("string", s.into()).into()
    }
}

impl From<BigDecimal> for Item {
    fn from(d: BigDecimal) -> Item {
        let text = d.to_string().into();
        Data::Decimal(d, text).into()
    }
}

impl From<DateTime> for Item {
    fn from(d: DateTime) -> Item {
        Data::Date(Arc::new(d)).into()
    }
}

impl From<Quantity> for Item {
    fn from(q: Quantity) -> Item {
        Data::Quantity(Arc::new(q)).into()
    }
}

/// The generated class Java would use for a value. Some functions only accept certain classes, and
/// parsed content has none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Boolean,
    Integer,
    Decimal,
    String,
    DateTime,
    Date,
    Time,
    Quantity,
    Other,
}

pub const QUANTITY_TYPES: [&str; 7] =
    ["Quantity", "Age", "Duration", "Distance", "Count", "SimpleQuantity", "MoneyQuantity"];

const QUANTITY_CHILDREN: [&str; 5] = ["value", "comparator", "unit", "system", "code"];

pub const STRING_TYPES: [&str; 12] = [
    "string", "uri", "code", "oid", "id", "uuid", "sid", "markdown", "base64Binary", "canonical",
    "url", "xhtml",
];

fn fhir(data: Data) -> Item {
    Item::Value(Value { data, system: false })
}

impl Item {
    /// What Java's functions for keys give: a string of FHIR, perhaps without a value.
    pub fn key(text: Option<String>) -> Item {
        fhir(text.map_or(Data::NoValue("string"), |t| Data::Text("string", t.into())))
    }

    pub fn element(tree: Arc<Tree>, id: usize) -> Item {
        Item::Element(ElementRef::new(tree, id))
    }

    pub fn as_element(&self) -> Option<&ElementRef> {
        match self {
            Item::Element(e) => Some(e),
            _ => None,
        }
    }

    /// Whether these are the same object, not just equal.
    pub fn is_same(&self, other: &Item) -> bool {
        match (self, other) {
            (Item::Element(a), Item::Element(b)) => a.is_same(b),
            (Item::Object(a), Item::Object(b)) => a.is_same(b),
            _ => false,
        }
    }

    pub fn type_name(&self, model: &Model) -> Cow<'_, str> {
        match self {
            Item::Element(e) => element_type(model, e.element()),
            Item::Object(o) => Cow::Borrowed(&o.type_name),
            Item::Value(v) => v.data.type_name().into(),
            Item::TypeInfo(_) => "ClassInfo".into(),
        }
    }

    /// Whether the type is one of these, ignoring case.
    pub fn has_type(&self, model: &Model, names: &[&str]) -> bool {
        let found = self.type_name(model);
        names.iter().any(|n| n.eq_ignore_ascii_case(&found))
    }

    pub fn is_text(&self, model: &Model) -> bool {
        self.has_type(model, &STRING_TYPES)
    }

    pub fn is_primitive(&self, model: &Model) -> bool {
        match self {
            Item::Value(v) => !matches!(v.data, Data::Quantity(_)),
            Item::Element(e) => model.is_primitive(&element_type(model, e.element())),
            Item::Object(o) => o.primitive,
            _ => false,
        }
    }

    pub fn is_boolean(&self, model: &Model) -> bool {
        match self {
            Item::Value(v) => matches!(v.data, Data::Boolean(_)),
            Item::Element(e) => element_type(model, e.element()) == "boolean",
            Item::Object(o) => *o.type_name == *"boolean",
            _ => false,
        }
    }

    pub fn is_resource(&self, model: &Model) -> bool {
        match self {
            Item::Element(e) => e.element().property.is_resource(&model.context),
            Item::Object(o) => o.resource,
            _ => false,
        }
    }

    /// Whether this is a FHIRPath System value rather than FHIR content.
    pub fn is_system(&self) -> bool {
        match self {
            Item::Value(v) => v.system,
            Item::Element(_) | Item::Object(_) => false,
            Item::TypeInfo(_) => true,
        }
    }

    /// The value of a primitive, as text.
    pub fn text(&self, model: &Model) -> Option<Cow<'_, str>> {
        match self {
            Item::Element(e) => element_text(model, e),
            Item::Object(o) => o.text().map(Cow::Borrowed),
            Item::Value(v) => v.data.text(),
            _ => None,
        }
    }

    pub fn has_text(&self, model: &Model) -> bool {
        match self {
            Item::Element(_) => self.text(model).is_some(),
            _ => self.text(model).is_some_and(|t| !t.is_blank()),
        }
    }

    pub fn class(&self) -> Class {
        let name = match self {
            Item::Value(v) => v.data.type_name(),
            Item::Object(o) => &o.type_name,
            // JAVA-BUG(conversions-of-content): Java looks for its own classes, which a value of the content never is, so
            // that it is not converted. Right would be to go by the name of the type, as `toDate` does.
            _ => return Class::Other,
        };
        match name {
            "boolean" => Class::Boolean,
            "integer" | "positiveInt" | "unsignedInt" => Class::Integer,
            "decimal" => Class::Decimal,
            "string" | "code" | "markdown" => Class::String,
            "dateTime" => Class::DateTime,
            "date" => Class::Date,
            "time" => Class::Time,
            name if QUANTITY_TYPES.contains(&name) => Class::Quantity,
            _ => Class::Other,
        }
    }

    pub fn is_empty(&self, model: &Model) -> bool {
        match self {
            Item::Element(e) => is_empty(e),
            Item::Object(o) => o.is_empty(),
            Item::Value(Value { data: Data::Quantity(q), .. }) => q.is_empty(),
            Item::Value(v) => matches!(v.data, Data::NoValue(_)) || v.data.text().is_some_and(|t| t.is_empty()),
            // Java's base class says so, whatever these hold.
            _ => self.text(model).is_none(),
        }
    }

    /// Whether this is any kind of quantity.
    pub fn is_quantity(&self, model: &Model) -> bool {
        self.has_type(model, &QUANTITY_TYPES)
    }

    /// The value as a quantity. In parsed content only the type `Quantity` itself is one.
    pub fn quantity(&self, model: &Model) -> Result<Option<Arc<Quantity>>> {
        let child = |name: &str| {
            let text = match self {
                Item::Element(e) => named_child(model, e, name)?.and_then(|c| c.value.clone()),
                _ => self.child(model, name).and_then(|c| c.text(model).map(Cow::into_owned)),
            };
            Ok::<_, Error>(text)
        };
        match self {
            Item::Value(Value { data: Data::Quantity(q), .. }) => return Ok(Some(q.clone())),
            Item::Element(e) if element_type(model, e.element()) == "Quantity" => {}
            Item::Object(_) if self.class() == Class::Quantity => {}
            _ => return Ok(None),
        }
        let value = child("value")?.map(|v| {
            BigDecimal::parse(&v).ok_or_else(|| Error::new(decimal_error(&v)))
        });
        let filled = |name: &str| child(name).map(|s| s.filter(|s| !s.is_empty()));
        Ok(Some(Arc::new(Quantity {
            value: value.transpose()?,
            comparator: filled("comparator")?,
            unit: filled("unit")?,
            system: filled("system")?,
            code: filled("code")?,
        })))
    }

    /// The value read as a type of date, whatever type it is.
    pub fn date_time(&self, model: &Model, kind: temporal::Kind, zone: TimeZone) -> Result<Arc<DateTime>> {
        if let Item::Value(Value { data: Data::Date(d), .. }) = self {
            if d.kind == kind {
                return Ok(d.clone());
            }
        }
        // Own text: callers have looked for a value.
        let text = self.text(model).ok_or_else(|| Error::new("The date has no value"))?;
        Ok(Arc::new(DateTime::parse(kind, &text, zone)?))
    }

    /// The first child with this name.
    pub fn child(&self, model: &Model, name: &str) -> Option<Item> {
        let mut found = Vec::new();
        self.children(model, name, &mut found);
        found.into_iter().next()
    }

    pub fn child_text(&self, model: &Model, name: &str) -> Option<String> {
        self.child(model, name)?.text(model).map(Cow::into_owned)
    }

    /// The text of a child, if there is just one with the name.
    pub fn only_child_text(&self, model: &Model, name: &str) -> Option<String> {
        let mut found = Vec::new();
        self.children(model, name, &mut found);
        let [only] = found.as_slice() else { return None };
        only.text(model).map(Cow::into_owned)
    }

    /// Adds the values of a child. Choices answer to their name without the type.
    pub fn children(&self, model: &Model, name: &str, out: &mut Vec<Item>) {
        match self {
            Item::Element(e) => {
                let before = out.len();
                crate::budget::extend(out, element_children(model, e, name));
                note_unread(e, &out[before..]);
                if e.tree.has_unread_child(e.id, name) {
                    MET_UNREAD.set(true);
                }
            }
            Item::Object(o) if o.primitive && name == "value" => {
                crate::budget::extend(out, o.text().map(|t| fhir(Data::Text("string", t.into()))));
            }
            Item::Object(o) => {
                let all = o.children(model).into_iter();
                let stem = |n: &str| n.strip_suffix("[x]").unwrap_or(n) == name;
                crate::budget::extend(out, all.filter(|c| stem(&c.name)).map(Item::Object));
            }
            Item::Value(v) => match &v.data {
                Data::Quantity(q) => crate::budget::extend(out, quantity_child(q, name)),
                data if name == "value" => {
                    crate::budget::extend(out, data.text().map(|t| fhir(Data::Text("string", t.as_ref().into()))));
                }
                _ => {}
            },
            Item::TypeInfo(of) => {
                let system = of.is_system();
                let found = of.type_name(model);
                let text = match name {
                    "name" if system => capitalize(&found),
                    "name" => found.into_owned(),
                    "namespace" => if system { "System" } else { "FHIR" }.to_string(),
                    _ => return,
                };
                out.push(fhir(Data::Text("string", text.into())));
            }
        }
    }

    /// Adds all children, with those of one name together.
    pub fn all_children(&self, model: &Model, out: &mut Vec<Item>) {
        let before = out.len();
        self.children_to_compare(model, out);
        if let Item::Element(e) = self {
            note_unread(e, &out[before..]);
        }
    }

    /// The same for a comparison, which says nothing about what could not be read: a thing is equal to itself all the same.
    fn children_to_compare(&self, model: &Model, out: &mut Vec<Item>) {
        match self {
            Item::Element(e) => {
                let all: Vec<(ElementRef, &Element)> = crate::budget::collect(e.children());
                let mut order: HashMap<&str, usize> = HashMap::new();
                for (_, c) in &all {
                    let next = order.len();
                    order.entry(&c.name).or_insert(next);
                }
                let mut sorted = crate::budget::collect(all.iter().map(|(r, c)| (order[c.name.as_str()], r)));
                sorted.sort_by_key(|(position, _)| *position);
                crate::budget::extend(out, sorted.into_iter().map(|(_, r)| Item::Element(r.clone())));
            }
            Item::Object(o) => crate::budget::extend(out, o.children(model).into_iter().map(Item::Object)),
            Item::Value(Value { data: Data::Quantity(q), .. }) => {
                crate::budget::extend(out, QUANTITY_CHILDREN.iter().filter_map(|n| quantity_child(q, n)));
            }
            _ => {}
        }
    }

    /// The name of a child in its parent.
    pub fn name(&self) -> &str {
        match self {
            Item::Element(e) => &e.element().name,
            Item::Object(o) => &o.name,
            _ => "",
        }
    }

    /// The names a polymorphic path such as `valueQuantity` could start with.
    pub fn choice_stems(&self, model: &Model) -> Vec<String> {
        match self {
            Item::Object(o) => {
                let properties = o.properties(model);
                let names = properties.iter().map(|p| p.name().to_string());
                names.filter_map(|n| n.strip_suffix("[x]").map(str::to_string)).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn id(&self, model: &Model) -> Option<String> {
        match self {
            Item::Element(e) => element_id(e),
            Item::Object(_) => self.child_text(model, "id"),
            _ => None,
        }
    }

    /// The text Java prints for something that is not a primitive.
    pub fn describe(&self, model: &Model) -> String {
        match self {
            Item::Element(e) => describe_element(model, e),
            Item::Value(Value { data: Data::Quantity(_), .. }) => "Quantity".into(),
            Item::Object(o) if o.resource && o.properties(model).iter().any(|p| p.name() == "url") => {
                let text = |name| o.node().and_then(|n| n.str_at(name)).filter(|t| !t.is_empty());
                let version = text("version").map(|v| format!("|{v}")).unwrap_or_default();
                format!("{}[{}{version}]", o.type_name, text("url").unwrap_or("null"))
            }
            _ => self.type_name(model).into_owned(),
        }
    }

    /// A number that is the same for all that are equal, so that those with different ones need not be compared. Nothing if
    /// that is not known, or if a comparison could fail. It is made from the names of the children and their texts, except
    /// those of dates, where different ones can be equal.
    pub fn likeness(&self, model: &Model) -> Option<u64> {
        let Item::Element(e) = self else { return None };
        if e.tree.has_blank_values() || self.is_primitive(model) {
            return None;
        }
        let of_child = |(child, _): (ElementRef, &Element)| {
            let child = Item::Element(child);
            let mut hasher = std::hash::DefaultHasher::new();
            name_to_compare(&child, model).filter(|_| has_content(&child, model))?.hash(&mut hasher);
            if child.is_primitive(model) && date_kind(&child.type_name(model)).is_none() {
                child.text(model).hash(&mut hasher);
            }
            Some(hasher.finish())
        };
        // Their order does not count.
        Some(e.children().filter_map(of_child).fold(0, u64::wrapping_add))
    }

    /// Deep equality with `self` as the object asked.
    pub fn equals_deep(&self, other: &Item, model: &Model, zone: TimeZone) -> Result<bool> {
        Ok(match (self, other) {
            (Item::Element(e), _) => element_equals(e, self, other, model, zone)?,
            // Java's base class only checks that there is something to compare with.
            (Item::TypeInfo(_), _) => true,
            (_, Item::Element(_)) => false,
            (Item::Value(a), Item::Value(b)) => {
                a.data.type_name() == b.data.type_name() && same_value(&a.data, &b.data)
            }
            (Item::Object(a), Item::Object(b)) => object_equals(a, b, model, zone)?,
            // Java compares classes, so a value never equals a definition's element of its type
            // unless both are the same class of primitive.
            _ => {
                self.is_primitive(model)
                    && other.is_primitive(model)
                    && self.type_name(model) == other.type_name(model)
                    && self.text(model) == other.text(model)
            }
        })
    }
}

fn same_value(a: &Data, b: &Data) -> bool {
    match (a, b) {
        (Data::Decimal(a, _), Data::Decimal(b, _)) => a == b,
        (Data::Date(a), Data::Date(b)) => a.same_moment(b),
        (Data::Quantity(a), Data::Quantity(b)) => a == b,
        _ => a.text() == b.text(),
    }
}

fn quantity_child(q: &Quantity, name: &str) -> Option<Item> {
    let text = |kind, s: &Option<String>| Some(Data::Text(kind, s.as_deref()?.into()));
    let data = match name {
        "value" => {
            let value = q.value.clone()?;
            let text = value.to_string().into();
            Data::Decimal(value, text)
        }
        "comparator" => text("code", &q.comparator)?,
        "unit" => text("string", &q.unit)?,
        "system" => text("uri", &q.system)?,
        "code" => text("code", &q.code)?,
        _ => return None,
    };
    Some(fhir(data))
}

/// The type of an element, without allocating for the usual cases.
pub fn element_type<'a>(model: &Model, e: &'a Element) -> Cow<'a, str> {
    if let Some(name) = &e.type_name {
        return Cow::Borrowed(name);
    }
    let p = &e.property;
    if let Some(chosen) = &p.chosen {
        return Cow::Borrowed(&chosen.code);
    }
    if let ([only], None) = (p.definition.types.as_slice(), &p.definition.content_reference) {
        if !only.code.is_empty() && p.definition.path.contains('.') {
            return Cow::Borrowed(&only.code);
        }
    }
    let found = p.type_name(&model.context, &e.name).ok().flatten();
    Cow::Owned(found.unwrap_or_default())
}

fn element_text<'a>(model: &Model, e: &'a ElementRef) -> Option<Cow<'a, str>> {
    let element = e.element();
    if element.xhtml.is_some() || element.rare.xhtml_source.is_some() {
        return element.primitive_value().map(Cow::Owned);
    }
    if element.value.is_some() || element.children.is_empty() {
        return element.value.as_deref().map(Cow::Borrowed);
    }
    if model.is_primitive(&element_type(model, element)) || !can_have_value(model, element) {
        return None;
    }
    let child = element.children.iter().find(|c| e.tree[**c].name == "value")?;
    // One level is enough: the value of a logical type is a primitive.
    e.tree[*child].value.as_deref().map(Cow::Borrowed)
}

/// Whether an element of a logical model has a type that is, or holds, a primitive value.
fn can_have_value(model: &Model, element: &Element) -> bool {
    let p = &element.property;
    let Ok(Some(name)) = p.type_name(&model.context, &element.name) else { return false };
    if model.is_primitive(&name) {
        return true;
    }
    if p.structure.kind != SdKind::Logical {
        return false;
    }
    let folder = p.structure.url.rfind('/').map_or("", |i| &p.structure.url[..=i]);
    let found = model.fetch_structure(&format!("{folder}{name}"));
    let Some(sd) = found.or_else(|| model.fetch_structure(&super::model::code_url(&name))) else {
        return false;
    };
    let value = format!("{}.value", sd.id.as_deref().unwrap_or(""));
    sd.kind == SdKind::Primitive
        || sd.kind == SdKind::Logical
            && sd.elements_or_none().iter().any(|ed| {
                ed.path == value && ed.types.len() == 1 && model.is_primitive(&ed.types[0].raw_code)
            })
}

fn is_choice_of(element: &Element, name: &str) -> bool {
    element.name.starts_with(name)
        && element.property.is_choice()
        && element.property.name().strip_suffix("[x]") == Some(name)
}

/// The first of what [`Item::children`] finds.
pub fn first_child(model: &Model, e: &ElementRef, name: &str) -> Option<Item> {
    element_children(model, e, name).next()
}

fn element_children<'a>(model: &Model, e: &'a ElementRef, name: &'a str) -> impl Iterator<Item = Item> + 'a {
    let element = e.element();
    let value = element.value.as_deref().filter(|v| name == "value" && !v.is_empty());
    let value = value.filter(|_| model.is_primitive(&element_type(model, element)));
    let value = value.map(|v| fhir(Data::Text("string", v.into())));
    // When there are many children, Java looks them up in an index that has choices only under the
    // name without the type.
    let indexed = element.children.len() > 20;
    let is_it = move |child: &Element| match child.property.name().strip_suffix("[x]") {
        Some(stem) if indexed => stem == name,
        _ => child.name == name || is_choice_of(child, name),
    };
    let children = if value.is_some() { None } else { Some(e.tree.children_where(e.id, is_it)) };
    value.into_iter().chain(children.into_iter().flatten().map(|id| Item::Element(e.at(id))))
}

/// The only child with a name; an error if there are several.
fn named_child<'a>(model: &Model, e: &'a ElementRef, name: &str) -> Result<Option<&'a Element>> {
    let mut found = None;
    for id in &e.element().children {
        let child = &e.tree[*id];
        let matches = child.name == name || {
            let stem = child.name.strip_suffix(capitalize(&element_type(model, child)).as_str());
            stem == Some(name) && child.property.definition.path.ends_with("[x]")
        };
        if matches && found.replace(child).is_some() {
            return Err(Error::new(format!(
                "Attempt to read a single element when there is more than one present ({name})"
            )));
        }
    }
    Ok(found)
}

fn element_id(e: &ElementRef) -> Option<String> {
    e.tree.children_where(e.id, |c| c.name == "id").next().and_then(|id| e.tree[id].value.clone())
}

fn is_empty(e: &ElementRef) -> bool {
    let element = e.element();
    element.value.is_none() && element.xhtml.is_none() && e.children().all(|(c, _)| is_empty(&c))
}

thread_local! {
    static MET_UNREAD: Cell<bool> = const { Cell::new(false) };
}

fn note_unread(parent: &ElementRef, children: &[Item]) {
    let unread = |i: &Item| matches!(i, Item::Element(e) if e.tree.is_unread(e.id) || e.tree.holds_unread(e.id));
    if !parent.tree.unread.is_empty() && (parent.tree.is_unread(parent.id) || children.iter().any(unread)) {
        MET_UNREAD.set(true);
    }
}

/// Whether this thread has come to content that could not be read (`Tree::unread`) since it asked last. An expression is not false
/// then, but cannot be answered.
pub(crate) fn has_met_unread() -> bool {
    MET_UNREAD.take()
}

fn describe_element(model: &Model, e: &ElementRef) -> String {
    let element = e.element();
    let found = element_type(model, element);
    let content = match &element.value {
        Some(value) => value.clone(),
        // Java has gone through all elements before, so that each has a list of children, which can be empty.
        None => format!("{} children", element.children.len()),
    };
    if !element.property.is_resource(&model.context) {
        return format!("{}={found}[{content}]", element.name);
    }
    let id = element_id(e).unwrap_or("null".into());
    if element.name == found {
        return format!("{found}/{id}[{content}]");
    }
    format!("{}={found}/{id}[{content}]", element.name)
}

/// Children with content, by the name in their definition.
fn children_by_name(item: &Item, model: &Model) -> BTreeMap<String, Vec<Item>> {
    let mut result: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    if let Item::Value(Value { data: Data::Quantity(q), .. }) = item {
        let named = QUANTITY_CHILDREN.iter().map(|n| (*n, quantity_child(q, n)));
        return named.filter_map(|(n, child)| Some((n.to_string(), vec![child?]))).collect();
    }
    let mut all = Vec::new();
    item.children_to_compare(model, &mut all);
    for child in all {
        let Some(name) = name_to_compare(&child, model).map(str::to_string) else { continue };
        if has_content(&child, model) {
            result.entry(name).or_default().push(child);
        }
    }
    result
}

fn name_to_compare<'i>(child: &'i Item, model: &Model) -> Option<&'i str> {
    match child {
        // A resource has the property of its own type, so it goes by its own name.
        Item::Element(e) if child.is_resource(model) => Some(&e.element().name),
        Item::Element(e) => Some(e.element().property.name()),
        Item::Object(o) => Some(&o.name),
        _ => None,
    }
}

fn has_content(child: &Item, model: &Model) -> bool {
    !child.is_empty(model) || child.text(model).is_some()
}

/// How dates are compared, for the types that are.
fn date_kind(type_name: &str) -> Option<temporal::Kind> {
    match type_name {
        "date" => Some(temporal::Kind::Date),
        "dateTime" => Some(temporal::Kind::DateTime),
        "instant" => Some(temporal::Kind::Instant),
        _ => None,
    }
}

/// Whether two resources have different ids. Every contained resource is compared with the one that it is in, which can have
/// many. Where a comparison can fail, the order of all of them counts, and this says nothing.
fn have_other_ids(a: &Item, b: &Item, model: &Model, zone: TimeZone) -> Result<bool> {
    let (Item::Element(x), Item::Element(y)) = (a, b) else { return Ok(false) };
    if !a.is_resource(model) || x.tree.has_blank_values() || y.tree.has_blank_values() {
        return Ok(false);
    }
    let ids = |e: &ElementRef| -> Vec<Item> {
        let all = e.tree.children_where(e.id, |c| c.property.name() == "id").map(|id| Item::Element(e.at(id)));
        all.filter(|c| !c.is_empty(model) || c.text(model).is_some()).collect()
    };
    let (mine, theirs) = (ids(x), ids(y));
    for (i, j) in mine.iter().zip(&theirs) {
        if !compare_deep(i, j, model, zone)? {
            return Ok(true);
        }
    }
    Ok(mine.len() != theirs.len())
}

fn same_children(a: &Item, b: &Item, model: &Model, zone: TimeZone) -> Result<bool> {
    if have_other_ids(a, b, model, zone)? {
        return Ok(false);
    }
    let (mine, theirs) = (children_by_name(a, model), children_by_name(b, model));
    if mine.len() != theirs.len() {
        return Ok(false);
    }
    for (name, list) in &mine {
        let Some(other) = theirs.get(name).filter(|o| o.len() == list.len()) else { return Ok(false) };
        for (x, y) in list.iter().zip(other) {
            if !compare_deep(x, y, model, zone)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Deep equality that asks parsed content first, whichever side it is on.
pub fn compare_deep(a: &Item, b: &Item, model: &Model, zone: TimeZone) -> Result<bool> {
    // Java looks into the same thing too, and fails on dates without a value.
    let fails = |i: &Item| matches!(i, Item::Element(e) if e.tree.has_blank_values());
    if a.is_same(b) && !fails(a) {
        return Ok(true);
    }
    match (a, b) {
        (Item::Element(_), _) => a.equals_deep(b, model, zone),
        (_, Item::Element(_)) => b.equals_deep(a, model, zone),
        _ => a.equals_deep(b, model, zone),
    }
}

fn element_equals(e: &ElementRef, this: &Item, other: &Item, model: &Model, zone: TimeZone) -> Result<bool> {
    crate::budget::look();
    let (mine, theirs) = (this.type_name(model), other.type_name(model));
    if this.is_primitive(model) || other.is_primitive(model) {
        let is_id = |t: &str| matches!(t, "id" | "string");
        let property = &e.element().property;
        // An element's id has a different type in some versions.
        let same_type = mine == theirs
            || property.name() == "id"
                && !property.is_resource(&model.context)
                && is_id(&mine)
                && is_id(&theirs);
        let both = this.is_primitive(model) && other.is_primitive(model);
        if !both || !same_type || !same_primitive(&mine, this, other, model, zone)? {
            return Ok(false);
        }
    }
    if (this.is_resource(model) || other.is_resource(model))
        && !(this.is_resource(model) && other.is_resource(model) && mine == theirs)
    {
        return Ok(false);
    }
    same_children(this, other, model, zone)
}

fn same_primitive(name: &str, a: &Item, b: &Item, model: &Model, zone: TimeZone) -> Result<bool> {
    if let Some(kind) = date_kind(name) {
        let is_empty = |i: &Item| i.text(model).is_some_and(|t| temporal::is_blank(&t));
        let is_date = |i: &Item| is_empty(i) || i.date_time(model, kind, zone).is_ok();
        if (is_empty(a) || is_empty(b)) && is_date(a) && is_date(b) {
            // JAVA-BUG(dates-without-a-value-in-expressions): an empty text makes a date without a value, which is
            // compared all the same, and fails. Right would be that it equals only another one without a value.
            let has_zone = |i: &Item| {
                let text = i.text(model).unwrap_or_default();
                text.split_once('T').is_some_and(|(_, time)| time.contains(['Z', '+', '-']))
            };
            let (call, of) = match has_zone(a) == has_zone(b) {
                true => ("java.lang.Integer.intValue()", "getYear()"),
                false => ("java.util.Date.getTime()", "getValue()"),
            };
            return Err(Error::new(format!(
                "Cannot invoke \"{call}\" because the return value of \"org.hl7.fhir.model.core.BaseDateTimeType.{of}\" is null"
            )));
        }
        let dates = (a.date_time(model, kind, zone), b.date_time(model, kind, zone));
        if let (Ok(a), Ok(b)) = dates {
            return Ok(a.equals(&b) == Some(true));
        }
    }
    Ok(a.text(model) == b.text(model))
}

/// JSON content with the types its definition gives it.
#[derive(Debug, Clone)]
pub struct Object {
    root: Arc<Node>,
    /// Where the value is, as positions in the objects and arrays that hold it.
    value: Option<Vec<u32>>,
    /// Where the id and extensions of a primitive are.
    extra: Option<Vec<u32>>,
    /// The name in the definition; choices keep their `[x]`.
    name: String,
    element_name: String,
    type_name: Arc<str>,
    primitive: bool,
    resource: bool,
    property: Property,
}

fn follow<'a>(root: &'a Node, path: &[u32]) -> Option<&'a Node> {
    path.iter().try_fold(root, |node, i| match &node.kind {
        Kind::Object(o) => o.props.get(*i as usize).map(|p| &p.value),
        Kind::Array(a) => a.items.get(*i as usize),
        _ => None,
    })
}

fn extend(path: &[u32], next: usize) -> Vec<u32> {
    path.iter().copied().chain([next as u32]).collect()
}

impl Object {
    /// Wraps a resource. Gives nothing if its type has no definition.
    pub fn resource(root: Arc<Node>, model: &Model) -> Option<Arc<Object>> {
        Object::resource_at(root, Vec::new(), None, model).map(Arc::new)
    }

    /// Wraps a resource whose elements are those of another definition than its type has here.
    pub fn resource_as(root: Arc<Node>, structure: Arc<StructureDefinition>) -> Option<Arc<Object>> {
        let type_name = root.str_at("resourceType")?.to_string();
        Some(Arc::new(Object::resource_of(root, Vec::new(), None, type_name, Property::root(structure)?)))
    }

    /// Wraps an element of a definition, such as an ElementDefinition, by type.
    pub fn typed(root: Arc<Node>, type_name: &str, model: &Model) -> Option<Arc<Object>> {
        let property = Property::root(model.fetch_type(type_name)?)?;
        Some(Arc::new(Object {
            root,
            value: Some(Vec::new()),
            extra: None,
            name: type_name.into(),
            element_name: type_name.into(),
            type_name: type_name.into(),
            primitive: model.is_primitive(type_name),
            resource: false,
            property,
        }))
    }

    fn resource_at(root: Arc<Node>, path: Vec<u32>, name: Option<&str>, model: &Model) -> Option<Object> {
        let type_name = follow(&root, &path)?.str_at("resourceType")?.to_string();
        let property = Property::root(model.fetch_type(&type_name)?)?;
        Some(Object::resource_of(root, path, name, type_name, property))
    }

    fn resource_of(root: Arc<Node>, path: Vec<u32>, name: Option<&str>, type_name: String, property: Property) -> Object {
        Object {
            root,
            value: Some(path),
            extra: None,
            name: name.unwrap_or(&type_name).into(),
            element_name: type_name.clone(),
            type_name: type_name.into(),
            primitive: false,
            resource: true,
            property,
        }
    }

    pub fn node(&self) -> Option<&Node> {
        follow(&self.root, self.value.as_ref()?)
    }

    fn is_same(&self, other: &Object) -> bool {
        Arc::ptr_eq(&self.root, &other.root)
            && self.value == other.value
            && self.extra == other.extra
    }

    fn text(&self) -> Option<&str> {
        let node = self.node().filter(|_| self.primitive)?;
        // The class for ids drops the server and version that a full URL has.
        let text = node.primitive_text()?;
        if *self.type_name == *"id" && text.contains('/') {
            let unversioned = text.split("/_history/").next().unwrap_or(text);
            return unversioned.rsplit('/').next();
        }
        Some(text)
    }

    fn is_empty(&self) -> bool {
        fn has_content(node: &Node) -> bool {
            match &node.kind {
                Kind::Object(o) => o.props.iter().any(|p| has_content(&p.value)),
                Kind::Array(a) => a.items.iter().any(has_content),
                Kind::Null => false,
                Kind::String(s) => !s.is_empty(),
                _ => true,
            }
        }
        let extra = self.extra.as_ref().and_then(|p| follow(&self.root, p));
        !self.node().into_iter().chain(extra).any(has_content)
    }

    fn properties(&self, model: &Model) -> Arc<Properties> {
        self.property.children(&model.context, &self.element_name, None).unwrap_or_default()
    }

    fn children(&self, model: &Model) -> Vec<Arc<Object>> {
        let holder = if self.primitive { &self.extra } else { &self.value };
        let Some(path) = holder else { return Vec::new() };
        let Some(object) = follow(&self.root, path).and_then(Node::as_object) else {
            return Vec::new();
        };
        let position = |name: &str| object.props.iter().position(|p| p.name == name);
        let mut out = Vec::new();
        for property in self.properties(model).iter() {
            let name = property.name().to_string();
            let mut names = vec![name.clone()];
            if let Some(stem) = name.strip_suffix("[x]") {
                let types = property.definition.types.iter();
                names = types.map(|t| format!("{stem}{}", capitalize(&t.code))).collect();
            }
            for element_name in names {
                let (value, extra) = (position(&element_name), position(&format!("_{element_name}")));
                if value.is_none() && extra.is_none() {
                    continue;
                }
                let main = value.map(|i| (extend(path, i), &object.props[i].value));
                let extra = extra.map(|i| (extend(path, i), &object.props[i].value));
                self.add_values(model, &property, &element_name, main, extra, &mut out);
            }
        }
        out
    }

    fn add_values(
        &self,
        model: &Model,
        property: &Property,
        element_name: &str,
        main: Option<(Vec<u32>, &Node)>,
        extra: Option<(Vec<u32>, &Node)>,
        out: &mut Vec<Arc<Object>>,
    ) {
        let count = |v: &Option<(Vec<u32>, &Node)>| {
            v.as_ref().and_then(|(_, n)| n.as_array()).map(<[Node]>::len)
        };
        let Some(length) = count(&main).max(count(&extra)) else {
            let (value, extra) = (main.map(|m| m.0), extra.map(|e| e.0));
            crate::budget::extend(out, self.make(model, property, element_name, value, extra).map(Arc::new));
            return;
        };
        for i in 0..length {
            let item = |v: &Option<(Vec<u32>, &Node)>| {
                let (path, node) = v.as_ref()?;
                node.as_array()?.get(i)?;
                Some(extend(path, i))
            };
            let made = self.make(model, property, element_name, item(&main), item(&extra));
            crate::budget::extend(out, made.map(Arc::new));
        }
    }

    fn make(
        &self,
        model: &Model,
        property: &Property,
        element_name: &str,
        value: Option<Vec<u32>>,
        extra: Option<Vec<u32>>,
    ) -> Option<Object> {
        if let Some(path) = &value {
            let holds_resource = property.is_resource(&model.context);
            if holds_resource && follow(&self.root, path)?.get("resourceType").is_some() {
                let name = Some(property.name());
                return Object::resource_at(self.root.clone(), path.clone(), name, model);
            }
        }
        let code = property.type_name(&model.context, element_name).ok()??;
        // Elements without a type of their own are named by their path.
        let type_name = match (&property.definition.content_reference, code.as_str()) {
            (Some(r), _) => r.rsplit('#').next().unwrap_or(r).to_string(),
            (None, "Element" | "BackboneElement") => property.definition.path.clone(),
            _ => code,
        };
        Some(Object {
            root: self.root.clone(),
            value,
            extra,
            name: property.name().into(),
            element_name: element_name.into(),
            primitive: model.is_primitive(&type_name),
            type_name: type_name.into(),
            resource: false,
            property: property.clone(),
        })
    }
}

fn object_equals(a: &Arc<Object>, b: &Arc<Object>, model: &Model, zone: TimeZone) -> Result<bool> {
    if a.type_name != b.type_name {
        return Ok(false);
    }
    if a.primitive && a.text() != b.text() {
        let kind = match &*a.type_name {
            "date" => temporal::Kind::Date,
            "dateTime" => temporal::Kind::DateTime,
            "instant" => temporal::Kind::Instant,
            _ => return Ok(false),
        };
        // The generated classes compare moments, whatever the precision.
        let read = |o: &Object| o.text().and_then(|t| DateTime::parse(kind, t, zone).ok());
        let (Some(x), Some(y)) = (read(a), read(b)) else { return Ok(false) };
        if !x.same_moment(&y) {
            return Ok(false);
        }
    }
    same_children(&Item::Object(a.clone()), &Item::Object(b.clone()), model, zone)
}
