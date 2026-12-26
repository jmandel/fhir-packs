//! What is known about an expression's result before it runs: possible types and cardinality.

use super::error::{Error, Result};
use super::model::Model;
use super::text::{capitalize, hash_order, is_absolute_url};
use crate::chain::chain;
use crate::definitions::{SdKind, StructureDefinition};
use crate::json::Node;
use std::sync::Arc;

pub const FHIR_NS: &str = "http://hl7.org/fhir/StructureDefinition/";
pub const FP_NS: &str = "http://hl7.org/fhirpath/";
pub const STRING: &str = "http://hl7.org/fhirpath/System.String";
pub const BOOLEAN: &str = "http://hl7.org/fhirpath/System.Boolean";
pub const INTEGER: &str = "http://hl7.org/fhirpath/System.Integer";
pub const DECIMAL: &str = "http://hl7.org/fhirpath/System.Decimal";
pub const QUANTITY: &str = "http://hl7.org/fhirpath/System.Quantity";
pub const DATE_TIME: &str = "http://hl7.org/fhirpath/System.DateTime";
pub const TIME: &str = "http://hl7.org/fhirpath/System.Time";
pub const SIMPLE_TYPE_INFO: &str = "http://hl7.org/fhirpath/System.SimpleTypeInfo";
pub const CLASS_INFO: &str = "http://hl7.org/fhirpath/System.ClassInfo";

/// The URI of a type name; URIs are returned as they are.
pub fn type_uri(name: &str) -> String {
    if is_absolute_url(name) { name.to_string() } else { format!("{FHIR_NS}{name}") }
}

/// The System type a FHIR type name corresponds to.
fn system_uri(name: &str) -> Option<String> {
    const NAMES: [&str; 9] = [
        "boolean", "string", "integer", "decimal", "Quantity", "dateTime", "time", "ClassInfo",
        "SimpleTypeInfo",
    ];
    NAMES.contains(&name).then(|| format!("{FP_NS}System.{}", capitalize(name)))
}

fn is_type_info(name: &str) -> bool {
    matches!(name, "ClassInfo" | "SimpleTypeInfo")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Singleton,
    Ordered,
    Unordered,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Singleton => "SINGLETON",
            Status::Ordered => "ORDERED",
            Status::Unordered => "UNORDERED",
        }
    }

    pub fn is_list(self) -> bool {
        self != Status::Singleton
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProfiledType {
    /// A type URL, a System type, or `url#path` for an element without a type of its own.
    pub uri: String,
    /// Profiles that apply, as alternatives.
    pub profiles: Vec<String>,
    /// The bindings of the elements the type came from.
    pub bindings: Vec<Node>,
}

impl ProfiledType {
    pub fn new(name: &str) -> ProfiledType {
        ProfiledType { uri: type_uri(name), ..ProfiledType::default() }
    }

    pub fn is_system(&self) -> bool {
        self.uri.starts_with(FP_NS)
    }

    fn short(&self) -> String {
        if let Some(name) = self.uri.strip_prefix(FP_NS) {
            return name.to_string();
        }
        match self.uri.strip_prefix(FHIR_NS) {
            Some(name) => format!("FHIR.{name}"),
            None => self.uri.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TypeDetails {
    pub types: Vec<ProfiledType>,
    pub status: Option<Status>,
    /// Canonical URLs of what a reference can point to, as alternatives.
    pub targets: Option<Vec<String>>,
    /// The type of a choice element that has not been narrowed.
    pub choice: bool,
}

impl TypeDetails {
    pub fn new(status: Status, names: &[&str]) -> TypeDetails {
        let types = names.iter().map(|n| ProfiledType::new(n)).collect();
        TypeDetails { types, status: Some(status), ..TypeDetails::default() }
    }

    pub fn singleton(name: &str) -> TypeDetails {
        TypeDetails::new(Status::Singleton, &[name])
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    pub fn is_list(&self) -> bool {
        self.status.is_some_and(Status::is_list)
    }

    pub fn is_singleton(&self) -> bool {
        self.status == Some(Status::Singleton)
    }

    pub fn add(&mut self, added: ProfiledType) {
        let Some(existing) = self.types.iter_mut().find(|t| t.uri == added.uri) else {
            self.types.push(added);
            return;
        };
        for profile in added.profiles {
            if !existing.profiles.contains(&profile) {
                existing.profiles.push(profile);
            }
        }
        existing.bindings.extend(added.bindings);
    }

    /// Adds a type by name, and gives its URI.
    pub fn add_name(&mut self, name: &str) -> String {
        let added = ProfiledType::new(name);
        let uri = added.uri.clone();
        self.add(added);
        uri
    }

    pub fn add_with_status(&mut self, status: Status, added: ProfiledType) {
        self.add(added);
        self.status = Some(match (self.status, status) {
            (None, status) | (Some(Status::Singleton), status) => status,
            (_, Status::Unordered) => Status::Unordered,
            (Some(old), _) => old,
        });
    }

    pub fn add_target(&mut self, url: &str) {
        let targets = self.targets.get_or_insert_default();
        if !targets.iter().any(|t| t == url) {
            targets.push(url.to_string());
        }
    }

    pub fn add_targets(&mut self, from: &TypeDetails) {
        from.targets.iter().flatten().for_each(|t| self.add_target(t));
    }

    /// Adds another way to get a result.
    pub fn update(&mut self, source: &TypeDetails) {
        source.types.iter().for_each(|t| self.add(t.clone()));
        self.status = match (self.status, source.status) {
            (None | Some(Status::Singleton), status) => status,
            (_, Some(Status::Unordered)) => Some(Status::Unordered),
            _ => Some(Status::Ordered),
        };
        if source.targets.is_some() {
            self.targets.get_or_insert_default();
            self.add_targets(source);
        }
        self.choice |= source.choice;
    }

    /// Adds the types of another round of `repeat()`.
    pub fn accumulate(&mut self, other: &TypeDetails) {
        if other.status != Some(Status::Singleton) {
            let unordered = [self.status, other.status].contains(&Some(Status::Unordered));
            self.status = Some(if unordered { Status::Unordered } else { Status::Ordered });
        }
        other.types.iter().for_each(|t| self.add(t.clone()));
        self.add_targets(other);
    }

    fn merged_status(&self, right: &TypeDetails) -> Status {
        let unordered = [self.status, right.status].contains(&Some(Status::Unordered));
        if unordered { Status::Unordered } else { Status::Ordered }
    }

    pub fn union(&self, right: &TypeDetails) -> TypeDetails {
        let status = Some(self.merged_status(right));
        let mut result = TypeDetails { status, ..TypeDetails::default() };
        self.types.iter().chain(&right.types).for_each(|t| result.add(t.clone()));
        result.add_targets(self);
        result.add_targets(right);
        result
    }

    /// Java keeps every type of the right side, whether or not the left side has it.
    pub fn intersect(&self, right: &TypeDetails) -> TypeDetails {
        let status = Some(self.merged_status(right));
        let mut result = TypeDetails { status, ..TypeDetails::default() };
        let shared = self.types.iter().filter(|t| right.contains_uri(&t.uri));
        shared.chain(&right.types).for_each(|t| result.add(t.clone()));
        if let (Some(a), Some(b)) = (&self.targets, &right.targets) {
            result.targets = Some(a.iter().filter(|t| b.contains(t)).cloned().collect());
        }
        result
    }

    pub fn with_status(&self, status: Status) -> TypeDetails {
        let types = self.types.clone();
        TypeDetails { types, status: Some(status), ..TypeDetails::default() }
    }

    /// Type URIs in the order Java's `HashSet` gives them.
    pub fn uris(&self) -> Vec<&str> {
        let mut all: Vec<&str> = Vec::with_capacity(self.types.len());
        for t in &self.types {
            if !all.contains(&t.uri.as_str()) {
                all.push(&t.uri);
            }
        }
        hash_order(all)
    }

    pub fn contains_uri(&self, uri: &str) -> bool {
        self.types.iter().any(|t| t.uri == uri)
    }

    /// Whether this names one of the types exactly, or the System type it stands for.
    pub fn has_name(&self, name: &str) -> bool {
        let system = if name == "date" {
            Some(format!("{FP_NS}System.Date"))
        } else {
            system_uri(name)
        };
        self.contains_uri(&type_uri(name)) || system.is_some_and(|s| self.contains_uri(&s))
    }

    /// Whether every type of the other is one of these, with the same cardinality.
    pub fn covers(&self, other: &TypeDetails) -> bool {
        other.status == self.status && other.types.iter().all(|t| self.has_name(&t.uri))
    }

    /// Whether one of the types is this one, or one it is derived from.
    pub fn has_type(&self, model: &Model, name: &str) -> Result<bool> {
        if self.contains_uri(&type_uri(name)) {
            return Ok(true);
        }
        if system_uri(name).is_some_and(|s| self.contains_uri(&s)) {
            return Ok(true);
        }
        let known = model.fetch_type(&type_uri(name)).filter(|sd| sd.kind != SdKind::Logical);
        let system = known.and_then(|sd| system_uri(&sd.type_name).filter(|_| !is_type_info(&sd.type_name)));
        if system.is_some_and(|s| self.contains_uri(&s)) {
            return Ok(true);
        }
        let tail_of = |path| match str::find(path, '.') {
            Some(dot) => Ok(&path[dot..]),
            // A reference to content can lead to an element whose id has no dot, for which Java is not prepared.
            None => {
                let length = path.encode_utf16().count();
                Err(Error::new(format!("begin -1, end {length}, length {length}")))
            }
        };
        let tail = name.split_once('#').map(|(_, path)| tail_of(path)).transpose()?;
        let starts = if is_absolute_url(name) {
            model.fetch_structure(&type_uri(name)).into_iter().collect()
        } else {
            model.types_named(name)
        };
        for start in starts {
            let base_of = |sd: &Arc<StructureDefinition>| match &sd.base {
                // A uri is taken to be a string, whatever its definition says.
                Some(_) if sd.type_name == "uri" => model.fetch_structure(&format!("{FHIR_NS}string")),
                Some(base) => model.fetch_structure(base),
                None => None,
            };
            for sd in chain(Some(start), base_of) {
                let found = match tail {
                    None => self.contains_uri(&sd.url) || self.has_system_type_of(&sd.url),
                    Some(tail) => {
                        self.contains_uri(&format!("{}#{}{tail}", sd.url, sd.type_name))
                    }
                };
                // R3 has string elements that are typed as System strings.
                let string = sd.url == format!("{FHIR_NS}string") && self.contains_uri(STRING);
                if found || string {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn has_system_type_of(&self, url: &str) -> bool {
        let name = url.strip_prefix(FHIR_NS).filter(|n| !is_type_info(n));
        name.and_then(system_uri).is_some_and(|s| self.contains_uri(&s))
    }

    /// Whether one of the types can carry reference targets.
    pub fn can_have_targets(&self) -> bool {
        ["Reference", "CodeableReference", "canonical"]
            .iter()
            .any(|n| self.contains_uri(n) || self.contains_uri(&type_uri(n)))
    }

    pub fn profiles_of(&self, name: &str) -> &[String] {
        let uri = type_uri(name);
        self.types.iter().find(|t| t.uri == uri).map_or(&[], |t| &t.profiles)
    }

    /// The types in order, as Java prints a list.
    pub fn describe(&self) -> String {
        let mut uris = self.uris();
        uris.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        format!("[{}]", uris.join(", "))
    }

    pub fn describe_short(&self) -> String {
        let mut types: Vec<&ProfiledType> = self.types.iter().collect();
        types.sort_by(|a, b| a.uri.encode_utf16().cmp(b.uri.encode_utf16()));
        types.iter().map(|t| t.short()).collect::<Vec<_>>().join(", ")
    }

    pub fn first_uri(&self) -> Option<&str> {
        self.types.first().map(|t| t.uri.as_str())
    }
}

impl std::fmt::Display for TypeDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let status = self.status.unwrap_or(Status::Singleton).name();
        write!(f, "{status}[{}]", self.uris().join(", "))
    }
}
