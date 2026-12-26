//! The definitions behind an engine: lookups of types and profiles, and lists worked out once.

use super::types::FHIR_NS;
use crate::chain::chain;
use crate::context::{is_for_all, Context, Type};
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
    /// The tail only for a logical model.
    pub simple: String,
    pub primitive: bool,
}

pub struct Model {
    pub context: Arc<Context>,
    specializations: OnceLock<Specializations>,
    ancestries: RwLock<HashMap<String, Arc<Ancestry>>>,
    /// Profiles by their type. This reads all of them, so only a type that is not found otherwise is looked for here.
    profiles: OnceLock<HashMap<String, Vec<Structure>>>,
    /// Whether a structure without a snapshot in Java is found with the mended one.
    pub is_mended: bool,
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
            by_lower_case: HashMap::new(),
        };
        for found in all.into_values() {
            let sd = &*found.outline;
            result.by_name.entry(sd.type_name.clone()).or_default().push(found.clone());
            if sd.type_tail() != sd.type_name {
                result.by_name.entry(sd.type_tail().to_string()).or_default().push(found.clone());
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
        Model { context, specializations: OnceLock::new(), ancestries: RwLock::default(), profiles: OnceLock::new(), is_mended: false }
    }

    fn specializations(&self) -> &Specializations {
        self.specializations.get_or_init(|| Specializations::new(&self.context))
    }

    fn usable(&self, found: Structure) -> Structure {
        if self.is_mended { found.for_content() } else { found }
    }

    pub fn fetch_type(&self, name: &str) -> Option<Structure> {
        self.context.fetch_type(name).map(|sd| self.usable(sd))
    }

    /// The same for a name that may be empty, which is not that of a definition without a type.
    pub fn fetch_named_type(&self, name: &str) -> Option<Structure> {
        self.context.fetch_type_stated(Some(name)).map(|sd| self.usable(sd))
    }

    /// The same where Java takes one that is defined twice for none.
    pub fn known_type(&self, name: &str) -> Option<Structure> {
        self.context.type_raw(name).ok()?
    }

    pub fn fetch_structure(&self, url: &str) -> Option<Structure> {
        self.context.fetch_structure(url, None).map(|sd| self.usable(sd))
    }

    /// Finds a profile as a definition refers to it, preferring the packages it depends on.
    pub fn find_profile(&self, url: &str, source: Option<&StructureDefinition>) -> Option<Structure> {
        let package = source.and_then(|sd| sd.package.as_deref()).filter(|p| !is_core(&p.id));
        let found = self.context.fetch_profile(url, package);
        // An element of another version of FHIR, whatever version of its extension is asked for.
        found.map(|sd| self.usable(sd)).or_else(|| self.context.xver().extension(url.split('|').next().unwrap_or(url)))
    }

    /// Whether a URL is that of an extension for an element of another version of FHIR.
    pub fn is_for_other_version(&self, url: &str) -> bool {
        self.context.xver().matches(url)
    }

    pub fn base_of(&self, sd: &StructureDefinition) -> Result<Option<Structure>, String> {
        let Some(base) = &sd.base else { return Ok(None) };
        Ok(self.find_profile(base, sd.source_for_base()?))
    }

    /// Finds a type, or else the only definition with that type.
    pub fn find_type(&self, name: &str) -> Option<Structure> {
        self.fetch_named_type(name).or_else(|| {
            // A profile will do, too.
            let all = self.types_named(name).into_iter().chain(self.profiles().get(name).into_iter().flatten().cloned());
            let mut found = all.filter(|sd| sd.stated_type() == Some(name));
            found.next().filter(|_| found.next().is_none()).map(|sd| self.usable(self.context.completed(sd)))
        })
    }

    fn profiles(&self) -> &HashMap<String, Vec<Structure>> {
        if let Some(known) = self.profiles.get() {
            return known;
        }
        let mut found: HashMap<String, Vec<Structure>> = HashMap::new();
        for sd in self.context.structures().filter(|sd| sd.constraint) {
            crate::budget::look();
            found.entry(sd.type_name.clone()).or_default().push(sd);
        }
        self.profiles.get_or_init(|| found)
    }

    pub fn types_named(&self, name: &str) -> Vec<Structure> {
        let found = self.specializations().by_name.get(name).into_iter().flatten();
        found.filter_map(|t| self.context.definition_of(t)).collect()
    }

    /// A type and everything that specialises it, parents first, with their snapshots.
    pub fn with_descendants(&self, sd: &Structure) -> Vec<Structure> {
        self.context.note_all_made();
        let mut result = vec![self.context.completed(sd.clone())];
        for child in self.specializations().derived.get(&sd.url).into_iter().flatten() {
            let Some(child) = self.context.definition_of(child) else { continue };
            result.extend(self.with_descendants(&self.context.completed(child)));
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
            simple: sd.simple_type().to_string(),
            primitive: sd.kind == SdKind::Primitive,
        };
        let types = chain(self.fetch_type(name), |sd| self.base_of(sd).ok()?).map(ancestor).collect();
        let result = Arc::new(Ancestry { types });
        if is_for_all() {
            self.ancestries.write().unwrap().insert(name.to_string(), result.clone());
        }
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
