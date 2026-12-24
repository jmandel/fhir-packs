//! Parameters answers as typed values written straight to JSON text (docs/typed-answers.md).
//!
//! A `Param` writes its members in the order the engine's answers have always had: `name`,
//! the value (`valueX`), its R5 primitive metadata (`_valueX`), `resource`, then `part`.
//! Nothing is a `serde_json::Value` but what the answer passes through as it was given or
//! read (a Coding of a fact, an OperationOutcome, a resource of the request).
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;
use std::borrow::Cow;

/// A parameter's or part's value[x].
#[derive(Clone)]
pub(super) enum Val<'a> {
    Str(Cow<'a, str>),
    Bool(bool),
    /// any other value as it is (a Coding, a number, a value read from a fact)
    Json(Cow<'a, Value>),
}

impl<'a> From<&'a str> for Val<'a> {
    fn from(s: &'a str) -> Self {
        Val::Str(Cow::Borrowed(s))
    }
}
impl From<String> for Val<'_> {
    fn from(s: String) -> Self {
        Val::Str(Cow::Owned(s))
    }
}
impl From<bool> for Val<'_> {
    fn from(b: bool) -> Self {
        Val::Bool(b)
    }
}
impl<'a> From<&'a Value> for Val<'a> {
    fn from(v: &'a Value) -> Self {
        match v {
            Value::String(s) => Val::Str(Cow::Borrowed(s)),
            Value::Bool(b) => Val::Bool(*b),
            v => Val::Json(Cow::Borrowed(v)),
        }
    }
}
impl<'a> From<&'a crate::fact::PropValue> for Val<'a> {
    fn from(v: &'a crate::fact::PropValue) -> Self {
        use crate::fact::PropValue;
        match v {
            PropValue::Code(t)
            | PropValue::String(t)
            | PropValue::DateTime(t)
            | PropValue::Date(t) => Val::Str(Cow::Borrowed(t)),
            PropValue::Boolean(b) => Val::Bool(*b),
            PropValue::Other(other) => Val::from(&other.1),
            v => Val::Json(Cow::Owned(v.to_value())),
        }
    }
}
impl<'a> From<&'a crate::fact::Text> for Val<'a> {
    fn from(t: &'a crate::fact::Text) -> Self {
        Val::Str(Cow::Borrowed(t))
    }
}
impl<'a> From<Cow<'a, Value>> for Val<'a> {
    fn from(v: Cow<'a, Value>) -> Self {
        match v {
            Cow::Borrowed(v) => Val::from(v),
            Cow::Owned(v) => Val::from(v),
        }
    }
}
impl From<Value> for Val<'_> {
    fn from(v: Value) -> Self {
        match v {
            Value::String(s) => Val::Str(Cow::Owned(s)),
            Value::Bool(b) => Val::Bool(b),
            v => Val::Json(Cow::Owned(v)),
        }
    }
}

impl Val<'_> {
    pub(super) fn into_owned(self) -> Val<'static> {
        match self {
            Val::Str(s) => Val::Str(Cow::Owned(s.into_owned())),
            Val::Bool(b) => Val::Bool(b),
            Val::Json(v) => Val::Json(Cow::Owned(v.into_owned())),
        }
    }
    pub(super) fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            Val::Json(v) => v.as_str(),
            Val::Bool(_) => None,
        }
    }
}

impl Serialize for Val<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Val::Str(s) => serializer.serialize_str(s),
            Val::Bool(b) => serializer.serialize_bool(*b),
            Val::Json(v) => v.serialize(serializer),
        }
    }
}

/// A resource a parameter carries.
pub(super) enum Res<'a> {
    Json(Cow<'a, Value>),
    /// an answer already written (`Answer::Text`)
    Text(Box<RawValue>),
}

impl Serialize for Res<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Res::Json(v) => v.serialize(serializer),
            Res::Text(t) => t.serialize(serializer),
        }
    }
}

/// One parameter of a Parameters answer, or one part of a parameter.
pub(super) struct Param<'a> {
    pub(super) name: Cow<'a, str>,
    body: Body<'a>,
}

enum Body<'a> {
    /// `valueX`, then the R5 primitive metadata of the value (`_valueX`, its element)
    Value {
        kind: Cow<'a, str>,
        value: Val<'a>,
        meta: Option<(String, Cow<'a, Value>)>,
    },
    Resource(Res<'a>),
    /// `part`, written even when empty
    Parts(Vec<Param<'a>>),
    /// a part as a fact holds it, without the `_metadata` marks (`fact_part`)
    Fact {
        part: &'a Value,
        metadata: bool,
    },
    /// a whole part, written as it is
    Whole(Value),
}

impl<'a> Param<'a> {
    /// A parameter with a value: `{"name":name, kind:value}`.
    pub(super) fn value(
        name: impl Into<Cow<'a, str>>,
        kind: impl Into<Cow<'a, str>>,
        value: impl Into<Val<'a>>,
    ) -> Self {
        Self {
            name: name.into(),
            body: Body::Value {
                kind: kind.into(),
                value: value.into(),
                meta: None,
            },
        }
    }
    /// A parameter of parts: `{"name":name, "part":[...]}`.
    pub(super) fn parts(name: impl Into<Cow<'a, str>>, part: Vec<Param<'a>>) -> Self {
        Self {
            name: name.into(),
            body: Body::Parts(part),
        }
    }
    /// A parameter that carries a resource: `{"name":name, "resource":...}`.
    pub(super) fn resource(name: impl Into<Cow<'a, str>>, resource: Res<'a>) -> Self {
        Self {
            name: name.into(),
            body: Body::Resource(resource),
        }
    }
    /// A part as a fact holds it (`{"name":..., "valueX":..., "part":[...]}` in its own
    /// order): the parts marked `_metadata` left out unless `metadata`, at any depth, and the
    /// mark itself never written.
    /// A part of a property of a fact (`fact_part` of one held as JSON).
    pub(super) fn of_part(part: &'a crate::fact::Part, metadata: bool) -> Self {
        match part {
            crate::fact::Part::Value(name, value) => {
                Self::value(&**name, value.key(), Val::from(value))
            }
            crate::fact::Part::Json(part) => Self::fact_part(part, metadata),
        }
    }
    pub(super) fn fact_part(part: &'a Value, metadata: bool) -> Self {
        Self {
            name: Cow::Borrowed(part.get("name").and_then(Value::as_str).unwrap_or("")),
            body: Body::Fact { part, metadata },
        }
    }
    /// The value's primitive metadata (`_valueX`), written after the value.
    pub(super) fn with_meta(mut self, element: Cow<'a, Value>) -> Self {
        if let Body::Value { kind, meta, .. } = &mut self.body {
            *meta = Some((format!("_{kind}"), element));
        }
        self
    }
    /// The value's type (`valueCode`) and the value.
    pub(super) fn typed(&self) -> Option<(&str, &Val<'a>)> {
        match &self.body {
            Body::Value { kind, value, .. } => Some((kind, value)),
            _ => None,
        }
    }
    pub(super) fn set_value(&mut self, to: Val<'a>) {
        if let Body::Value { value, .. } = &mut self.body {
            *value = to;
        }
    }
    /// The resource a parameter carries, to change (one already written is not).
    pub(super) fn resource_mut(&mut self) -> Option<&mut Value> {
        match &mut self.body {
            Body::Resource(Res::Json(v)) => Some(v.to_mut()),
            _ => None,
        }
    }
}

impl Param<'_> {
    /// The same parameter, holding nothing borrowed.
    pub(super) fn into_owned(self) -> Param<'static> {
        let body = match self.body {
            Body::Value { kind, value, meta } => Body::Value {
                kind: Cow::Owned(kind.into_owned()),
                value: value.into_owned(),
                meta: meta.map(|(key, element)| (key, Cow::Owned(element.into_owned()))),
            },
            Body::Resource(Res::Json(v)) => Body::Resource(Res::Json(Cow::Owned(v.into_owned()))),
            Body::Resource(Res::Text(t)) => Body::Resource(Res::Text(t)),
            Body::Parts(parts) => Body::Parts(parts.into_iter().map(Param::into_owned).collect()),
            Body::Fact { part, metadata } => Body::Whole(
                serde_json::to_value(FactPart(part, metadata)).expect("JSON is serializable"),
            ),
            Body::Whole(v) => Body::Whole(v),
        };
        Param {
            name: Cow::Owned(self.name.into_owned()),
            body,
        }
    }
}

impl Serialize for Param<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.body {
            Body::Fact { part, metadata } => {
                return FactPart(part, *metadata).serialize(serializer);
            }
            Body::Whole(v) => return v.serialize(serializer),
            _ => {}
        }
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("name", &*self.name)?;
        match &self.body {
            Body::Value { kind, value, meta } => {
                map.serialize_entry(&**kind, value)?;
                if let Some((key, element)) = meta {
                    map.serialize_entry(key, element)?;
                }
            }
            Body::Resource(resource) => map.serialize_entry("resource", resource)?,
            Body::Parts(parts) => map.serialize_entry("part", &Seq(parts))?,
            Body::Fact { .. } | Body::Whole(_) => unreachable!(),
        }
        map.end()
    }
}

/// A fact's part written without its `_metadata` marks, and without the parts that carry one
/// unless `.1` (lookup `post-coordination-metadata`).
struct FactPart<'a>(&'a Value, bool);
impl Serialize for FactPart<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(fields) = self.0.as_object() else {
            return self.0.serialize(serializer);
        };
        // (the mark taken out as `Map::remove` takes it, which under `preserve_order` moves
        // the last member into its place)
        let mut order: Vec<(&String, &Value)> = fields.iter().collect();
        if let Some(at) = order.iter().position(|(k, _)| *k == "_metadata") {
            order.swap_remove(at);
        }
        let mut map = serializer.serialize_map(Some(order.len()))?;
        for (key, value) in order {
            match value.as_array() {
                Some(parts) if key == "part" => {
                    let kept: Vec<FactPart> = parts
                        .iter()
                        .filter(|p| self.1 || p["_metadata"] != true)
                        .map(|p| FactPart(p, self.1))
                        .collect();
                    map.serialize_entry(key, &kept)?
                }
                _ => map.serialize_entry(key, value)?,
            }
        }
        map.end()
    }
}

struct Seq<'s, T>(&'s [T]);
impl<T: Serialize> Serialize for Seq<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for item in self.0 {
            seq.serialize_element(item)?;
        }
        seq.end()
    }
}

/// A Parameters resource: `{"resourceType":"Parameters","parameter":[...]}`, the list left
/// out when empty unless `keep_empty`.
pub(super) struct Params<'a> {
    pub(super) parameter: Vec<Param<'a>>,
    pub(super) keep_empty: bool,
}

impl<'a> Params<'a> {
    pub(super) fn new(parameter: Vec<Param<'a>>) -> Self {
        Self {
            parameter,
            keep_empty: false,
        }
    }
    /// The answer's JSON text.
    pub(super) fn text(&self) -> Box<RawValue> {
        serde_json::value::to_raw_value(self).expect("JSON is serializable")
    }
}

impl Serialize for Params<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("resourceType", "Parameters")?;
        if self.keep_empty || !self.parameter.is_empty() {
            map.serialize_entry("parameter", &Seq(&self.parameter))?;
        }
        map.end()
    }
}

/// An operation's answer: a `Value` tree, or JSON text a typed answer wrote.
pub(crate) enum Answer {
    Value(Value),
    Text(Box<RawValue>),
}

impl Answer {
    pub(crate) fn into_value(self) -> Value {
        match self {
            Answer::Value(v) => v,
            Answer::Text(t) => serde_json::from_str(t.get()).expect("an answer is JSON"),
        }
    }
    /// The answer as a resource of a parameter (a batch's entry).
    pub(super) fn into_res(self) -> Res<'static> {
        match self {
            Answer::Value(v) => Res::Json(Cow::Owned(v)),
            Answer::Text(t) => Res::Text(t),
        }
    }
}

impl From<Value> for Answer {
    fn from(v: Value) -> Self {
        Answer::Value(v)
    }
}

impl Serialize for Answer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Answer::Value(v) => v.serialize(serializer),
            Answer::Text(t) => t.serialize(serializer),
        }
    }
}
