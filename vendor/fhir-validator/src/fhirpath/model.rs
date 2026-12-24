//! The definitions behind an engine: lookups of types and profiles, and lists worked out once.

use super::types::FHIR_NS;
use crate::chain::chain;
use crate::context::{Context, Type};
use crate::definitions::{SdKind, StructureDefinition};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};

pub type Structure = Arc<StructureDefinition>;

/// Types that are not profiles, in a fixed order.
struct Specializations {
    by_name: HashMap<String, Vec<Type>>,
    /// Definitions by the URL of the type they directly extend.
    derived: HashMap<String, Vec<Type>>,
    /// Names of the data types and resources, without logical models.
    names: Vec<String>,
    /// Whether there is one that has no name.
    has_nameless: bool,
    primitives: HashSet<String>,
    resources: Vec<String>,
    /// Types of the definitions of resources.
    resource_types: HashSet<String>,
    /// Data types and resources by lower-case name.
    by_lower_case: HashMap<String, String>,
}

/// A type and those it extends, nearest first.
#[derive(Debug)]
pub struct Ancestry {
    pub types: Vec<Ancestor>,
}

#[derive(Debug)]
pub struct Ancestor {
    pub type_name: String,
    pub tail: String,
    pub primitive: bool,
}

pub struct Model {
    pub context: Arc<Context>,
    specializations: OnceLock<Specializations>,
    ancestries: RwLock<HashMap<String, Arc<Ancestry>>>,
}

fn unversioned(url: &str) -> &str {
    url.split('|').next().unwrap_or(url)
}

impl Specializations {
    fn new(context: &Context) -> Specializations {
        // The context lists a definition under each of its names, in no fixed order.
        let all: BTreeMap<(&str, Option<&str>), &Type> = context
            .specializations()
            .map(|t| ((t.outline.url.as_str(), t.outline.version.as_deref()), t))
            .collect();
        let mut result = Specializations {
            by_name: HashMap::new(),
            derived: HashMap::new(),
            names: Vec::new(),
            has_nameless: false,
            primitives: HashSet::new(),
            resources: Vec::new(),
            resource_types: HashSet::new(),
            by_lower_case: HashMap::new(),
        };
        for found in all.into_values() {
            let sd = &*found.outline;
            result.by_name.entry(sd.type_name.clone()).or_default().push(found.clone());
            if sd.type_tail() != sd.type_name {
                result.by_name.entry(sd.type_tail().to_string()).or_default().push(found.clone());
            }
            if sd.kind == SdKind::Resource {
                result.resource_types.insert(sd.type_name.clone());
            }
            if !sd.is_specialization {
                continue;
            }
            if let Some(base) = &sd.base {
                let base = unversioned(base).to_string();
                result.derived.entry(base).or_default().push(found.clone());
            }
            if sd.kind != SdKind::Logical {
                match sd.name.is_empty() {
                    true => result.has_nameless = true,
                    false => result.names.push(sd.name.clone()),
                }
                let lower = sd.type_name.to_lowercase();
                result.by_lower_case.entry(lower).or_insert(sd.type_name.clone());
            }
            match sd.kind {
                SdKind::Primitive => {
                    result.primitives.insert(sd.name.clone());
                }
                SdKind::Resource if !sd.name.is_empty() => result.resources.push(sd.name.clone()),
                _ => {}
            }
        }
        result.resources.sort();
        result.resources.dedup();
        result
    }
}

impl Model {
    pub fn new(context: Arc<Context>) -> Model {
        Model { context, specializations: OnceLock::new(), ancestries: RwLock::default() }
    }

    fn specializations(&self) -> &Specializations {
        self.specializations.get_or_init(|| Specializations::new(&self.context))
    }

    pub fn fetch_type(&self, name: &str) -> Option<Structure> {
        self.context.fetch_type(name)
    }

    pub fn fetch_structure(&self, url: &str) -> Option<Structure> {
        self.context.fetch_structure(url, None)
    }

    /// Finds a profile as a definition refers to it, preferring the packages it depends on.
    pub fn find_profile(&self, url: &str, source: Option<&StructureDefinition>) -> Option<Structure> {
        let package = source.and_then(|sd| sd.package.as_deref()).filter(|p| !is_core(&p.id));
        let found = self.context.fetch_structure(url, package);
        // An element of another version of FHIR, whatever version of its extension is asked for.
        found.or_else(|| self.context.xver().extension(url.split('|').next().unwrap_or(url)))
    }

    /// Whether a URL is that of an extension for an element of another version of FHIR.
    pub fn is_for_other_version(&self, url: &str) -> bool {
        self.context.xver().matches(url)
    }

    pub fn base_of(&self, sd: &StructureDefinition) -> Option<Structure> {
        self.find_profile(sd.base.as_deref()?, Some(sd))
    }

    /// Finds a type, or else the only definition with that type.
    pub fn find_type(&self, name: &str) -> Option<Structure> {
        self.fetch_type(name).or_else(|| match self.types_named(name).as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        })
    }

    pub fn types_named(&self, name: &str) -> Vec<Structure> {
        let found = self.specializations().by_name.get(name).into_iter().flatten();
        found.map(|t| self.context.definition_of(t)).collect()
    }

    /// A type and everything that specialises it, parents first, with their snapshots.
    pub fn with_descendants(&self, sd: &Structure) -> Vec<Structure> {
        self.context.note_all_made();
        let mut result = vec![self.context.completed(sd.clone())];
        for child in self.specializations().derived.get(&sd.url).into_iter().flatten() {
            result.extend(self.with_descendants(&self.context.completed(self.context.definition_of(child))));
        }
        result
    }

    pub fn type_names(&self) -> &[String] {
        &self.specializations().names
    }

    pub fn has_nameless_type(&self) -> bool {
        self.specializations().has_nameless
    }

    pub fn resource_names(&self) -> &[String] {
        &self.specializations().resources
    }

    pub fn is_resource(&self, name: &str) -> bool {
        self.specializations().resource_types.contains(name)
    }

    pub fn primitive_names(&self) -> &HashSet<String> {
        &self.specializations().primitives
    }

    /// A data type or resource whose name differs only in case.
    pub fn name_ignoring_case(&self, name: &str) -> Option<&str> {
        self.specializations().by_lower_case.get(&name.to_lowercase()).map(String::as_str)
    }

    pub fn is_abstract(&self, name: &str) -> bool {
        self.fetch_type(name).is_some_and(|sd| sd.is_abstract)
    }

    /// Whether this is an abstract type that content cannot be an instance of by itself, such as
    /// `Element`. Abstract resources do not count.
    pub fn is_abstract_type(&self, name: &str) -> bool {
        self.fetch_type(name).is_some_and(|sd| sd.is_abstract && sd.kind != SdKind::Resource)
    }

    pub fn is_primitive(&self, name: &str) -> bool {
        self.context.is_primitive(name)
    }

    /// The type and its ancestors; none if the type is not known.
    pub fn ancestry(&self, name: &str) -> Arc<Ancestry> {
        if let Some(found) = self.ancestries.read().unwrap().get(name) {
            return found.clone();
        }
        let ancestor = |sd: Structure| Ancestor {
            type_name: sd.type_name.clone(),
            tail: sd.type_tail().to_string(),
            primitive: sd.kind == SdKind::Primitive,
        };
        let types = chain(self.fetch_type(name), |sd| self.base_of(sd)).map(ancestor).collect();
        let result = Arc::new(Ancestry { types });
        self.ancestries.write().unwrap().insert(name.to_string(), result.clone());
        result
    }

    /// Whether a type is this FHIR type or derived from it. A primitive's own ancestors count only
    /// with `through_primitives`.
    pub fn is_derived(&self, name: &str, wanted: &str, through_primitives: bool) -> bool {
        if name == wanted {
            return true;
        }
        for ancestor in &self.ancestry(name).types {
            if ancestor.type_name == wanted {
                return true;
            }
            if ancestor.primitive && !through_primitives {
                return false;
            }
        }
        false
    }
}

fn is_core(package: &str) -> bool {
    package.starts_with("hl7.fhir.r") && package.ends_with(".core")
}

/// The URL of a type code in an element definition.
pub fn code_url(code: &str) -> String {
    if super::text::is_absolute_url(code) { code.to_string() } else { format!("{FHIR_NS}{code}") }
}
