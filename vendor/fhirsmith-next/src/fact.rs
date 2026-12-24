//! Facts: what a code system says of one of its concepts, as a provider reads it (an
//! edition's rows, a code system resource's concept, a procedural registry) and as the view
//! lays supplements and display languages over it (`View::apply_facts`) for the operations
//! to read.
//!
//! A fact is typed: its elements are fields, and so are the marks the providers and the
//! view leave on it for the operations (`_baseDisplay`, `_dialectDisplay`, ...: the names
//! they have in `to_value`). Text is shared (`Text`): a fact copied out of a view's cache,
//! or a designation listed twice, copies no string. A code system resource's concept can
//! carry any element: those a fact has no field for are kept as JSON (`other`, and
//! `Designation`'s, `Coding`'s and `Property`'s own), so that a fact made from JSON gives the
//! same JSON back. Designations, codings and properties remember the order their elements
//! were set in, as a JSON object does, because expansion rows list designations as they are.
use serde_json::{Map, Number, Value};
use std::sync::Arc;

/// A text of a fact: a constant, or a string shared by the facts and designations that
/// have it.
#[derive(Clone)]
pub enum Text {
    Static(&'static str),
    Shared(Arc<str>),
}
impl Text {
    /// A copy of `s`, to share.
    pub fn copy(s: &str) -> Self {
        Self::Shared(Arc::from(s))
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::Static(s) => s,
            Self::Shared(s) => s,
        }
    }
}
impl std::ops::Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl std::borrow::Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}
impl From<&'static str> for Text {
    fn from(s: &'static str) -> Self {
        Self::Static(s)
    }
}
impl From<String> for Text {
    fn from(s: String) -> Self {
        Self::Shared(Arc::from(s))
    }
}
impl From<Box<str>> for Text {
    fn from(s: Box<str>) -> Self {
        Self::Shared(Arc::from(s))
    }
}
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}
impl Eq for Text {}
impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}
impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}
impl std::hash::Hash for Text {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state)
    }
}
impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}
impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}
impl From<&Text> for Value {
    fn from(t: &Text) -> Value {
        Value::String(t.as_str().to_owned())
    }
}
impl From<Text> for Value {
    fn from(t: Text) -> Value {
        Value::String(t.as_str().to_owned())
    }
}
impl serde::Serialize for Text {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// A string member of a JSON object as a `Text`, None when it is not a string.
fn text(v: &Value) -> Option<Text> {
    v.as_str().map(Text::copy)
}

/// The order a record's elements were set in, as a JSON object lists them: up to 16 slots
/// of 4 bits, each a member's number (`EXTRA` for the next of the record's other members,
/// which keep their own order). A record of more members lists the rest after these.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Order(u64);
const EXTRA: u8 = 15;
impl Order {
    fn len(self) -> usize {
        (0..16)
            .take_while(|i| (self.0 >> (4 * i)) & 15 != 0)
            .count()
    }
    fn slots(self) -> impl Iterator<Item = u8> {
        (0..16)
            .map(move |i| ((self.0 >> (4 * i)) & 15) as u8)
            .take_while(|s| *s != 0)
    }
    fn position(self, slot: u8) -> Option<usize> {
        self.slots().position(|s| s == slot)
    }
    /// Notes `slot` as set last unless it is set already (a JSON object keeps a member's
    /// place when its value changes).
    fn set(&mut self, slot: u8) {
        if slot != EXTRA && self.position(slot).is_some() {
            return;
        }
        let n = self.len();
        if n < 16 {
            self.0 |= u64::from(slot) << (4 * n);
        }
    }
    fn get(self, at: usize) -> u8 {
        ((self.0 >> (4 * at)) & 15) as u8
    }
    fn put(&mut self, at: usize, slot: u8) {
        self.0 = (self.0 & !(15 << (4 * at))) | (u64::from(slot) << (4 * at));
    }
    /// Removes `slot` as `serde_json::Map::remove` removes a member: the last member takes
    /// its place. When the last is one of the other members, `extra` (theirs, in order) is
    /// put in the order they are then listed in.
    fn swap_remove<T>(&mut self, slot: u8, extra: &mut Vec<T>) {
        let Some(at) = self.position(slot) else {
            return;
        };
        let last = self.len() - 1;
        let moved = self.get(last);
        self.put(last, 0);
        if at != last {
            self.put(at, moved);
            if moved == EXTRA && extra.len() > 1 {
                // the extra listed last is now listed at `at`: after those listed before it
                let before = (0..at).filter(|i| self.get(*i) == EXTRA).count();
                if let Some(e) = extra.pop() {
                    extra.insert(before, e);
                }
            }
        }
    }
}

/// Other members of a record, in order.
type Extra = Vec<(String, Value)>;

fn extra_get<'a>(extra: &'a Extra, key: &str) -> Option<&'a Value> {
    extra.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Whether two lists of other members have the same members (in any order).
fn same_extra(a: &Extra, b: &Extra) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| extra_get(b, k) == Some(v))
}

/// Writes a record's members in its order: `typed` gives a typed member's key and value.
fn write_ordered<'a>(
    order: Order,
    extra: &Extra,
    mut typed: impl FnMut(u8) -> Option<(&'a str, Value)>,
) -> Value {
    let mut out = Map::with_capacity(order.len() + extra.len());
    let mut extras = extra.iter();
    for slot in order.slots() {
        if slot == EXTRA {
            if let Some((k, v)) = extras.next() {
                out.insert(k.clone(), v.clone());
            }
        } else if let Some((k, v)) = typed(slot) {
            out.insert(k.to_owned(), v);
        }
    }
    for (k, v) in extras {
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

/// A coding: a designation's `use`, a Coding property's value.
#[derive(Clone, Default, Debug)]
pub struct Coding {
    system: Option<Text>,
    version: Option<Text>,
    code: Option<Text>,
    display: Option<Text>,
    extra: Extra,
    order: Order,
}
const C_SYSTEM: u8 = 1;
const C_VERSION: u8 = 2;
const C_CODE: u8 = 3;
const C_DISPLAY: u8 = 4;
impl Coding {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn system(&self) -> Option<&str> {
        self.system.as_deref()
    }
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }
    pub fn display(&self) -> Option<&str> {
        self.display.as_deref()
    }
    pub fn with_system(mut self, t: impl Into<Text>) -> Self {
        self.system = Some(t.into());
        self.order.set(C_SYSTEM);
        self
    }
    pub fn with_version(mut self, t: impl Into<Text>) -> Self {
        self.version = Some(t.into());
        self.order.set(C_VERSION);
        self
    }
    pub fn with_code(mut self, t: impl Into<Text>) -> Self {
        self.code = Some(t.into());
        self.order.set(C_CODE);
        self
    }
    pub fn with_display(mut self, t: impl Into<Text>) -> Self {
        self.display = Some(t.into());
        self.order.set(C_DISPLAY);
        self
    }
    /// A member of this key that is null.
    pub fn with_null(mut self, key: &str) -> Self {
        self.extra.push((key.to_owned(), Value::Null));
        self.order.set(EXTRA);
        self
    }
    /// Another member, by its JSON key.
    pub fn extra(&self, key: &str) -> Option<&Value> {
        extra_get(&self.extra, key)
    }
    pub fn from_value(v: &Value) -> Self {
        let mut c = Self::default();
        for (k, v) in v.as_object().into_iter().flatten() {
            let (slot, field) = match k.as_str() {
                "system" => (C_SYSTEM, &mut c.system),
                "version" => (C_VERSION, &mut c.version),
                "code" => (C_CODE, &mut c.code),
                "display" => (C_DISPLAY, &mut c.display),
                _ => {
                    c.extra.push((k.clone(), v.clone()));
                    c.order.set(EXTRA);
                    continue;
                }
            };
            match text(v) {
                Some(t) => {
                    *field = Some(t);
                    c.order.set(slot);
                }
                None => {
                    c.extra.push((k.clone(), v.clone()));
                    c.order.set(EXTRA);
                }
            }
        }
        c
    }
    pub fn to_value(&self) -> Value {
        write_ordered(self.order, &self.extra, |slot| {
            let (k, t) = match slot {
                C_SYSTEM => ("system", &self.system),
                C_VERSION => ("version", &self.version),
                C_CODE => ("code", &self.code),
                C_DISPLAY => ("display", &self.display),
                _ => return None,
            };
            t.as_ref().map(|t| (k, t.into()))
        })
    }
}
impl serde::Serialize for Coding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        let mut extras = self.extra.iter();
        for slot in self.order.slots() {
            if slot == EXTRA {
                if let Some((k, v)) = extras.next() {
                    map.serialize_entry(k, v)?;
                }
            } else {
                let entry = match slot {
                    C_SYSTEM => self.system.as_ref().map(|t| ("system", t)),
                    C_VERSION => self.version.as_ref().map(|t| ("version", t)),
                    C_CODE => self.code.as_ref().map(|t| ("code", t)),
                    C_DISPLAY => self.display.as_ref().map(|t| ("display", t)),
                    _ => None,
                };
                if let Some((k, t)) = entry {
                    map.serialize_entry(k, t)?;
                }
            }
        }
        for (k, v) in extras {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}
impl PartialEq for Coding {
    fn eq(&self, other: &Self) -> bool {
        self.system == other.system
            && self.version == other.version
            && self.code == other.code
            && self.display == other.display
            && same_extra(&self.extra, &other.extra)
    }
}

/// `use` of the display designations FHIRsmith adds (hl7TermMaintInfra
/// `preferredForLanguage`).
pub fn preferred_for_language() -> Arc<Coding> {
    static USE: std::sync::LazyLock<Arc<Coding>> = std::sync::LazyLock::new(|| {
        Arc::new(
            Coding::new()
                .with_system("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra")
                .with_code("preferredForLanguage")
                .with_display("Preferred For Language"),
        )
    });
    USE.clone()
}

/// A designation of a concept: its text, language and use, a status where it is not active
/// (SNOMED CT `$lookup`), and a code system resource's other elements.
#[derive(Clone, Default, Debug)]
pub struct Designation {
    value: Option<Text>,
    language: Option<Text>,
    use_: Option<Arc<Coding>>,
    status: Option<Text>,
    /// CPT: the kind of name (`_cptKind`)
    cpt_kind: Option<Text>,
    extra: Extra,
    order: Order,
}
const D_VALUE: u8 = 1;
const D_LANGUAGE: u8 = 2;
const D_USE: u8 = 3;
const D_STATUS: u8 = 4;
const D_CPT_KIND: u8 = 5;
impl Designation {
    /// A designation of this text (its first member).
    pub fn new(value: impl Into<Text>) -> Self {
        let mut d = Self::default();
        d.set_value(value);
        d
    }
    pub fn empty() -> Self {
        Self::default()
    }
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }
    pub fn value_text(&self) -> Option<&Text> {
        self.value.as_ref()
    }
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }
    pub fn language_text(&self) -> Option<&Text> {
        self.language.as_ref()
    }
    pub fn use_(&self) -> Option<&Coding> {
        self.use_.as_deref()
    }
    pub fn use_shared(&self) -> Option<&Arc<Coding>> {
        self.use_.as_ref()
    }
    /// The code of its use.
    pub fn use_code(&self) -> Option<&str> {
        self.use_.as_ref().and_then(|u| u.code())
    }
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }
    pub fn cpt_kind(&self) -> Option<&str> {
        self.cpt_kind.as_deref()
    }
    /// Another member, by its JSON key (`extension`, `_value`, ...).
    pub fn extra(&self, key: &str) -> Option<&Value> {
        extra_get(&self.extra, key)
    }
    /// Whether this designation carries any untyped extra members (`extension`, `additionalUse`, ...).
    pub fn has_extra(&self) -> bool {
        !self.extra.is_empty()
    }
    pub fn set_value(&mut self, t: impl Into<Text>) {
        self.value = Some(t.into());
        self.order.set(D_VALUE);
    }
    pub fn set_language(&mut self, t: impl Into<Text>) {
        self.language = Some(t.into());
        self.order.set(D_LANGUAGE);
    }
    pub fn set_use(&mut self, u: Arc<Coding>) {
        self.use_ = Some(u);
        self.order.set(D_USE);
    }
    pub fn set_status(&mut self, t: impl Into<Text>) {
        self.status = Some(t.into());
        self.order.set(D_STATUS);
    }
    pub fn set_cpt_kind(&mut self, t: impl Into<Text>) {
        self.cpt_kind = Some(t.into());
        self.order.set(D_CPT_KIND);
    }
    pub fn with_language(mut self, t: impl Into<Text>) -> Self {
        self.set_language(t);
        self
    }
    pub fn with_use(mut self, u: Arc<Coding>) -> Self {
        self.set_use(u);
        self
    }
    /// Whether it has no use (none, or null).
    pub fn no_use(&self) -> bool {
        self.use_.is_none() && self.extra("use").is_none_or(Value::is_null)
    }
    /// Whether it has no language (none, or null).
    pub fn no_language(&self) -> bool {
        self.language.is_none() && self.extra("language").is_none_or(Value::is_null)
    }
    /// A member by its JSON key, as JSON would give it (a typed member, else another).
    pub fn member(&self, key: &str) -> Option<std::borrow::Cow<'_, Value>> {
        use std::borrow::Cow;
        let text = |t: &Option<Text>| t.as_ref().map(|t| Cow::Owned(Value::from(t)));
        match key {
            "value" => text(&self.value),
            "language" => text(&self.language),
            "status" => text(&self.status),
            "_cptKind" => text(&self.cpt_kind),
            "use" => self.use_.as_ref().map(|u| Cow::Owned(u.to_value())),
            _ => None,
        }
        .or_else(|| self.extra(key).map(Cow::Borrowed))
    }
    pub fn remove_use(&mut self) {
        if self.use_.take().is_some() {
            self.order.swap_remove(D_USE, &mut self.extra);
        }
    }
    pub fn remove_cpt_kind(&mut self) {
        if self.cpt_kind.take().is_some() {
            self.order.swap_remove(D_CPT_KIND, &mut self.extra);
        }
    }
    pub fn from_value(v: &Value) -> Self {
        let mut d = Self::default();
        for (k, v) in v.as_object().into_iter().flatten() {
            let typed = match k.as_str() {
                "value" => text(v).map(|t| d.set_value(t)),
                "language" => text(v).map(|t| d.set_language(t)),
                "status" => text(v).map(|t| d.set_status(t)),
                "_cptKind" => text(v).map(|t| d.set_cpt_kind(t)),
                "use" if v.is_object() => {
                    d.set_use(Arc::new(Coding::from_value(v)));
                    Some(())
                }
                _ => None,
            };
            if typed.is_none() {
                d.extra.push((k.clone(), v.clone()));
                d.order.set(EXTRA);
            }
        }
        d
    }
    pub fn to_value(&self) -> Value {
        write_ordered(self.order, &self.extra, |slot| {
            Some(match slot {
                D_VALUE => ("value", self.value.as_ref()?.into()),
                D_LANGUAGE => ("language", self.language.as_ref()?.into()),
                D_USE => ("use", self.use_.as_ref()?.to_value()),
                D_STATUS => ("status", self.status.as_ref()?.into()),
                D_CPT_KIND => ("_cptKind", self.cpt_kind.as_ref()?.into()),
                _ => return None,
            })
        })
    }
}
impl serde::Serialize for Designation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        let mut extras = self.extra.iter();
        for slot in self.order.slots() {
            if slot == EXTRA {
                if let Some((k, v)) = extras.next() {
                    map.serialize_entry(k, v)?;
                }
            } else {
                match slot {
                    D_VALUE => {
                        if let Some(t) = &self.value {
                            map.serialize_entry("value", t)?;
                        }
                    }
                    D_LANGUAGE => {
                        if let Some(t) = &self.language {
                            map.serialize_entry("language", t)?;
                        }
                    }
                    D_USE => {
                        if let Some(u) = &self.use_ {
                            map.serialize_entry("use", u.as_ref())?;
                        }
                    }
                    D_STATUS => {
                        if let Some(t) = &self.status {
                            map.serialize_entry("status", t)?;
                        }
                    }
                    D_CPT_KIND => {
                        if let Some(t) = &self.cpt_kind {
                            map.serialize_entry("_cptKind", t)?;
                        }
                    }
                    _ => {}
                }
            }
        }
        for (k, v) in extras {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}
impl PartialEq for Designation {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
            && self.language == other.language
            && match (&self.use_, &other.use_) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                (None, None) => true,
                _ => false,
            }
            && self.status == other.status
            && self.cpt_kind == other.cpt_kind
            && same_extra(&self.extra, &other.extra)
    }
}

/// The extensions of a fact, a designation, or of anything else as JSON.
pub trait Extensions {
    fn extensions(&self) -> &[Value];
}
impl Extensions for Value {
    fn extensions(&self) -> &[Value] {
        crate::list(self, "extension")
    }
}
impl Extensions for Designation {
    fn extensions(&self) -> &[Value] {
        self.extra("extension")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}
impl Extensions for Fact {
    fn extensions(&self) -> &[Value] {
        self.extensions.as_deref().unwrap_or_default()
    }
}

/// What the rules that choose among designations read of one, typed or as JSON (a value
/// set's include designations are JSON).
pub trait DesignationView: Extensions {
    fn language(&self) -> Option<&str>;
    fn value(&self) -> Option<&str>;
    fn use_system(&self) -> Option<&str>;
    fn use_code(&self) -> Option<&str>;
    /// Whether it has no use (none, or null).
    fn no_use(&self) -> bool;
    /// Whether it has no language (none, or null).
    fn no_language(&self) -> bool;
}
impl DesignationView for Value {
    fn language(&self) -> Option<&str> {
        self["language"].as_str()
    }
    fn value(&self) -> Option<&str> {
        self["value"].as_str()
    }
    fn use_system(&self) -> Option<&str> {
        self["use"]["system"].as_str()
    }
    fn use_code(&self) -> Option<&str> {
        self["use"]["code"].as_str()
    }
    fn no_use(&self) -> bool {
        self["use"].is_null()
    }
    fn no_language(&self) -> bool {
        self["language"].is_null()
    }
}
impl DesignationView for Designation {
    fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }
    fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }
    fn use_system(&self) -> Option<&str> {
        self.use_.as_ref().and_then(|u| u.system())
    }
    fn use_code(&self) -> Option<&str> {
        self.use_.as_ref().and_then(|u| u.code())
    }
    fn no_use(&self) -> bool {
        Designation::no_use(self)
    }
    fn no_language(&self) -> bool {
        Designation::no_language(self)
    }
}

/// A property's value: its type (the `value[x]` key) and the value.
#[derive(Clone, Debug, PartialEq)]
pub enum PropValue {
    Code(Text),
    String(Text),
    Coding(Arc<Coding>),
    Boolean(bool),
    Integer(i64),
    Decimal(Number),
    DateTime(Text),
    Date(Text),
    /// any other type: its key (`valueQuantity`) and value
    Other(Box<(String, Value)>),
}
impl PropValue {
    /// The `value[x]` key.
    pub fn key(&self) -> &str {
        match self {
            Self::Code(_) => "valueCode",
            Self::String(_) => "valueString",
            Self::Coding(_) => "valueCoding",
            Self::Boolean(_) => "valueBoolean",
            Self::Integer(_) => "valueInteger",
            Self::Decimal(_) => "valueDecimal",
            Self::DateTime(_) => "valueDateTime",
            Self::Date(_) => "valueDate",
            Self::Other(o) => &o.0,
        }
    }
    /// The text of a code, string, dateTime or date (what `Value::as_str` gives).
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Code(t) | Self::String(t) | Self::DateTime(t) | Self::Date(t) => Some(t),
            Self::Other(o) => o.1.as_str(),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(b) => Some(*b),
            Self::Other(o) => o.1.as_bool(),
            _ => None,
        }
    }
    pub fn coding(&self) -> Option<&Coding> {
        match self {
            Self::Coding(c) => Some(c),
            _ => None,
        }
    }
    pub fn to_value(&self) -> Value {
        match self {
            Self::Code(t) | Self::String(t) | Self::DateTime(t) | Self::Date(t) => t.into(),
            Self::Coding(c) => c.to_value(),
            Self::Boolean(b) => Value::Bool(*b),
            Self::Integer(n) => Value::from(*n),
            Self::Decimal(n) => Value::Number(n.clone()),
            Self::Other(o) => o.1.clone(),
        }
    }
    /// The value of `key` (a `value[x]` key) as JSON gives it; None for a key that is not a
    /// value's.
    pub fn from_value(key: &str, v: &Value) -> Option<Self> {
        if !key.starts_with("value") {
            return None;
        }
        Some(match (key, v) {
            ("valueCode", Value::String(s)) => Self::Code(Text::copy(s)),
            ("valueString", Value::String(s)) => Self::String(Text::copy(s)),
            ("valueDateTime", Value::String(s)) => Self::DateTime(Text::copy(s)),
            ("valueDate", Value::String(s)) => Self::Date(Text::copy(s)),
            ("valueCoding", Value::Object(_)) => Self::Coding(Arc::new(Coding::from_value(v))),
            ("valueBoolean", Value::Bool(b)) => Self::Boolean(*b),
            ("valueInteger", Value::Number(n)) if n.is_i64() => {
                Self::Integer(n.as_i64().expect("i64"))
            }
            ("valueDecimal", Value::Number(n)) => {
                // Match JS JSON.stringify(Number): whole-number finite floats serialize without `.0`.
                let norm = n
                    .as_f64()
                    .filter(|f| {
                        f.is_finite() && f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0
                    })
                    .map(|f| serde_json::Number::from(f as i64))
                    .unwrap_or_else(|| n.clone());
                Self::Decimal(norm)
            }
            _ => Self::Other(Box::new((key.to_owned(), v.clone()))),
        })
    }
    /// Whether this value type is emitted on expansion `contains.property` (`release::property_value`).
    pub fn is_expansion_value(&self) -> bool {
        matches!(
            self,
            Self::Code(_)
                | Self::Coding(_)
                | Self::String(_)
                | Self::Integer(_)
                | Self::Boolean(_)
                | Self::DateTime(_)
                // (a source's valueDate is carried as FHIRsmith carries it)
                | Self::Date(_)
                | Self::Decimal(_)
        )
    }
}
impl serde::Serialize for PropValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Code(t) | Self::String(t) | Self::DateTime(t) | Self::Date(t) => {
                t.serialize(serializer)
            }
            Self::Coding(c) => c.as_ref().serialize(serializer),
            Self::Boolean(b) => serializer.serialize_bool(*b),
            Self::Integer(n) => serializer.serialize_i64(*n),
            Self::Decimal(n) => n.serialize(serializer),
            Self::Other(o) => o.1.serialize(serializer),
        }
    }
}

/// A part a property lists (`$lookup` `property.part`): a name and a value, or any other
/// part as JSON.
#[derive(Clone, Debug)]
pub enum Part {
    Value(Text, PropValue),
    Json(Value),
}
impl Part {
    pub fn new(name: impl Into<Text>, value: PropValue) -> Self {
        Self::Value(name.into(), value)
    }
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Value(name, _) => Some(name),
            Self::Json(v) => v.get("name").and_then(Value::as_str),
        }
    }
    /// Whether it is marked as post-coordination metadata (`_metadata`).
    pub fn metadata(&self) -> bool {
        matches!(self, Self::Json(v) if v["_metadata"] == true)
    }
    pub fn from_value(v: &Value) -> Self {
        if let Some(members) = v.as_object()
            && members.len() == 2
            && let Some((name_key, name)) = members.iter().next()
            && name_key == "name"
            && let Some(name) = name.as_str()
            && let Some((key, value)) = members.iter().nth(1)
            && let Some(value) = PropValue::from_value(key, value)
            && !matches!(value, PropValue::Other(_))
        {
            return Self::Value(Text::copy(name), value);
        }
        Self::Json(v.clone())
    }
    pub fn to_value(&self) -> Value {
        match self {
            Self::Value(name, value) => {
                let mut part = Map::with_capacity(2);
                part.insert("name".to_owned(), name.into());
                part.insert(value.key().to_owned(), value.to_value());
                Value::Object(part)
            }
            Self::Json(v) => v.clone(),
        }
    }
}
impl PartialEq for Part {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Value(a, x), Self::Value(b, y)) => a == b && x == y,
            _ => self.to_value() == other.to_value(),
        }
    }
}

/// A property of a concept: its code and value, the parts `$lookup` lists with it, and the
/// marks that say how the operations list it.
#[derive(Clone, Default, Debug)]
pub struct Property {
    code: Option<Text>,
    value: Option<PropValue>,
    parts: Option<Vec<Part>>,
    /// listed by `$lookup` only when a property parameter names it (`_namedOnly`)
    named_only: bool,
    /// a code system resource's nesting, not a property of its own (`_hierarchy`)
    hierarchy: bool,
    /// derived from the hierarchy (`_derived`)
    derived: bool,
    /// a `child` of the concept's own that the hierarchy repeats (`_shadow`)
    shadow: bool,
    /// read by filters only (`_filterOnly`)
    filter_only: bool,
    /// post-coordination metadata (`_metadata`)
    metadata: bool,
    /// the uri of the supplement that declares it, for an expansion (`_expansionUri`)
    expansion_uri: Option<Text>,
    /// a SNOMED CT expression's refinement, not its focus concept's (`_refinement`)
    refinement: bool,
    /// supplied by a CodeSystem supplement, not the base CodeSystem concept
    from_supplement: bool,
    extra: Extra,
    order: Order,
}
const P_CODE: u8 = 1;
const P_VALUE: u8 = 2;
const P_PARTS: u8 = 3;
const P_NAMED_ONLY: u8 = 4;
const P_HIERARCHY: u8 = 5;
const P_DERIVED: u8 = 6;
const P_SHADOW: u8 = 7;
const P_FILTER_ONLY: u8 = 8;
const P_METADATA: u8 = 9;
const P_EXPANSION_URI: u8 = 10;
const P_REFINEMENT: u8 = 11;
impl Property {
    /// A property of this code and value.
    pub fn new(code: impl Into<Text>, value: PropValue) -> Self {
        let mut p = Self::of_code(code);
        p.set_value(value);
        p
    }
    /// A property of this code and no value yet.
    pub fn of_code(code: impl Into<Text>) -> Self {
        let mut p = Self::default();
        p.set_code(code);
        p
    }
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }
    pub fn code_text(&self) -> Option<&Text> {
        self.code.as_ref()
    }
    pub fn value(&self) -> Option<&PropValue> {
        self.value.as_ref()
    }
    /// Whether this property has a plain `(code, value)` shape with no extra members and
    /// `code` ordered before `value`, so expansion wire serialization needs no JSON Value map.
    pub fn simple_expansion(&self) -> Option<(&Text, &PropValue)> {
        if !self.extra.is_empty() {
            return None;
        }
        let (code, value) = (self.code.as_ref()?, self.value.as_ref()?);
        if !value.is_expansion_value() {
            return None;
        }
        let code_pos = self.order.position(P_CODE)?;
        let val_pos = self.order.position(P_VALUE)?;
        (code_pos < val_pos).then_some((code, value))
    }
    /// The value's text (a code, string, dateTime or date).
    pub fn value_str(&self) -> Option<&str> {
        self.value.as_ref().and_then(PropValue::as_str)
    }
    /// The value when it is a code (`valueCode`).
    pub fn value_code(&self) -> Option<&str> {
        match &self.value {
            Some(PropValue::Code(t)) => Some(t),
            _ => None,
        }
    }
    /// The value when it is a string (`valueString`).
    pub fn value_string(&self) -> Option<&str> {
        match &self.value {
            Some(PropValue::String(t)) => Some(t),
            _ => None,
        }
    }
    /// The value when it is a boolean (`valueBoolean`).
    pub fn value_boolean(&self) -> Option<bool> {
        match &self.value {
            Some(PropValue::Boolean(b)) => Some(*b),
            _ => None,
        }
    }
    pub fn value_coding(&self) -> Option<&Coding> {
        self.value.as_ref().and_then(PropValue::coding)
    }
    pub fn parts(&self) -> &[Part] {
        self.parts.as_deref().unwrap_or_default()
    }
    pub fn named_only(&self) -> bool {
        self.named_only
    }
    pub fn hierarchy(&self) -> bool {
        self.hierarchy
    }
    pub fn derived(&self) -> bool {
        self.derived
    }
    pub fn shadow(&self) -> bool {
        self.shadow
    }
    pub fn filter_only(&self) -> bool {
        self.filter_only
    }
    pub fn metadata(&self) -> bool {
        self.metadata
    }
    pub fn from_supplement(&self) -> bool {
        self.from_supplement
    }
    pub fn set_from_supplement(&mut self, from_supplement: bool) {
        self.from_supplement = from_supplement;
    }
    pub fn expansion_uri(&self) -> Option<&str> {
        self.expansion_uri.as_deref()
    }
    pub fn refinement(&self) -> bool {
        self.refinement
    }
    /// Another member, by its JSON key (`extension`, `subProperty`, `_valueCode`, ...).
    pub fn extra(&self, key: &str) -> Option<&Value> {
        extra_get(&self.extra, key)
    }
    pub fn set_code(&mut self, code: impl Into<Text>) {
        self.code = Some(code.into());
        self.order.set(P_CODE);
    }
    pub fn set_value(&mut self, value: PropValue) {
        self.value = Some(value);
        self.order.set(P_VALUE);
    }
    pub fn set_parts(&mut self, parts: Vec<Part>) {
        self.parts = Some(parts);
        self.order.set(P_PARTS);
    }
    pub fn with_parts(mut self, parts: Vec<Part>) -> Self {
        self.set_parts(parts);
        self
    }
    pub fn set_named_only(&mut self) {
        self.named_only = true;
        self.order.set(P_NAMED_ONLY);
    }
    pub fn named(mut self) -> Self {
        self.set_named_only();
        self
    }
    pub fn set_hierarchy(&mut self) {
        self.hierarchy = true;
        self.order.set(P_HIERARCHY);
    }
    pub fn in_hierarchy(mut self) -> Self {
        self.set_hierarchy();
        self
    }
    pub fn set_derived(&mut self) {
        self.derived = true;
        self.order.set(P_DERIVED);
    }
    pub fn set_shadow(&mut self) {
        self.shadow = true;
        self.order.set(P_SHADOW);
    }
    pub fn set_filter_only(&mut self) {
        self.filter_only = true;
        self.order.set(P_FILTER_ONLY);
    }
    pub fn set_metadata(&mut self) {
        self.metadata = true;
        self.order.set(P_METADATA);
    }
    pub fn set_expansion_uri(&mut self, uri: impl Into<Text>) {
        self.expansion_uri = Some(uri.into());
        self.order.set(P_EXPANSION_URI);
    }
    pub fn from_value(v: &Value) -> Self {
        let mut p = Self::default();
        for (k, v) in v.as_object().into_iter().flatten() {
            let flag = |p: &mut Self, slot: u8| -> Option<()> {
                (*v == true).then(|| {
                    match slot {
                        P_NAMED_ONLY => p.named_only = true,
                        P_HIERARCHY => p.hierarchy = true,
                        P_DERIVED => p.derived = true,
                        P_SHADOW => p.shadow = true,
                        P_FILTER_ONLY => p.filter_only = true,
                        P_REFINEMENT => p.refinement = true,
                        _ => p.metadata = true,
                    }
                    p.order.set(slot);
                })
            };
            let typed = match k.as_str() {
                "code" => text(v).map(|t| p.set_code(t)),
                "_parts" => v
                    .as_array()
                    .map(|parts| p.set_parts(parts.iter().map(Part::from_value).collect())),
                "_namedOnly" => flag(&mut p, P_NAMED_ONLY),
                "_hierarchy" => flag(&mut p, P_HIERARCHY),
                "_derived" => flag(&mut p, P_DERIVED),
                "_shadow" => flag(&mut p, P_SHADOW),
                "_filterOnly" => flag(&mut p, P_FILTER_ONLY),
                "_metadata" => flag(&mut p, P_METADATA),
                "_refinement" => flag(&mut p, P_REFINEMENT),
                "_expansionUri" => text(v).map(|t| p.set_expansion_uri(t)),
                key if p.value.is_none() => {
                    PropValue::from_value(key, v).map(|value| p.set_value(value))
                }
                _ => None,
            };
            if typed.is_none() {
                p.extra.push((k.clone(), v.clone()));
                p.order.set(EXTRA);
            }
        }
        p
    }
    pub fn to_value(&self) -> Value {
        write_ordered(self.order, &self.extra, |slot| {
            Some(match slot {
                P_CODE => ("code", self.code.as_ref()?.into()),
                P_VALUE => {
                    let value = self.value.as_ref()?;
                    (value.key(), value.to_value())
                }
                P_PARTS => (
                    "_parts",
                    Value::Array(self.parts().iter().map(Part::to_value).collect()),
                ),
                P_NAMED_ONLY => ("_namedOnly", Value::Bool(self.named_only)),
                P_HIERARCHY => ("_hierarchy", Value::Bool(self.hierarchy)),
                P_DERIVED => ("_derived", Value::Bool(self.derived)),
                P_SHADOW => ("_shadow", Value::Bool(self.shadow)),
                P_FILTER_ONLY => ("_filterOnly", Value::Bool(self.filter_only)),
                P_METADATA => ("_metadata", Value::Bool(self.metadata)),
                P_EXPANSION_URI => ("_expansionUri", self.expansion_uri.as_ref()?.into()),
                P_REFINEMENT => ("_refinement", Value::Bool(self.refinement)),
                _ => return None,
            })
        })
    }
}
impl PartialEq for Property {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
            && self.value == other.value
            && self.parts == other.parts
            && self.named_only == other.named_only
            && self.hierarchy == other.hierarchy
            && self.derived == other.derived
            && self.shadow == other.shadow
            && self.filter_only == other.filter_only
            && self.metadata == other.metadata
            && self.refinement == other.refinement
            && self.expansion_uri == other.expansion_uri
            && same_extra(&self.extra, &other.extra)
    }
}

/// What a code system says of one concept, with the marks the providers and the view leave
/// for the operations.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Fact {
    pub code: Option<Text>,
    pub display: Option<Text>,
    pub definition: Option<Text>,
    pub inactive: Option<bool>,
    pub abstract_: Option<bool>,
    /// None where the provider gives no list (not the same as none: a property step adds to
    /// a list only where there is one)
    pub designations: Option<Vec<Designation>>,
    pub properties: Option<Vec<Property>>,
    /// a code system resource's concept's extensions
    pub extensions: Option<Vec<Value>>,
    /// the name `$lookup` gives the code system (`_lookupName`)
    pub lookup_name: Option<Text>,
    /// the display `$lookup` and validation report where it is not the display (`_lookupDisplay`)
    pub lookup_display: Option<Text>,
    /// the display before a display language chose another (`_baseDisplay`)
    pub base_display: Option<Text>,
    /// the designation a display language chose as the display (`_localizedDesignation`)
    pub localized_designation: Option<Designation>,
    /// SNOMED CT: each English dialect's preferred term, by lowercase tag (`_dialectDisplay`)
    pub dialect_display: Option<Vec<(Text, Text)>>,
    /// the designations an expansion lists, where not `designations` (`_expansionDesignation`)
    pub expansion_designations: Option<Vec<Designation>>,
    /// how many of `designations` are the provider's own (`_nativeDesignationCount`)
    pub native_designation_count: Option<usize>,
    /// each designation a supplement added and the supplement (`_designationSources`)
    pub designation_sources: Vec<(Designation, Text)>,
    /// the display and designations in no language of the supplements with none
    /// (`_neutralDesignations`)
    pub neutral_designations: Option<Vec<Designation>>,
    /// the supplements that change what is said of it (`_usedSupplements`)
    pub used_supplements: Vec<Text>,
    /// a code an extension-codes supplement can give a display: `placeholder`, then
    /// `global` or `referenced` once one has (`_extensionDisplay`)
    pub extension_display: Option<Text>,
    /// a code system resource's language; Some(None) for one with none (`_baseLanguage`)
    pub base_language: Option<Option<Text>>,
    /// a code system resource's status of the concept; Some(None): none (`_status`)
    pub status: Option<Option<Text>>,
    /// a code system resource's concept is deprecated (`_deprecated`)
    pub deprecated: Option<bool>,
    /// whether a row's designations have one that is a preferred display
    /// (`_explicitPreference`)
    pub explicit_preference: Option<bool>,
    /// RxNorm: the status of an inactive expansion row (`_unreportedStatus`)
    pub unreported_status: Option<Text>,
    /// CPT: the designations of a modified code's focus (`_cptFocusDesignations`)
    pub cpt_focus_designations: Option<Vec<Designation>>,
    /// an expression: whether it was written in its normal form (`_inputNormal`)
    pub input_normal: Option<bool>,
    /// a SNOMED CT expression kept as an expression: `properties` are what `$lookup` reports
    /// of it (its focus concept's and its refinements); an expansion lists none
    /// (`_lookupOnlyProperties`; sqlite-v2 snomed.js _nativeAnswer `properties`)
    pub lookup_only_properties: Option<bool>,
    /// a post-coordinated code: whether it is reported as written (`_reportAlias`)
    pub report_alias: Option<bool>,
    /// issues a validation of it reports (`_issues`)
    pub issues: Option<Vec<Value>>,
    /// the code resolves but says something not true: id and text (`_codeError`)
    pub code_error: Option<Value>,
    /// a code system resource's concept's other elements, in order
    pub other: Vec<(String, Value)>,
}

fn designations_of(v: &Value) -> Option<Vec<Designation>> {
    v.as_array()
        .map(|ds| ds.iter().map(Designation::from_value).collect())
}
fn designations_value(ds: &[Designation]) -> Value {
    Value::Array(ds.iter().map(Designation::to_value).collect())
}

impl Fact {
    /// A fact of this code.
    pub fn of_code(code: impl Into<Text>) -> Self {
        Self {
            code: Some(code.into()),
            ..Self::default()
        }
    }
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }
    pub fn display(&self) -> Option<&str> {
        self.display.as_deref()
    }
    pub fn definition(&self) -> Option<&str> {
        self.definition.as_deref()
    }
    /// Whether it says the concept is inactive.
    pub fn is_inactive(&self) -> bool {
        self.inactive == Some(true)
    }
    pub fn designations(&self) -> &[Designation] {
        self.designations.as_deref().unwrap_or_default()
    }
    pub fn properties(&self) -> &[Property] {
        self.properties.as_deref().unwrap_or_default()
    }
    /// The list of designations, made where there is none.
    pub fn designations_mut(&mut self) -> &mut Vec<Designation> {
        self.designations.get_or_insert_with(Vec::new)
    }
    /// The list of properties, made where there is none.
    pub fn properties_mut(&mut self) -> &mut Vec<Property> {
        self.properties.get_or_insert_with(Vec::new)
    }
    /// The first property of this code.
    pub fn property(&self, code: &str) -> Option<&Property> {
        self.properties().iter().find(|p| p.code() == Some(code))
    }
    /// Whether it cannot be chosen: `abstract`, else a base `notSelectable` property that is
    /// true (as `abstract_code` reads a concept as JSON; supplement properties never override
    /// `isAbstract`, matching FHIRsmith `cs-cs.js` / `expand.js`).
    pub fn is_abstract(&self) -> bool {
        self.abstract_.unwrap_or_else(|| {
            self.properties().iter().any(|p| {
                !p.from_supplement()
                    && p.code() == Some("notSelectable")
                    && p.value_boolean() == Some(true)
            })
        })
    }
    pub fn base_language(&self) -> Option<&str> {
        self.base_language.as_ref().and_then(|l| l.as_deref())
    }
    /// A member a fact has no field for, by its JSON key.
    pub fn other(&self, key: &str) -> Option<&Value> {
        extra_get(&self.other, key)
    }
    /// The fact a JSON object gives: a code system resource's concept, a registry's
    /// answer, with the marks under their JSON names.
    pub fn from_value(v: &Value) -> Self {
        Self::from_members(v.as_object().into_iter().flatten())
    }
    /// `from_value` of an object's members.
    pub fn from_members<'a>(members: impl Iterator<Item = (&'a String, &'a Value)>) -> Self {
        let mut f = Self::default();
        for (k, v) in members {
            let typed = match k.as_str() {
                "code" => text(v).map(|t| f.code = Some(t)),
                "display" => text(v).map(|t| f.display = Some(t)),
                "definition" => text(v).map(|t| f.definition = Some(t)),
                "inactive" => v.as_bool().map(|b| f.inactive = Some(b)),
                "abstract" => v.as_bool().map(|b| f.abstract_ = Some(b)),
                "designation" => designations_of(v).map(|ds| f.designations = Some(ds)),
                "property" => v
                    .as_array()
                    .map(|ps| f.properties = Some(ps.iter().map(Property::from_value).collect())),
                "extension" => v.as_array().map(|es| f.extensions = Some(es.clone())),
                "_lookupName" => text(v).map(|t| f.lookup_name = Some(t)),
                "_lookupDisplay" => text(v).map(|t| f.lookup_display = Some(t)),
                "_baseDisplay" => text(v).map(|t| f.base_display = Some(t)),
                "_localizedDesignation" if v.is_object() => {
                    f.localized_designation = Some(Designation::from_value(v));
                    Some(())
                }
                "_dialectDisplay" => v.as_object().and_then(|terms| {
                    terms.values().all(Value::is_string).then(|| {
                        f.dialect_display = Some(
                            terms
                                .iter()
                                .map(|(k, t)| (Text::copy(k), text(t).expect("a string")))
                                .collect(),
                        )
                    })
                }),
                "_expansionDesignation" => {
                    designations_of(v).map(|ds| f.expansion_designations = Some(ds))
                }
                "_nativeDesignationCount" => v
                    .as_u64()
                    .map(|n| f.native_designation_count = Some(n as usize)),
                "_designationSources" => v.as_array().and_then(|sources| {
                    sources
                        .iter()
                        .all(|s| s["designation"].is_object() && s["source"].is_string())
                        .then(|| {
                            f.designation_sources = sources
                                .iter()
                                .map(|s| {
                                    (
                                        Designation::from_value(&s["designation"]),
                                        text(&s["source"]).expect("a string"),
                                    )
                                })
                                .collect()
                        })
                }),
                "_neutralDesignations" => {
                    designations_of(v).map(|ds| f.neutral_designations = Some(ds))
                }
                "_usedSupplements" => v.as_array().and_then(|used| {
                    used.iter()
                        .all(Value::is_string)
                        .then(|| f.used_supplements = used.iter().filter_map(text).collect())
                }),
                "_extensionDisplay" => text(v).map(|t| f.extension_display = Some(t)),
                "_baseLanguage" => match v {
                    Value::Null => {
                        f.base_language = Some(None);
                        Some(())
                    }
                    v => text(v).map(|t| f.base_language = Some(Some(t))),
                },
                "_status" => match v {
                    Value::Null => {
                        f.status = Some(None);
                        Some(())
                    }
                    v => text(v).map(|t| f.status = Some(Some(t))),
                },
                "_deprecated" => v.as_bool().map(|b| f.deprecated = Some(b)),
                "_explicitPreference" => v.as_bool().map(|b| f.explicit_preference = Some(b)),
                "_unreportedStatus" => text(v).map(|t| f.unreported_status = Some(t)),
                "_cptFocusDesignations" => {
                    designations_of(v).map(|ds| f.cpt_focus_designations = Some(ds))
                }
                "_inputNormal" => v.as_bool().map(|b| f.input_normal = Some(b)),
                "_lookupOnlyProperties" => v.as_bool().map(|b| f.lookup_only_properties = Some(b)),
                "_reportAlias" => v.as_bool().map(|b| f.report_alias = Some(b)),
                "_issues" => v.as_array().map(|issues| f.issues = Some(issues.clone())),
                "_codeError" => {
                    f.code_error = Some(v.clone());
                    Some(())
                }
                _ => None,
            };
            if typed.is_none() {
                f.other.push((k.clone(), v.clone()));
            }
        }
        f
    }
    /// The fact as a JSON object, the marks under their JSON names.
    pub fn to_value(&self) -> Value {
        let mut out = Map::new();
        let mut put = |k: &str, v: Value| {
            out.insert(k.to_owned(), v);
        };
        if let Some(t) = &self.code {
            put("code", t.into());
        }
        if let Some(t) = &self.display {
            put("display", t.into());
        }
        if let Some(t) = &self.definition {
            put("definition", t.into());
        }
        if let Some(b) = self.inactive {
            put("inactive", b.into());
        }
        if let Some(b) = self.abstract_ {
            put("abstract", b.into());
        }
        if let Some(ds) = &self.designations {
            put("designation", designations_value(ds));
        }
        if let Some(ps) = &self.properties {
            put(
                "property",
                Value::Array(ps.iter().map(Property::to_value).collect()),
            );
        }
        if let Some(es) = &self.extensions {
            put("extension", Value::Array(es.clone()));
        }
        for (k, v) in &self.other {
            put(k, v.clone());
        }
        if let Some(t) = &self.lookup_name {
            put("_lookupName", t.into());
        }
        if let Some(t) = &self.lookup_display {
            put("_lookupDisplay", t.into());
        }
        if let Some(t) = &self.base_display {
            put("_baseDisplay", t.into());
        }
        if let Some(d) = &self.localized_designation {
            put("_localizedDesignation", d.to_value());
        }
        if let Some(terms) = &self.dialect_display {
            put(
                "_dialectDisplay",
                Value::Object(
                    terms
                        .iter()
                        .map(|(k, t)| (k.to_string(), t.into()))
                        .collect(),
                ),
            );
        }
        if let Some(ds) = &self.expansion_designations {
            put("_expansionDesignation", designations_value(ds));
        }
        if let Some(n) = self.native_designation_count {
            put("_nativeDesignationCount", n.into());
        }
        if !self.designation_sources.is_empty() {
            put(
                "_designationSources",
                Value::Array(
                    self.designation_sources
                        .iter()
                        .map(|(d, s)| {
                            crate::object([("designation", d.to_value()), ("source", s.into())])
                        })
                        .collect(),
                ),
            );
        }
        if let Some(ds) = &self.neutral_designations {
            put("_neutralDesignations", designations_value(ds));
        }
        if !self.used_supplements.is_empty() {
            put(
                "_usedSupplements",
                Value::Array(self.used_supplements.iter().map(Value::from).collect()),
            );
        }
        if let Some(t) = &self.extension_display {
            put("_extensionDisplay", t.into());
        }
        if let Some(l) = &self.base_language {
            put("_baseLanguage", l.as_ref().map_or(Value::Null, Value::from));
        }
        if let Some(s) = &self.status {
            put("_status", s.as_ref().map_or(Value::Null, Value::from));
        }
        if let Some(b) = self.deprecated {
            put("_deprecated", b.into());
        }
        if let Some(b) = self.explicit_preference {
            put("_explicitPreference", b.into());
        }
        if let Some(t) = &self.unreported_status {
            put("_unreportedStatus", t.into());
        }
        if let Some(ds) = &self.cpt_focus_designations {
            put("_cptFocusDesignations", designations_value(ds));
        }
        if let Some(b) = self.input_normal {
            put("_inputNormal", b.into());
        }
        if let Some(b) = self.lookup_only_properties {
            put("_lookupOnlyProperties", b.into());
        }
        if let Some(b) = self.report_alias {
            put("_reportAlias", b.into());
        }
        if let Some(issues) = &self.issues {
            put("_issues", Value::Array(issues.clone()));
        }
        if let Some(e) = &self.code_error {
            put("_codeError", e.clone());
        }
        Value::Object(out)
    }
}

/// Which designations a fact read needs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DesignationMask<'a> {
    /// No designation lists or dialect displays needed. (SNOMED CT still reads FSN texts if
    /// `semanticTag` is requested, and LOINC still reads `RELATEDNAMES2` if requested.)
    None,
    /// SNOMED CT dialect displays only (for English display languages), no designation lists.
    DialectsOnly,
    /// SNOMED CT significant designations (FSN + preferred synonyms + dialects).
    Significant { dialects: bool },
    /// Expansion designations narrowed by `designation` selectors (when `displayLanguage` is
    /// empty and no supplement layer's display language matches the selectors). Only LOINC
    /// narrows its read; other editions read them all (`Edition::read_facts_masked`).
    Selected(&'a [&'a str]),
    /// All designations.
    All,
}

/// Which properties a fact read needs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PropertyMask<'a> {
    /// No properties at all (validation names-only reads).
    None,
    /// Only the edition's structural expansion properties: `status`, LOINC `STATUS`,
    /// `notSelectable`, `config.expansion_properties`, and `parent` when `need_parent` is true.
    ExpansionBase { need_parent: bool },
    /// Only the named property codes, plus the structural expansion properties above.
    Named {
        codes: &'a [String],
        need_parent: bool,
    },
    /// Every property (`*`, URI selectors, `$lookup`, validation).
    All {
        /// Whether links are included (`false` for RxNorm unnamed `$lookup`).
        links: bool,
        /// Whether ICD-11 postcoordination metadata axes & issues are computed (`false` for
        /// `$expand`, which never emits metadata-only properties or validation issues).
        postcoordination: bool,
    },
}

/// Projection pushed from `$expand` / `View` down into `Edition::read_facts_masked` so SQLite
/// and the fact builder materialize only what the operation reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FactMask<'a> {
    /// Whether `definition` is needed from the `concept` row.
    pub definition: bool,
    pub designations: DesignationMask<'a>,
    pub properties: PropertyMask<'a>,
    /// Whether property `_parts` (`description`, `code-display`, `partCode`, `language`) are
    /// needed (`true` for `$lookup`/validation, `false` for `$expand`).
    pub property_parts: bool,
}

/// Batched SNOMED CT normal forms by code: `code -> (normalForm, normalFormTerse)`.
pub(crate) type NormalForms = std::collections::HashMap<String, (Option<String>, Option<String>)>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The JSON text a value is written as (member order included).
    fn written(v: &Value) -> String {
        serde_json::to_string(v).unwrap()
    }

    #[test]
    fn records_give_back_the_json_they_are_made_from() {
        for d in [
            json!({"value":"a","language":"en","use":{"code":"x","system":"s","display":"d"}}),
            json!({"language":"en-US","use":{"system":"s","code":"c","display":"d"},"value":"v"}),
            json!({"extension":[{"url":"u"}],"language":"de","value":"v","_value":{"id":"1"}}),
            json!({"value":"v","language":null,"use":"odd","status":"inactive","_cptKind":"k"}),
            json!({"value":"v","language":"en","status":"inactive","use":{"code":"c"}}),
        ] {
            let typed = Designation::from_value(&d);
            assert_eq!(written(&typed.to_value()), written(&d));
            assert_eq!(typed, Designation::from_value(&typed.to_value()));
        }
        for p in [
            json!({"code":"parent","valueCode":"x","_hierarchy":true}),
            json!({"code":"c","valueCoding":{"system":"s","code":"x"},"_parts":[{"name":"n","valueString":"v"}]}),
            json!({"code":"q","valueQuantity":{"value":1},"extension":[]}),
            json!({"extension":[],"code":"q","valueQuantity":{"value":1},"_namedOnly":true}),
            json!({"code":"d","valueDecimal":1.5,"_parts":[{"name":"n","part":[]}],"_metadata":true}),
            json!({"code":"b","valueBoolean":true,"_namedOnly":false}),
            json!({"code":"x","_parts":[{"name":"description","valueString":null}]}),
        ] {
            let typed = Property::from_value(&p);
            assert_eq!(written(&typed.to_value()), written(&p));
        }
        let fact = json!({"code":"c","display":"d","inactive":false,"property":[],"designation":[{"value":"d"}],
            "_baseLanguage":null,"_status":null,"_dialectDisplay":{"en-gb":"x"},"id":"7"});
        assert_eq!(Fact::from_value(&fact).to_value(), fact);
    }

    #[test]
    fn a_removed_member_gives_its_place_to_the_last() {
        let d = json!({"language":"en","use":{"code":"c"},"x":1,"value":"v","y":2});
        let mut typed = Designation::from_value(&d);
        typed.remove_use();
        let mut map = d.as_object().unwrap().clone();
        map.remove("use");
        let expected = written(&Value::Object(map));
        assert_eq!(written(&typed.to_value()), expected);
        assert_eq!(serde_json::to_string(&typed).unwrap(), expected);
    }

    #[test]
    fn direct_serialization_matches_to_value_bytes() {
        for d in [
            json!({"value":"a","language":"en","use":{"code":"x","system":"s","display":"d"}}),
            json!({"language":"en-US","use":{"system":"s","code":"c","display":"d"},"value":"v"}),
            json!({"extension":[{"url":"u"}],"language":"de","value":"v","_value":{"id":"1"}}),
            json!({"value":"v","language":null,"use":"odd","status":"inactive","_cptKind":"k"}),
            json!({"value":"v","language":"en","status":"inactive","use":{"code":"c"}}),
        ] {
            let typed = Designation::from_value(&d);
            assert_eq!(serde_json::to_string(&typed).unwrap(), written(&d));
        }
        for c in [
            json!({"system":"http://loinc.org","code":"1234-5","display":"Test"}),
            json!({"code":"c","system":"s","version":"1","display":null,"userSelected":true}),
        ] {
            let typed = Coding::from_value(&c);
            assert_eq!(serde_json::to_string(&typed).unwrap(), written(&c));
        }
        for (k, v) in [
            ("valueCode", json!("abc")),
            ("valueString", json!("hello \"world\"")),
            ("valueBoolean", json!(true)),
            ("valueInteger", json!(-42)),
            ("valueDecimal", json!(3.25)),
            ("valueDateTime", json!("2026-01-01")),
            (
                "valueCoding",
                json!({"system":"s","code":"c","display":"d"}),
            ),
        ] {
            let pv = PropValue::from_value(k, &v).unwrap();
            assert_eq!(serde_json::to_string(&pv).unwrap(), written(&pv.to_value()));
            assert!(pv.is_expansion_value());
        }
    }
}
