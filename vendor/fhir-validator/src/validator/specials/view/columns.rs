//! The columns that a view makes, and their types.

use crate::fhirpath::text::hash_order;
use crate::fhirpath::TypeDetails;

const SYSTEM: &str = "http://hl7.org/fhirpath/System.";
const FHIR: &str = "http://hl7.org/fhir/StructureDefinition/";

pub struct Column {
    pub name: String,
    is_collection: Option<bool>,
    type_name: String,
    /// A repetition of its name has been reported.
    pub is_reported: bool,
}

impl Column {
    pub fn new(name: String, is_collection: Option<bool>, type_name: String) -> Column {
        Column { name, is_collection, type_name, is_reported: false }
    }

    /// How this differs from the same column of another branch. A column of nothing takes on what the
    /// other one is.
    fn difference(&mut self, other: &Column) -> Option<String> {
        let differ = |what: &str, a: &str, b: &str| Some(format!("{what}: '{a}' vs '{b}'"));
        if self.name != other.name {
            return differ("Names differ", &self.name, &other.name);
        }
        if self.type_name == "null" {
            (self.type_name, self.is_collection) = (other.type_name.clone(), other.is_collection);
            return None;
        }
        if other.type_name == "null" {
            return None;
        }
        if self.type_name != other.type_name {
            return differ("Types differ", &self.type_name, &other.type_name);
        }
        let show = |c: &Column| c.is_collection.map_or("null".to_string(), |b| b.to_string());
        if self.is_collection != other.is_collection {
            return differ("Collection status differs", &show(self), &show(other));
        }
        None
    }
}

/// The first difference between two lists of columns. A column that could not be made has been reported
/// already; `stops` is whether to stop looking there.
pub fn difference(a: &mut [Option<Column>], b: &[Option<Column>], stops: bool) -> Option<String> {
    if a.len() != b.len() {
        return Some(format!("Column counts differ: {} vs {}", a.len(), b.len()));
    }
    for (i, (a, b)) in a.iter_mut().zip(b).enumerate() {
        let (Some(a), Some(b)) = (a, b) else {
            if stops {
                return None;
            }
            continue;
        };
        if let Some(d) = a.difference(b) {
            return Some(format!("{d} at #{i}"));
        }
    }
    None
}

/// A type without the namespaces of FHIR and FHIRPath.
pub fn short_name(t: &str) -> String {
    t.replace(SYSTEM, "").replace(FHIR, "")
}

/// A type as columns state it: `string` for `System.String`, and `Patient.contact` for the type of that
/// element.
pub fn stated_name(t: &str) -> String {
    if let Some(name) = t.strip_prefix(SYSTEM) {
        return if name == "Quantity" { name.into() } else { crate::fhirpath::text::uncapitalize(name) };
    }
    let t = t.strip_prefix(FHIR).unwrap_or(t);
    t.split_once('#').map_or(t, |(_, path)| path).to_string()
}

/// The type that stands for all types that are stored in the same way.
pub fn family(t: &str) -> String {
    let family = match t {
        "date" | "dateTime" | "instant" | "DateTime" => "dateTime",
        "Boolean" | "boolean" => "boolean",
        "Integer" | "integer" | "integer64" | "positiveInt" | "unsignedInt" => "integer",
        "Decimal" | "decimal" => "decimal",
        "String" | "string" | "code" | "id" | "oid" | "uri" | "url" | "uuid" | "canonical" | "markdown" | "sid" => {
            "string"
        }
        "Time" | "time" => "time",
        t => t,
    };
    family.to_string()
}

/// Whether a type fits in one cell.
pub fn is_simple(t: &str) -> bool {
    matches!(
        t,
        "dateTime" | "boolean" | "integer" | "decimal" | "string" | "base64Binary" | "id" | "code" | "date" | "time"
            | "canonical" | "uri" | "url"
    )
}

/// The families of all types that an expression can give.
pub fn families(types: &TypeDetails, name: fn(&str) -> String) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for t in types.uris() {
        let family = family(&name(t));
        if !found.contains(&family) {
            found.push(family);
        }
    }
    hash_order(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, t: &str) -> Option<Column> {
        Some(Column::new(name.into(), None, t.into()))
    }

    #[test]
    fn compares_columns() {
        let differ = |a: Option<Column>, b: Option<Column>| difference(&mut [a], &[b], true);
        assert_eq!(differ(column("a", "string"), column("a", "string")), None);
        assert_eq!(differ(column("a", "string"), column("b", "string")).unwrap(), "Names differ: 'a' vs 'b' at #0");
        assert_eq!(differ(column("a", "null"), column("a", "string")), None);
        assert_eq!(difference(&mut [], &[None], true).unwrap(), "Column counts differ: 0 vs 1");
    }

    #[test]
    fn names_types() {
        assert_eq!(stated_name("http://hl7.org/fhirpath/System.DateTime"), "dateTime");
        assert_eq!(stated_name("http://hl7.org/fhir/StructureDefinition/Patient#Patient.contact"), "Patient.contact");
        assert_eq!(short_name("http://hl7.org/fhirpath/System.String"), "String");
        assert_eq!((family("id"), family("Period")), ("string".into(), "Period".into()));
    }
}
