//! Typed expansion wire rows (`WireRow`, `FlatPage`), decimal normalization, and direct JSON serialization.
use super::super::*;
use crate::fact::{Designation, PropValue, Text};
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq},
};

/// Formats whole-number JSON decimals as integers, matching JS `JSON.stringify(Number)`
/// (e.g. `2.0` -> `2`, `-0.0` -> `0`).
pub(super) fn normalize_json_decimal_number(n: &serde_json::Number) -> serde_json::Number {
    if n.is_i64() || n.is_u64() {
        return n.clone();
    }
    if let Some(f) = n.as_f64()
        && f.is_finite()
        && f.fract() == 0.0
        && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&f)
    {
        return serde_json::Number::from(f as i64);
    }
    n.clone()
}

pub(super) fn normalize_json_decimal(v: &Value) -> Value {
    match v {
        Value::Number(n) => Value::Number(normalize_json_decimal_number(n)),
        other => other.clone(),
    }
}

pub(super) fn normalize_wire_prop_value(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        if let Some(dec) = obj.get("valueDecimal") {
            let norm = normalize_json_decimal(dec);
            obj.insert("valueDecimal".into(), norm);
        }
        if let Some(subs) = obj.get_mut("subproperty").and_then(Value::as_array_mut) {
            for sub in subs {
                if let Some(so) = sub.as_object_mut()
                    && let Some(dec) = so.get("valueDecimal")
                {
                    let norm = normalize_json_decimal(dec);
                    so.insert("valueDecimal".into(), norm);
                }
            }
        }
    }
    v
}

pub(super) fn contains_identity(system: &str, code: &str, version: Option<&str>) -> Value {
    let mut row = json!({"system":system,"code":code});
    if let Some(version) = version {
        row["version"] = version.into();
    }
    row
}

pub(super) fn contains_details(
    row: &mut Value,
    display: Option<&str>,
    inactive: bool,
    abstract_: bool,
) {
    if let Some(display) = display {
        row["display"] = display.into();
    }
    if inactive {
        row["inactive"] = true.into();
    }
    if abstract_ {
        row["abstract"] = true.into();
    }
}

/// Declaration order is the wire order of the Value implementation above.
#[derive(Serialize)]
struct FlatContains<'a> {
    system: &'a str,
    code: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    display: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inactive: Option<bool>,
    #[serde(rename = "abstract", skip_serializing_if = "Option::is_none")]
    abstract_: Option<bool>,
}

#[derive(Clone)]
pub(super) enum WireDesignation {
    Typed(Designation),
    Value(Value),
}

impl WireDesignation {
    pub(super) fn into_value(self) -> Value {
        match self {
            Self::Typed(d) => d.to_value(),
            Self::Value(v) => v,
        }
    }
}

impl PartialEq for WireDesignation {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Typed(a), Self::Typed(b)) => a == b,
            (Self::Value(a), Self::Value(b)) => a == b,
            (Self::Typed(a), Self::Value(b)) => a.to_value() == *b,
            (Self::Value(a), Self::Typed(b)) => *a == b.to_value(),
        }
    }
}

impl Serialize for WireDesignation {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Typed(d) => d.serialize(serializer),
            Self::Value(v) => v.serialize(serializer),
        }
    }
}

#[derive(Clone)]
pub(super) enum WireProp {
    Simple { code: Text, value: PropValue },
    Value(Value),
}

struct WirePropValue<'a>(&'a PropValue);
impl Serialize for WirePropValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            PropValue::Decimal(n) => normalize_json_decimal_number(n).serialize(serializer),
            other => other.serialize(serializer),
        }
    }
}

impl WireProp {
    pub(super) fn code(&self) -> Option<&str> {
        match self {
            Self::Simple { code, .. } => Some(code.as_str()),
            Self::Value(v) => field(v, "code"),
        }
    }
    pub(super) fn to_value(&self) -> Value {
        match self {
            Self::Simple { code, value } => {
                let mut m = serde_json::Map::with_capacity(2);
                m.insert("code".to_owned(), code.into());
                let val = match value {
                    PropValue::Decimal(n) => Value::Number(normalize_json_decimal_number(n)),
                    other => other.to_value(),
                };
                m.insert(value.key().to_owned(), val);
                Value::Object(m)
            }
            Self::Value(v) => normalize_wire_prop_value(v.clone()),
        }
    }
}

impl PartialEq for WireProp {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Simple {
                    code: c1,
                    value: v1,
                },
                Self::Simple {
                    code: c2,
                    value: v2,
                },
            ) => c1 == c2 && v1 == v2,
            (Self::Value(a), Self::Value(b)) => a == b,
            (a, b) => a.to_value() == b.to_value(),
        }
    }
}

struct R5Prop<'a>(&'a WireProp);
impl Serialize for R5Prop<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            WireProp::Simple { code, value } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("code", code)?;
                map.serialize_entry(value.key(), &WirePropValue(value))?;
                map.end()
            }
            WireProp::Value(v) => normalize_wire_prop_value(v.clone()).serialize(serializer),
        }
    }
}

struct R5Props<'a>(&'a [WireProp]);
impl Serialize for R5Props<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for p in self.0 {
            seq.serialize_element(&R5Prop(p))?;
        }
        seq.end()
    }
}

struct R4CodePart<'a>(&'a Text);
impl Serialize for R4CodePart<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("url", "code")?;
        map.serialize_entry("valueCode", self.0)?;
        map.end()
    }
}

struct R4ValuePart<'a>(&'a PropValue);
impl Serialize for R4ValuePart<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("url", "value")?;
        map.serialize_entry(self.0.key(), &WirePropValue(self.0))?;
        map.end()
    }
}

struct R4PropParts<'a>(&'a Text, &'a PropValue);
impl Serialize for R4PropParts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(2))?;
        seq.serialize_element(&R4CodePart(self.0))?;
        seq.serialize_element(&R4ValuePart(self.1))?;
        seq.end()
    }
}

struct R4PropExt<'a>(&'a WireProp);
impl Serialize for R4PropExt<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            WireProp::Simple { code, value } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("url", PROPERTY_VALUE)?;
                map.serialize_entry("extension", &R4PropParts(code, value))?;
                map.end()
            }
            WireProp::Value(v) => {
                let mut encoded = Vec::with_capacity(1);
                crate::release::Release::R4.write_properties(
                    &mut Value::Null,
                    &mut encoded,
                    vec![normalize_wire_prop_value(v.clone())],
                    false,
                );
                encoded[0].serialize(serializer)
            }
        }
    }
}

struct R4Extensions<'a>(&'a [Value], &'a [WireProp]);
impl Serialize for R4Extensions<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len() + self.1.len()))?;
        for ext in self.0 {
            seq.serialize_element(ext)?;
        }
        for prop in self.1 {
            seq.serialize_element(&R4PropExt(prop))?;
        }
        seq.end()
    }
}

pub(in crate::engine) struct WireRow {
    pub(super) system: String,
    pub(super) code: String,
    pub(super) version: Option<String>,
    pub(super) stored_extras: Vec<(&'static str, Value)>,
    pub(super) display: Option<Text>,
    pub(super) inactive: bool,
    pub(super) abstract_: bool,
    pub(super) designations: Vec<WireDesignation>,
    pub(super) properties: Vec<WireProp>,
    pub(super) extensions: Vec<Value>,
    pub(super) contains: Vec<WireRow>,
}

impl WireRow {
    pub(super) fn into_value(self, release: crate::release::Release) -> Value {
        let mut row = contains_identity(&self.system, &self.code, self.version.as_deref());
        for (k, v) in self.stored_extras {
            row[k] = v;
        }
        contains_details(
            &mut row,
            self.display.as_deref(),
            self.inactive,
            self.abstract_,
        );
        if !self.designations.is_empty() {
            row["designation"] = self
                .designations
                .into_iter()
                .map(WireDesignation::into_value)
                .collect::<Vec<_>>()
                .into();
        }
        let mut exts = self.extensions;
        let props: Vec<Value> = self.properties.iter().map(WireProp::to_value).collect();
        release.write_properties(&mut row, &mut exts, props, false);
        if !exts.is_empty() {
            row["extension"] = exts.into();
        }
        if !self.contains.is_empty() {
            row["contains"] = self
                .contains
                .into_iter()
                .map(|c| c.into_value(release))
                .collect::<Vec<_>>()
                .into();
        }
        row
    }
}

struct WireRowRef<'a>(&'a WireRow, crate::release::Release);
impl Serialize for WireRowRef<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let row = self.0;
        let release = self.1;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("system", &row.system)?;
        map.serialize_entry("code", &row.code)?;
        if let Some(version) = &row.version {
            map.serialize_entry("version", version)?;
        }
        for (k, v) in &row.stored_extras {
            map.serialize_entry(k, v)?;
        }
        if let Some(display) = &row.display {
            map.serialize_entry("display", display)?;
        }
        if row.inactive {
            map.serialize_entry("inactive", &true)?;
        }
        if row.abstract_ {
            map.serialize_entry("abstract", &true)?;
        }
        if !row.designations.is_empty() {
            map.serialize_entry("designation", &row.designations)?;
        }
        match release {
            crate::release::Release::R5 | crate::release::Release::R6 => {
                if !row.properties.is_empty() {
                    map.serialize_entry("property", &R5Props(&row.properties))?;
                }
                if !row.extensions.is_empty() {
                    map.serialize_entry("extension", &row.extensions)?;
                }
            }
            crate::release::Release::R3 | crate::release::Release::R4 => {
                if !row.extensions.is_empty() || !row.properties.is_empty() {
                    map.serialize_entry(
                        "extension",
                        &R4Extensions(&row.extensions, &row.properties),
                    )?;
                }
            }
        }
        if !row.contains.is_empty() {
            map.serialize_entry("contains", &WireRowsRef(&row.contains, release))?;
        }
        map.end()
    }
}

struct WireRowsRef<'a>(&'a [WireRow], crate::release::Release);
impl Serialize for WireRowsRef<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for row in self.0 {
            seq.serialize_element(&WireRowRef(row, self.1))?;
        }
        seq.end()
    }
}

pub(super) fn nest_wire_rows(rows: Vec<WireRow>, parents: &HashMap<usize, usize>) -> Vec<WireRow> {
    let mut children: HashMap<usize, Vec<WireRow>> = HashMap::new();
    let mut roots = vec![];
    for (idx, mut row) in rows.into_iter().enumerate().rev() {
        if let Some(mut nested) = children.remove(&idx) {
            nested.reverse();
            row.contains = nested;
        }
        if let Some(&p) = parents.get(&idx) {
            children.entry(p).or_default().push(row);
        } else {
            roots.push(row);
        }
    }
    roots.reverse();
    roots
}

pub(in crate::engine) enum FlatPage {
    Displays {
        members: Vec<Member>,
        displays: crate::edition::MappedDisplays,
        versions_vary: bool,
    },
    EditionDisplays {
        system: String,
        version: String,
        rows: crate::edition::typed::MappedCodeDisplays,
        versions_vary: bool,
    },
    Rows {
        rows: Vec<WireRow>,
        release: crate::release::Release,
    },
}

impl Serialize for FlatPage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Displays {
                members,
                displays,
                versions_vary,
            } => {
                let mut rows = serializer.serialize_seq(Some(members.len()))?;
                for (m, display) in members.iter().zip(displays.iter()) {
                    rows.serialize_element(&FlatContains {
                        system: &m.key.system,
                        code: &m.key.code,
                        version: ((*versions_vary || m.with_version) && !m.key.version.is_empty())
                            .then_some(m.key.version.as_str()),
                        display,
                        inactive: None,
                        abstract_: None,
                    })?;
                }
                rows.end()
            }
            Self::EditionDisplays {
                system,
                version,
                rows,
                versions_vary,
            } => {
                let ver = (*versions_vary && !version.is_empty()).then_some(version.as_str());
                let mut seq = serializer.serialize_seq(Some(rows.len()))?;
                for (code, display) in rows.iter() {
                    seq.serialize_element(&FlatContains {
                        system,
                        code,
                        version: ver,
                        display,
                        inactive: None,
                        abstract_: None,
                    })?;
                }
                seq.end()
            }
            Self::Rows { rows, release } => WireRowsRef(rows, *release).serialize(serializer),
        }
    }
}

#[cfg(test)]
mod flat_wire_tests {
    use super::*;

    #[test]
    fn flat_contains_bytes_match_value_rows() {
        for version in [None, Some("2026/01"), Some("v\"\\\n")] {
            for display in [None, Some(""), Some("Display \"\\\r\n\t\u{0001}é雪")] {
                for (inactive, abstract_) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let system = "urn:example:雪";
                    let code = "C\"\\\u{0000}";
                    let mut value = contains_identity(system, code, version);
                    contains_details(&mut value, display, inactive, abstract_);
                    let typed = FlatContains {
                        system,
                        code,
                        version,
                        display,
                        inactive: inactive.then_some(true),
                        abstract_: abstract_.then_some(true),
                    };
                    assert_eq!(
                        serde_json::to_vec(&typed).unwrap(),
                        serde_json::to_vec(&value).unwrap()
                    );
                }
            }
        }
    }

    #[test]
    fn wire_row_bytes_match_value_rows_r4_and_r5() {
        use crate::fact::Coding;
        use std::sync::Arc;
        let mut des = Designation::new("Label \"é\"");
        des.set_language("fr-FR");
        des.set_use(Arc::new(
            Coding::new()
                .with_code("SHORTNAME")
                .with_system("http://loinc.org")
                .with_display("SHORTNAME"),
        ));
        let coding = Arc::new(
            Coding::new()
                .with_system("http://snomed.info/sct")
                .with_code("12345")
                .with_display("Thing"),
        );
        let props = vec![
            WireProp::Simple {
                code: "status".into(),
                value: PropValue::Code("deprecated".into()),
            },
            WireProp::Simple {
                code: "normalForm".into(),
                value: PropValue::String("123|A|".into()),
            },
            WireProp::Simple {
                code: "sufficientlyDefined".into(),
                value: PropValue::Boolean(true),
            },
            WireProp::Simple {
                code: "count".into(),
                value: PropValue::Integer(42),
            },
            WireProp::Simple {
                code: "weight".into(),
                value: PropValue::Decimal(serde_json::Number::from_f64(1.5).unwrap()),
            },
            WireProp::Simple {
                code: "effectiveTime".into(),
                value: PropValue::DateTime("20260701".into()),
            },
            WireProp::Simple {
                code: "sct".into(),
                value: PropValue::Coding(coding),
            },
            WireProp::Value(
                json!({"code":"custom","valueString":"x","extension":[{"url":"u","valueString":"v"}]}),
            ),
        ];
        for release in [crate::release::Release::R4, crate::release::Release::R5] {
            let make = || WireRow {
                system: "http://loinc.org".into(),
                code: "1234-5".into(),
                version: Some("2.83".into()),
                stored_extras: vec![],
                display: Some("Test".into()),
                inactive: true,
                abstract_: true,
                designations: vec![
                    WireDesignation::Typed(des.clone()),
                    WireDesignation::Value(json!({"language":"en","value":"Raw"})),
                ],
                properties: props.clone(),
                extensions: vec![
                    json!({"url":"http://hl7.org/fhir/StructureDefinition/rendering-style","valueString":"color:red"}),
                ],
                contains: vec![WireRow {
                    system: "http://loinc.org".into(),
                    code: "child-1".into(),
                    version: None,
                    stored_extras: vec![],
                    display: Some("Child".into()),
                    inactive: false,
                    abstract_: false,
                    designations: vec![],
                    properties: vec![WireProp::Simple {
                        code: "classificationCode".into(),
                        value: PropValue::Code("1A00".into()),
                    }],
                    extensions: vec![],
                    contains: vec![],
                }],
            };
            let direct = serde_json::to_string(&WireRowRef(&make(), release)).unwrap();
            let via_val = serde_json::to_string(&make().into_value(release)).unwrap();
            assert_eq!(direct, via_val, "release={release:?}");
        }
    }
}
