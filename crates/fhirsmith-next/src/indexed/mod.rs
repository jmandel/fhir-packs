//! Index FHIR resource facts once. Ordinals preserve the resource's traversal order.
mod definition_store;
mod filter_regex;
mod language;
mod text_index;

#[cfg(test)]
use definition_store::DEFINITION_TEXT_BYTES;
pub(crate) use definition_store::include_systems;
use definition_store::{
    DEFERRED_COMPOSE_BYTES, Definition, StoredContains, compact, detach_stored_contains,
};
pub use definition_store::{FileStamp, SourceFile, ValueSetRow, json_digest};
use filter_regex::{check_concept_regex, invalid_concept_regex, reject_re2_nested_repetition};
pub(crate) use filter_regex::{compile_filter_regex, literal};
use language::text_languages;
pub(crate) use language::{
    Candidate, LanguagePreferences, designation_matches, js_parse_float, language_matches,
    language_range, name_matches, name_rank, preferred_designation, text_matches_language,
};
use text_index::TextIndex;
pub(crate) use text_index::tokens;

use crate::{
    TxError,
    concept_names::NamePostings,
    field, list, primitive,
    text_search::{self, Query},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, OnceLock},
};
/// `Indexed::fhirsmith_walk` when it differs from the stored order, the children it walks,
/// and the code each concept was reached from.
pub(crate) type Walk = (
    Option<Vec<String>>,
    HashMap<String, Vec<String>>,
    HashMap<String, String>,
);
// Registration metadata is enough for the canonical/version directory. The
// exact row and its package reader live only as long as this mount.
struct Deferred {
    load: Box<dyn Fn() -> Option<Arc<Indexed>> + Send + Sync>,
    loaded: OnceLock<Option<Arc<Indexed>>>,
}
pub struct Indexed {
    deferred: Option<Box<Deferred>>,
    pub(crate) disk: Option<Box<crate::layer_store::LayerStore>>,
    /// Name of the FHIR package the resource was loaded from, when it came from one.
    pub(crate) source_package: Option<Arc<str>>,
    /// The resource; for an installed ValueSet without its `compose` (in `definition`)
    /// and, when it also has `expansion.contains`, without those rows (`stored_contains`).
    pub resource: Value,
    /// An installed ValueSet as JSON text: the resource with its `compose`, without
    /// stored expansion rows. Parsed when a request needs the compose (`resource_with_concepts`);
    /// a search that matches the resource's text reads it as it is (`definition_text`).
    definition: Option<Definition>,
    /// The parsed `definition`, while `DEFINITIONS` keeps it.
    parsed: std::sync::Mutex<std::sync::Weak<Value>>,
    /// `resource` is the summary of a stored value set's metadata (`metadata` reads the
    /// whole from the store).
    summarized: bool,
    /// The `expansion.contains` of an installed ValueSet that also has a compose. A
    /// compose decides membership, so only a read of the whole resource needs the rows.
    stored_contains: Option<StoredContains>,
    pub(crate) listed: Option<Box<crate::package_store::listed::Listed>>,
    /// An installed ValueSet: the value sets its compose imports, and whether it needs a
    /// costly set evaluation (`costly_compose`), found once at load.
    pub(crate) compose_imports: Vec<String>,
    pub(crate) costly_compose: bool,
    /// `include_systems` of the resource, found once at load.
    pub(crate) include_systems: Vec<(String, Option<String>)>,
    concept_index: OnceLock<Box<ConceptIndex>>,
    /// A code system resource held in a package store (`crate::package_store`): concepts,
    /// property values and names are read from the store as requests need them.
    pub(crate) stored: Option<Box<crate::package_store::Stored>>,
    /// `ident`, made on first use.
    ident: OnceLock<Ident>,
    /// A client-supplied resource indexed by its content (`Catalog::index`): the SHA-256 of
    /// its JSON text (`json_digest`), or of the stored bytes it was decoded from. Equal
    /// digests are equal resources (the expansion layer keys a request by it).
    pub(crate) content_digest: OnceLock<[u8; 32]>,
    /// A client-supplied code system's concepts as text (`Indexed::upload`): `resource` is
    /// then without its `concept` array, and its nodes are read from here.
    packed: Option<Box<crate::packed::Packed>>,
    /// The bytes held by what was built besides the packed facts (`held_bytes`), counted as
    /// each part is built, for an upload.
    held: std::sync::atomic::AtomicUsize,
    /// The bytes the resource of an upload takes as a tree (`packed::value_bytes`), counted
    /// when they are first asked for (`held_bytes`): the resource no longer changes once
    /// `upload` has made the index, and an index no store keeps is never counted.
    resource_bytes: OnceLock<usize>,
    /// The first element of the whole resource with a modifier extension the server does not
    /// understand (`unknown_modifier`), found before packing or on first use.
    unknown_modifier: OnceLock<Option<Box<crate::modifiers::Finding>>>,
}

/// Code-system and supplement state. Stored ValueSets never allocate this unless a
/// caller actually asks them for concept machinery.
struct ConceptIndex {
    text_languages: OnceLock<HashSet<String>>,
    reserved: Vec<(regex::Regex, String)>,
    concepts: OnceLock<Box<Concepts>>,
    walked: OnceLock<Box<Walked>>,
    declared_base: HashSet<String>,
    listed_displays: HashMap<String, Vec<String>>,
    text_index: OnceLock<Box<TextIndex>>,
    walk: OnceLock<Option<Box<Walk>>>,
    parents_are_concepts: OnceLock<bool>,
    active_flags: OnceLock<Vec<bool>>,
    edition_ids: std::sync::Mutex<HashMap<std::path::PathBuf, EditionIds>>,
}

impl ConceptIndex {
    fn new(resource: &Value) -> Self {
        let listed_displays = if resource["url"] == "http://hl7.org/fhir/ValueSet/ucum-common" {
            let mut displays: HashMap<String, Vec<String>> = HashMap::new();
            for concept in list(&resource["compose"], "include")
                .iter()
                .flat_map(|include| list(include, "concept"))
            {
                if let (Some(code), Some(display)) =
                    (concept["code"].as_str(), concept["display"].as_str())
                    && !display.is_empty()
                {
                    displays
                        .entry(code.to_owned())
                        .or_default()
                        .push(display.trim().to_owned());
                }
            }
            displays
        } else {
            HashMap::new()
        };
        let reserved = list(resource, "extension")
            .iter()
            .filter(|e| {
                e["url"] == "http://hl7.org/fhir/StructureDefinition/codesystem-reservedCodeSpace"
            })
            .filter_map(|e| {
                let part = |name: &str| {
                    list(e, "extension")
                        .iter()
                        .find(|p| p["url"] == name)
                        .and_then(|p| p["valueString"].as_str())
                };
                let pattern = part("reservedCodeSpace")?;
                Some((
                    compile_filter_regex(pattern, false).ok()?,
                    part("default-display")
                        .unwrap_or("User-assigned")
                        .to_owned(),
                ))
            })
            .collect();
        Self {
            listed_displays,
            reserved,
            declared_base: list(resource, "property")
                .iter()
                .map(|p| field(p, "code").to_owned())
                .collect(),
            text_languages: OnceLock::new(),
            concepts: OnceLock::new(),
            walked: OnceLock::new(),
            text_index: OnceLock::new(),
            walk: OnceLock::new(),
            parents_are_concepts: OnceLock::new(),
            active_flags: OnceLock::new(),
            edition_ids: Default::default(),
        }
    }
}

/// A concept's fact borrowed from where it is (a layer's rows of a request) or shared
/// from a resource's facts (`Indexed::fact`).
pub(crate) enum FactRef<'a> {
    Borrowed(&'a Value),
    Shared(Arc<Value>),
}
impl std::ops::Deref for FactRef<'_> {
    type Target = Value;
    fn deref(&self) -> &Value {
        match self {
            Self::Borrowed(v) => v,
            Self::Shared(v) => v,
        }
    }
}
/// The codes of a code system resource in traversal order and its hierarchy, as the
/// resource-provider rules read them (`Indexed`): the same for a resource in memory and one
/// in a package store, which keeps them as the importer computed them from the resource.
#[derive(Default)]
pub(crate) struct Concepts {
    /// Each concept's code, by ordinal (first occurrence in traversal order).
    pub(crate) order: Vec<String>,
    /// Each concept's ordinal (position in `order`), by its code as written (`ordinal`).
    pub(crate) ordinals: Ordinals,
    /// By ordinal: the codes a concept lists as `child` properties beyond its own, in order.
    pub(crate) children: HashMap<usize, Vec<String>>,
    pub(crate) parents: HashMap<String, Vec<String>>,
    /// Folded keys for systems that ignore case (`position`), and for a complete
    /// case-sensitive one `ordinals` serves (`positions_by_ordinal`).
    pub(crate) positions: HashMap<String, usize>,
    pub(crate) positions_by_ordinal: bool,
    /// By ordinal: the ordinal of the concept its first occurrence is nested in.
    pub(crate) nesting: Vec<Option<u32>>,
}
/// The ordinals of codes in `Concepts::order`, in a hash table of the ordinals alone (the
/// codes are those of `order`: a map by code would keep a second copy of each).
#[derive(Default)]
pub(crate) struct Ordinals {
    table: hashbrown::HashTable<u32>,
    hasher: std::hash::RandomState,
}
impl Ordinals {
    fn bytes(&self) -> usize {
        // (buckets of a u32 and a control byte each)
        crate::packed::allocation(
            (self.table.capacity() * 8).div_ceil(7).next_power_of_two() * 5 + 16,
        )
    }
}
impl Concepts {
    /// The ordinal of a code as written.
    pub(crate) fn ordinal(&self, code: &str) -> Option<usize> {
        let hash = std::hash::BuildHasher::hash_one(&self.ordinals.hasher, code);
        self.ordinals
            .table
            .find(hash, |&o| self.order[o as usize] == code)
            .map(|&o| o as usize)
    }
    /// Whether a code as written is one of the concepts'.
    pub(crate) fn has(&self, code: &str) -> bool {
        self.ordinal(code).is_some()
    }
    /// Make room for `n` more codes.
    pub(crate) fn reserve(&mut self, n: usize) {
        let Self {
            order, ordinals, ..
        } = self;
        let Ordinals { table, hasher } = ordinals;
        order.reserve(n);
        table.reserve(n, |&o| {
            std::hash::BuildHasher::hash_one(&*hasher, order[o as usize].as_str())
        });
    }
    /// `code` as the next ordinal, unless it has one; whether it was added.
    pub(crate) fn add_first(&mut self, code: &str) -> bool {
        let Self {
            order, ordinals, ..
        } = self;
        let Ordinals { table, hasher } = ordinals;
        let hash = std::hash::BuildHasher::hash_one(&*hasher, code);
        match table.entry(
            hash,
            |&o| order[o as usize] == code,
            |&o| std::hash::BuildHasher::hash_one(&*hasher, order[o as usize].as_str()),
        ) {
            hashbrown::hash_table::Entry::Occupied(_) => false,
            hashbrown::hash_table::Entry::Vacant(entry) => {
                entry.insert(order.len() as u32);
                order.push(code.to_owned());
                true
            }
        }
    }
    /// The ordinals of `order` as it is (a code given twice: its last ordinal).
    pub(crate) fn index_order(&mut self) {
        let Self {
            order, ordinals, ..
        } = self;
        let Ordinals { table, hasher } = ordinals;
        table.clear();
        table.reserve(order.len(), |_| 0);
        for (o, code) in order.iter().enumerate() {
            let hash = std::hash::BuildHasher::hash_one(&*hasher, code.as_str());
            match table.entry(
                hash,
                |&p| order[p as usize] == *code,
                |&p| std::hash::BuildHasher::hash_one(&*hasher, order[p as usize].as_str()),
            ) {
                hashbrown::hash_table::Entry::Occupied(mut entry) => *entry.get_mut() = o as u32,
                hashbrown::hash_table::Entry::Vacant(entry) => {
                    entry.insert(o as u32);
                }
            }
        }
    }
    /// The position of a key `positions` holds (see there).
    pub(crate) fn position(&self, key: &str) -> Option<usize> {
        if self.positions_by_ordinal {
            self.ordinal(key)
        } else {
            self.positions.get(key).copied()
        }
    }
    /// `positions` and `positions_by_ordinal` for the codes of `order`: the lower-case form
    /// of each code when the code system ignores case (the last code with that form), the code
    /// itself for a complete case-sensitive one (by `ordinals`), none otherwise.
    pub(crate) fn set_positions(&mut self, case_insensitive: bool, complete: bool) {
        self.positions_by_ordinal = !case_insensitive && complete;
        self.positions = if case_insensitive {
            self.order
                .iter()
                .enumerate()
                .map(|(o, code)| (code.to_lowercase(), o))
                .collect()
        } else {
            HashMap::new()
        };
    }
}
/// What the walk of a resource's concepts finds (`Indexed::walked`).
#[derive(Default)]
struct Walked {
    /// Every node the traversal reached: the node it is nested in (an index here) and its
    /// position among that node's (or the resource's) concepts.
    nodes: Vec<(Option<u32>, u32)>,
    /// By ordinal: the node of the concept's winning occurrence.
    concept_nodes: Vec<u32>,
    /// For supplements with duplicate concept codes: earlier node indices by ordinal so
    /// property filters (including regex) see properties from all occurrences while display,
    /// designations, and reported properties still follow the last occurrence.
    duplicate_supp_nodes: HashMap<usize, Vec<u32>>,
    /// The property codes that make a concept abstract, and whether `notSelectable` is one.
    abstract_codes: HashSet<String>,
    /// By ordinal: the concept as `fact` gives it, built on first use (`build_fact`).
    facts: Vec<OnceLock<Arc<Value>>>,
    /// The property codes declared and those the concepts use.
    declared: HashSet<String>,
    values: HashMap<String, HashMap<String, Vec<usize>>>,
}

impl Walked {
    /// Record an occurrence in either the tree walk or a directly packed upload.
    fn record(
        &mut self,
        c: &mut Concepts,
        code: &str,
        at: u32,
        is_supplement: bool,
    ) -> (usize, bool) {
        if c.add_first(code) {
            self.concept_nodes.push(at);
            (c.order.len() - 1, false)
        } else {
            // JS tx/library/codesystem.js `_buildMapsSteps`: `codeMap.set(code, concept)`
            // preserves first-seen key order while letting the last occurrence win for the
            // concept body (including supplements; property filter values still accumulate
            // across all supplement occurrences below).
            let existing = c.ordinal(code).unwrap();
            if is_supplement {
                self.duplicate_supp_nodes
                    .entry(existing)
                    .or_default()
                    .push(self.concept_nodes[existing]);
            }
            self.concept_nodes[existing] = at;
            (existing, true)
        }
    }
}

/// The concepts of a supplement (or code system resource) as local IDs of one edition file,
/// by ordinal (`Indexed::positive_ordinals`), as far as they have been resolved: 0 where a
/// code is not a concept code of the edition as written (`others` has those codes).
#[derive(Default)]
struct EditionIds {
    ids: Vec<u32>,
    others: HashMap<usize, String>,
}
const UNRESOLVED: u32 = u32::MAX;

/// `Indexed::known_values` of a concept.
pub(crate) struct KnownValues {
    pub not_selectable: Option<String>,
    pub status: Option<String>,
    pub inactive: bool,
    pub deprecated: bool,
}

/// A code system resource compares codes ignoring case unless it says `caseSensitive`
/// true (FHIRsmith tx/library/codesystem.js `caseInsensitive`: absent counts as false).
/// The bytes a hash table of `map`'s capacity holds, and what `each` entry holds besides.
fn map_bytes<K, V>(map: &HashMap<K, V>, each: impl Fn(&K, &V) -> usize) -> usize {
    let buckets = if map.capacity() == 0 {
        0
    } else {
        (map.capacity() * 8).div_ceil(7).next_power_of_two()
    };
    crate::packed::allocation(buckets * (std::mem::size_of::<(K, V)>() + 1) + 16)
        + map.iter().map(|(k, v)| each(k, v)).sum::<usize>()
}
fn strings_set_bytes(set: &HashSet<String>) -> usize {
    let buckets = if set.capacity() == 0 {
        0
    } else {
        (set.capacity() * 8).div_ceil(7).next_power_of_two()
    };
    crate::packed::allocation(buckets * 25 + 16)
        + set
            .iter()
            .map(|k| crate::packed::allocation(k.capacity()))
            .sum::<usize>()
}
fn strings_bytes(v: &Vec<String>) -> usize {
    crate::packed::allocation(v.capacity() * size_of::<String>())
        + v.iter()
            .map(|k| crate::packed::allocation(k.capacity()))
            .sum::<usize>()
}
fn walk_bytes(walk: &Walk) -> usize {
    use crate::packed::allocation;
    let (order, children, reached) = walk;
    order.as_ref().map_or(0, strings_bytes)
        + map_bytes(children, |k, v| allocation(k.capacity()) + strings_bytes(v))
        + map_bytes(reached, |k, v| {
            allocation(k.capacity()) + allocation(v.capacity())
        })
}
fn list_of(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(crate) fn case_insensitive(resource: &Value) -> bool {
    resource["caseSensitive"] != true
}

/// A concept of the `user-assigned` range (`Indexed::has_user_assigned_codes`).
fn user_assigned(fact: &Value) -> bool {
    list(fact, "property")
        .iter()
        .any(|p| p["code"] == "user-assigned" && p["valueBoolean"] == true)
}

pub(crate) fn str_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(_) => field(v, "code").to_owned(),
        _ => v.to_string(),
    }
}
fn prop(code: &str, value: &str) -> Value {
    json!({"code":code,"valueCode":value})
}
fn properties(v: &mut Value) -> &mut Vec<Value> {
    if !v["property"].is_array() {
        v["property"] = json!([]);
    }
    v["property"].as_array_mut().unwrap()
}
pub(crate) fn inactive(v: &Value) -> bool {
    // (a code system resource's fact says it: `fact_from`, `known_values`)
    if let Some(inactive) = v["inactive"].as_bool() {
        return inactive;
    }
    list(v, "property").iter().any(|p| match field(p, "code") {
        "inactive" => p["valueBoolean"] == true || p["valueCode"] == "true",
        "status" => matches!(
            p["valueCode"]
                .as_str()
                .or_else(|| p["valueString"].as_str()),
            Some("inactive" | "retired")
        ),
        _ => false,
    }) || list(v, "extension").iter().any(|ext| {
        ext["url"] == "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status"
            && ext["valueCode"] == "withdrawn"
    })
}
/// The operators a filter on `notSelectable`, `status`, `inactive` or `deprecated` takes
/// (cs-cs.js KNOWN_PROPERTY_OPS).
pub(crate) const KNOWN_PROPERTY_OPS: [&str; 5] = ["=", "in", "not-in", "exists", "regex"];
/// A property's value as FHIRsmith reads it (library/utilities.js getValuePrimitive: the first
/// primitive value[x] in its type order), as text (JavaScript's String()).
fn js_primitive(p: &Value) -> Option<String> {
    const TYPES: [&str; 20] = [
        "valueString",
        "valueCode",
        "valueUri",
        "valueUrl",
        "valueCanonical",
        "valueBoolean",
        "valueInteger",
        "valueDecimal",
        "valueDate",
        "valueDateTime",
        "valueTime",
        "valueInstant",
        "valueId",
        "valueOid",
        "valueUuid",
        "valueMarkdown",
        "valueBase64Binary",
        "valuePositiveInt",
        "valueUnsignedInt",
        "valueInteger64",
    ];
    TYPES.iter().find_map(|t| match p.get(*t)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        v => Some(v.to_string()),
    })
}
/// Whether a dateTime has passed (`new Date(value) < new Date()`; a value JavaScript cannot
/// read has not).
fn date_passed(value: &str) -> bool {
    use chrono::{NaiveDate, NaiveDateTime};
    let now = crate::clock::utc_now();
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(value) {
        return t < now;
    }
    let naive = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M"))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .or_else(|_| NaiveDate::parse_from_str(&format!("{value}-01"), "%Y-%m-%d"))
                .or_else(|_| NaiveDate::parse_from_str(&format!("{value}-01-01"), "%Y-%m-%d"))
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        });
    naive.is_some_and(|t| t.and_utc() < now)
}
/// `notSelectable`, `status`, `inactive` and `deprecated` of a code system resource's concept
/// as FHIRsmith reads them (tx/cs/cs-cs.js `isStandardProperty`, `_isInactive`,
/// `_isDeprecated`, `getStatus`; core's CodeSystemUtilities), given the resource's property
/// definitions. A property is one of the standard ones when it is declared with the standard
/// uri, whatever its code, or, not declared with a uri of its own, by its code.
pub(crate) fn known_values(definitions: &[Value], fact: &Value) -> KnownValues {
    const STANDARD: &str = "http://hl7.org/fhir/concept-properties#";
    let standard = |code: &str, name: &str, aliases: &[&str]| {
        if code.is_empty() {
            return false;
        }
        match definitions
            .iter()
            .find(|d| field(d, "code") == code)
            .map(|d| field(d, "uri"))
            .filter(|uri| !uri.is_empty())
        {
            Some(uri) => uri.strip_prefix(STANDARD) == Some(name),
            None => code == name || aliases.contains(&code),
        }
    };
    let props = list(fact, "property");
    let standards_status = list(fact, "extension")
        .iter()
        .find(|e| {
            field(e, "url")
                == "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status"
        })
        .and_then(|e| {
            e["valueCode"]
                .as_str()
                .or_else(|| e["valueString"].as_str())
                .filter(|v| !v.is_empty())
        })
        .map(str::to_ascii_lowercase);
    let is_true = |p: &Value| p["valueBoolean"] == true || p["valueCode"] == "true";
    let is_inactive = |ignore_status: bool| {
        standards_status.as_deref() == Some("withdrawn")
            || props.iter().any(|p| {
                let code = field(p, "code");
                (standard(code, "inactive", &[]) && is_true(p))
                    || (!ignore_status
                        && standard(code, "status", &[])
                        && matches!(js_primitive(p).as_deref(), Some("inactive" | "retired")))
            })
    };
    let is_deprecated = |ignore_status: bool| {
        props.iter().any(|p| {
            let code = field(p, "code");
            (!ignore_status
                && standard(code, "status", &[])
                && js_primitive(p).as_deref() == Some("deprecated"))
                || ((standard(code, "deprecationDate", &[]) || standard(code, "deprecated", &[]))
                    && (p["valueDateTime"].as_str().is_some_and(date_passed)
                        || p["valueBoolean"] == true))
        }) || standards_status.as_deref() == Some("deprecated")
    };
    let not_selectable = props
        .iter()
        .find(|p| {
            standard(
                field(p, "code"),
                "notSelectable",
                &["abstract", "not-selectable"],
            )
        })
        .and_then(js_primitive);
    let status = match standards_status.as_deref() {
        Some(ss @ ("deprecated" | "withdrawn")) => Some(ss.to_owned()),
        _ => props
            .iter()
            .filter(|p| standard(field(p, "code"), "status", &[]))
            .find_map(|p| js_primitive(p).filter(|v| !v.is_empty()))
            .or_else(|| {
                props
                    .iter()
                    .any(|p| {
                        field(p, "code") == "retired"
                            && (p["valueBoolean"] == true
                                || js_primitive(p).as_deref() == Some("true"))
                    })
                    .then(|| "retired".to_owned())
            })
            .or_else(|| is_inactive(true).then(|| "inactive".to_owned()))
            .or_else(|| is_deprecated(true).then(|| "deprecated".to_owned()))
            .or(standards_status.clone()),
    };
    KnownValues {
        not_selectable,
        status,
        inactive: is_inactive(false),
        deprecated: is_deprecated(false),
    }
}
pub(crate) fn values<'a>(v: &'a Value, key: &'a str) -> impl Iterator<Item = &'a Value> {
    list(v, "property")
        .iter()
        .filter(move |p| field(p, "code") == key)
        .filter_map(primitive)
}

/// What a resource is, as its `resourceType`, `url`, `version` and `content` say (each when
/// it is a string): read once from the resource, which does not change once indexed.
#[derive(Debug, Default)]
pub(crate) struct Ident {
    pub kind: Option<String>,
    pub url: Option<String>,
    pub version: Option<String>,
    pub content: Option<String>,
}

impl Indexed {
    /// Prime the same negative result as unknown_modifier() for an immutable
    /// stored system. The caller must have verified the source digest against
    /// a prepared scan of the entire system, including all nested concepts.
    pub fn install_modifier_free_scan(&self) {
        if self.stored.is_some() {
            let _ = self.unknown_modifier.set(None);
        }
    }

    /// `Ident` of the resource.
    pub(crate) fn ident(&self) -> &Ident {
        self.ident.get_or_init(|| {
            let text = |key: &str| self.resource[key].as_str().map(str::to_owned);
            Ident {
                kind: text("resourceType"),
                url: text("url"),
                version: text("version"),
                content: text("content"),
            }
        })
    }
    /// Internal identity for REST and durable session bindings. URL-less ConceptMaps can
    /// be addressed by logical id; a completely anonymous inline map is content-addressed.
    pub fn binding_key(resource: &Value) -> std::borrow::Cow<'_, str> {
        let url = field(resource, "url");
        if !url.is_empty() || resource["resourceType"] != "ConceptMap" {
            return url.into();
        }
        let id = field(resource, "id");
        if !id.is_empty() {
            return format!("\0id:{id}").into();
        }
        use sha2::{Digest, Sha256};
        format!(
            "\0sha256:{:x}",
            Sha256::digest(serde_json::to_vec(resource).unwrap())
        )
        .into()
    }

    pub fn installed(r: Value, dir: Option<&std::path::Path>) -> Result<Self, TxError> {
        Self::installed_from_file(r, dir, None, None)
    }
    /// `installed`, for a resource that was the whole content of a file (`source`) whose
    /// bytes have SHA-256 `file_digest`: a supplement put in a store is linked to those
    /// bytes, so that a later start finds the store without parsing the file
    /// (`LayerStore::linked`); a ValueSet's expansion rows are left in the file.
    pub fn installed_from_file(
        mut r: Value,
        dir: Option<&std::path::Path>,
        file_digest: Option<&[u8; 32]>,
        source: Option<&SourceFile>,
    ) -> Result<Self, TxError> {
        if let Some(dir) = dir
            && r["supplements"].is_string()
            && list(&r, "concept").len() >= 1024
        {
            let store = crate::layer_store::LayerStore::open(dir, &r)?;
            drop(r);
            if let Some(file_digest) = file_digest
                && let Err(e) = store.link(dir, file_digest)
            {
                eprintln!("{}", e.message);
            }
            Self::from_store(store)
        } else if let Some(settings) = crate::package_store::settings()
            && crate::package_store::qualifies(&r, settings.min_concepts)
        {
            let store = crate::package_store::PackageStore::open_owned(&settings.dir, r)?;
            if let Some(file_digest) = file_digest
                && let Err(e) = store.link(&settings.dir, file_digest)
            {
                eprintln!("{}", e.message);
            }
            Self::from_package_store(store)
        } else {
            let stored_contains = detach_stored_contains(&mut r, source);
            if r["resourceType"] != "ValueSet" {
                // (a ValueSet keeps its compose as text: `defer_compose`)
                compact(&mut r);
            }
            let mut index = Self::new(r).with_facts();
            index.stored_contains = stored_contains;
            if index.resource["resourceType"] == "ValueSet" {
                index.defer_compose();
            }
            Ok(index)
        }
    }
    /// The supplement whose store was linked (`installed_from_file`) to a file with these
    /// bytes (SHA-256 `file_digest`), without parsing the file; `None` when there is none.
    pub fn linked_supplement(
        dir: &std::path::Path,
        file_digest: &[u8; 32],
    ) -> Result<Option<Self>, TxError> {
        crate::layer_store::LayerStore::linked(dir, file_digest)?
            .map(Self::from_store)
            .transpose()
    }
    /// A supplement held in a store: only its metadata, declared properties and name
    /// languages are kept in memory; concepts, property values and names are read from
    /// the store as requests need them.
    pub(crate) fn from_store(store: crate::layer_store::LayerStore) -> Result<Self, TxError> {
        let (resource, languages) = store.metadata()?;
        let mut metadata = Self::new_lazy(resource);
        let concepts = metadata.concept_index.get_mut().unwrap();
        concepts.text_languages = OnceLock::from(languages);
        concepts.declared_base.extend(store.property_names()?);
        metadata.disk = Some(Box::new(store));
        Ok(metadata)
    }
    /// A code system resource held in a package store: only its metadata, declared and
    /// used property codes and name languages are kept in memory; its concepts, hierarchy,
    /// property values and names are read from the store as requests need them.
    pub(crate) fn from_package_store(
        store: crate::package_store::PackageStore,
    ) -> Result<Self, TxError> {
        let header = store.header()?;
        Ok(Self::from_package_header(store, header))
    }

    pub(crate) fn from_package_header(
        store: crate::package_store::PackageStore,
        header: crate::package_store::Header,
    ) -> Self {
        let mut metadata = Self::new_lazy(header.resource);
        let concepts = metadata.concept_index.get_mut().unwrap();
        concepts.text_languages = OnceLock::from(header.languages);
        concepts.declared_base.extend(header.declared);
        metadata.stored = Some(Box::new(crate::package_store::Stored::new(store)));
        metadata
    }
    /// The code system resource stored for a file whose bytes have SHA-256 `file_digest`
    /// (`installed_from_file` links them), without parsing the file; `None` when there is
    /// none or no package store is configured.
    pub fn linked_package_code_system(file_digest: &[u8; 32]) -> Result<Option<Self>, TxError> {
        let Some(settings) = crate::package_store::settings() else {
            return Ok(None);
        };
        crate::package_store::PackageStore::linked(&settings.dir, file_digest)?
            .map(Self::from_package_store)
            .transpose()
    }
    /// Keep an installed ValueSet's compose only as text (`definition`): the metadata in
    /// Record the FHIR package a resource was loaded from (see `Catalog` THO precedence).
    pub fn from_package(self, name: Option<&str>) -> Self {
        self.from_shared_package(name.map(Arc::from))
    }

    /// As `from_package`, sharing the name across every resource of one input.
    pub fn from_shared_package(mut self, name: Option<Arc<str>>) -> Self {
        self.source_package = name;
        self
    }
    /// The FHIR package this resource was loaded from, if any.
    pub fn source_package(&self) -> Option<Arc<str>> {
        self.source_package.clone()
    }
    pub(crate) fn reserved_fact(&self, code: &str) -> Option<Value> {
        let display = self
            .concept_index()
            .reserved
            .iter()
            .find(|(re, _)| re.is_match(code))
            .map(|(_, d)| d.as_str())
            .or_else(|| {
                if self.resource["url"] != "urn:iso:std:iso:3166" {
                    return None;
                }
                let b = code.as_bytes();
                (b.len() == 2
                    && b.iter().all(u8::is_ascii_uppercase)
                    && (code == "AA"
                        || code == "ZZ"
                        || ("QM"..="QZ").contains(&code)
                        || b[0] == b'X'))
                    .then_some("User-assigned")
            })?;
        Some(json!({"code":code,"display":display,"_extensionDisplay":"placeholder"}))
    }

    /// Internal package placeholder for point lookups. Full reads still use the original definition.
    pub fn deferred(
        metadata: Value,
        load: impl Fn() -> Option<Arc<Self>> + Send + Sync + 'static,
    ) -> Self {
        let mut idx = Self::with_resource(metadata);
        idx.deferred = Some(Box::new(Deferred {
            load: Box::new(load),
            loaded: OnceLock::new(),
        }));
        idx
    }
    /// A failed read poisons the calling pack. Never publish a partial row.
    pub fn hydrated(self: &Arc<Self>) -> Option<&Arc<Self>> {
        match &self.deferred {
            None => Some(self),
            Some(d) => d.loaded.get_or_init(|| (d.load)()).as_ref(),
        }
    }
    pub fn listed_header(&self) -> Option<Value> {
        self.listed.as_ref()?;
        let mut stub = self.resource.clone();
        if let Some(obj) = stub.as_object_mut() {
            obj.remove("compose");
            obj.remove("expansion");
        }
        Some(stub)
    }
    /// The index of a resource, its concepts walked on first use (`walked`).
    pub fn new_lazy(resource: Value) -> Self {
        let mut index = Self::with_resource(resource);
        index.concept_index = OnceLock::from(Box::new(ConceptIndex::new(&index.resource)));
        index.compose_imports = if index.resource["resourceType"] == "ValueSet" {
            ["include", "exclude"]
                .iter()
                .flat_map(|part| list(&index.resource["compose"], part))
                .flat_map(|clause| list(clause, "valueSet"))
                .filter_map(Value::as_str)
                .map(|imported| imported.split('|').next().unwrap_or(imported).to_owned())
                .collect()
        } else {
            Vec::new()
        };
        index.costly_compose = index.resource["resourceType"] == "ValueSet"
            && crate::catalog::costly_compose(&index.resource);
        index.include_systems = include_systems(&index.resource);
        index
    }

    fn with_resource(resource: Value) -> Self {
        Self {
            disk: None,
            source_package: None,
            definition: None,
            parsed: Default::default(),
            summarized: false,
            stored_contains: None,
            deferred: None,
            listed: None,
            compose_imports: Vec::new(),
            costly_compose: false,
            include_systems: Vec::new(),
            concept_index: OnceLock::new(),
            stored: None,
            ident: OnceLock::new(),
            content_digest: OnceLock::new(),
            packed: None,
            held: Default::default(),
            resource_bytes: OnceLock::new(),
            unknown_modifier: OnceLock::new(),
            resource,
        }
    }
    /// The first element of the whole resource (concepts, compose and stored expansion
    /// included) with a modifier extension the server does not understand
    /// (`crate::modifiers`), found once: FHIRsmith walks a resource once and remembers it
    /// (tx/library/extensions.js `checkNoModifiersAnywhere`).
    pub(crate) fn unknown_modifier(&self) -> Option<&crate::modifiers::Finding> {
        self.unknown_modifier
            .get_or_init(|| {
                let kind = self.resource["resourceType"].as_str().unwrap_or("");
                let known = crate::modifiers::known_for(kind);
                // (a stored code system is read whole only when its text has one)
                if let Some(stored) = &self.stored {
                    let text = stored.source_text().ok()?;
                    if !text.contains("\"modifierExtension\"") {
                        return None;
                    }
                    let whole = serde_json::from_str(&text).ok()?;
                    return crate::modifiers::find(&whole, known).map(Box::new);
                }
                self.with_whole_resource(|whole| crate::modifiers::find(whole, known))
                    .map(Box::new)
            })
            .as_deref()
    }
    fn concept_index(&self) -> &ConceptIndex {
        self.concept_index
            .get_or_init(|| Box::new(ConceptIndex::new(&self.resource)))
    }

    pub(crate) fn has_reserved(&self) -> bool {
        !self.concept_index().reserved.is_empty()
    }

    pub(crate) fn listed_displays(&self, code: &str) -> Option<&Vec<String>> {
        self.concept_index.get()?.listed_displays.get(code)
    }
    /// The primary languages of its concept names (displays in the resource's own
    /// language, or English, and designations).
    pub(crate) fn text_languages(&self) -> &HashSet<String> {
        self.concept_index()
            .text_languages
            .get_or_init(|| text_languages(&self.resource))
    }
    /// The property codes the resource declares and those its concepts use.
    pub fn declared(&self) -> &HashSet<String> {
        if self.stored.is_some() {
            &self.concept_index().declared_base
        } else {
            &self.walked().declared
        }
    }
    /// `new_lazy` with its concepts walked now.
    pub fn new(resource: Value) -> Self {
        let idx = Self::new_lazy(resource);
        idx.walked();
        idx
    }
    /// `new` for a resource a client supplies, which the server keeps while it is used
    /// again: a code system's concepts, once walked, are kept as text (`crate::packed`), not
    /// as a tree, and what it holds is counted (`held_bytes`).
    pub fn upload(resource: Value) -> Self {
        let mut index = Self::new(resource);
        if crate::packed::packable(&index.resource) {
            index.pack();
        } else if index.resource["resourceType"] == "ValueSet"
            && crate::packed::value_bytes(&index.resource["compose"]) >= DEFERRED_COMPOSE_BYTES
        {
            // (as an installed value set keeps it: parsed while a request reads it, the
            // most recently used kept parsed, `parsed_definition`)
            index.defer_compose();
        }
        index.count_upload()
    }

    /// Only plain string fields are allowed in the detached array. All property
    /// declarations and possible modifiers therefore live in the header.
    pub(crate) fn upload_flat(flat: crate::json_parse::FlatUpload<'_>) -> Self {
        let mut index = Self::new(flat.header);
        let flat = flat.concepts;
        index.unknown_modifier();
        let ci = index.concept_index.get_mut().expect("initialized by new");
        let walked = ci.walked.get_mut().expect("walked by new");
        let concepts = ci.concepts.get_mut().expect("walked by new");
        concepts.reserve(flat.codes.len());
        walked.concept_nodes.reserve(flat.codes.len());
        let supplement = index.resource["content"] == "supplement";
        for (at, code) in flat.codes.iter().enumerate() {
            walked.record(concepts, code, at as u32, supplement);
        }
        concepts.set_positions(
            case_insensitive(&index.resource),
            index.resource["content"] == "complete",
        );
        concepts.nesting = vec![None; concepts.order.len()];
        ci.text_languages.get_or_init(|| {
            flat.has_display
                .then(|| language::default_language(&index.resource))
                .into_iter()
                .collect()
        });
        index.packed = Some(Box::new(flat.packed));
        index.count_upload()
    }

    fn count_upload(self) -> Self {
        let held = self.structure_bytes();
        self.held
            .fetch_add(held, std::sync::atomic::Ordering::Relaxed);
        self
    }
    /// Keep the concepts of a walked code system as text (`upload`).
    fn pack(&mut self) {
        // (what the lazy readers of the tree need that is not kept: made now)
        self.text_languages();
        // Check the original tree while it is still here. Waiting until the first
        // lookup would deserialize every packed concept just to scan for modifiers.
        // As before, only using the resource can report the finding.
        self.unknown_modifier();
        let Some(members) = self.resource.as_object_mut() else {
            return;
        };
        let Some(at) = members.keys().position(|k| k == "concept") else {
            return;
        };
        let concepts = members.shift_remove("concept").unwrap_or_default();
        let Some((packed, walked_nodes)) = crate::packed::Packed::new(list_of(&concepts), at)
        else {
            members.shift_insert(at, "concept".into(), concepts);
            return;
        };
        let walked = self
            .concept_index
            .get_mut()
            .and_then(|c| c.walked.get_mut())
            .expect("walked by new");
        debug_assert_eq!(walked.nodes.len(), walked_nodes.len());
        for node in &mut walked.concept_nodes {
            *node = walked_nodes[*node as usize];
        }
        walked.nodes = Vec::new();
        walked.facts = Vec::new();
        self.packed = Some(Box::new(packed));
        // (a large tree takes milliseconds to free: not on this request)
        crate::reclaim::later(concepts);
    }
    /// `built`, its bytes (`size`) counted as held by an upload's index (`held_bytes`).
    fn count_held<T>(&self, built: T, size: impl FnOnce(&T) -> usize) -> T {
        // (only an upload counts what it holds: `upload`)
        if self.held.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            self.held
                .fetch_add(size(&built), std::sync::atomic::Ordering::Relaxed);
        }
        built
    }
    /// Whether the concepts are kept as text (`upload`).
    pub(crate) fn is_packed(&self) -> bool {
        self.packed.is_some()
    }
    /// How deeply a packed code system's concepts nest (1: none has concepts).
    pub(crate) fn packed_depth(&self) -> Option<usize> {
        self.packed.as_ref().map(|p| p.depth)
    }
    /// An estimate of the bytes the tables walked from the resource hold (the resource itself
    /// is counted by `held_bytes`).
    fn structure_bytes(&self) -> usize {
        use crate::packed::{allocation, value_bytes};
        let mut total = std::mem::size_of::<Self>();
        if let Some(Definition::Text(text)) = &self.definition {
            total += allocation(text.len());
        }
        let Some(ci) = self.concept_index.get() else {
            return total;
        };
        total += std::mem::size_of::<ConceptIndex>()
            + strings_set_bytes(&ci.declared_base)
            + ci.text_languages.get().map_or(0, strings_set_bytes);
        if let Some(c) = ci.concepts.get() {
            total += strings_bytes(&c.order)
                + c.ordinals.bytes()
                + map_bytes(&c.positions, |k, _| allocation(k.capacity()))
                + map_bytes(&c.parents, |k, v| {
                    allocation(k.capacity()) + strings_bytes(v)
                })
                + map_bytes(&c.children, |_, v| strings_bytes(v))
                + allocation(c.nesting.capacity() * 8);
        }
        if let Some(w) = ci.walked.get() {
            total += allocation(w.nodes.capacity() * 8)
                + allocation(w.concept_nodes.capacity() * 4)
                + allocation(w.facts.capacity() * std::mem::size_of::<OnceLock<Arc<Value>>>())
                + strings_set_bytes(&w.abstract_codes)
                + strings_set_bytes(&w.declared)
                + map_bytes(&w.values, |k, v| {
                    allocation(k.capacity())
                        + map_bytes(v, |k, o| {
                            allocation(k.capacity()) + allocation(o.capacity() * 8)
                        })
                });
            // (facts made from a tree are kept: an index not packed counts them as made, at
            // the size of the nodes they are made of)
            if self.packed.is_none() {
                total += w
                    .facts
                    .iter()
                    .filter_map(OnceLock::get)
                    .map(|f| value_bytes(f) + 64)
                    .sum::<usize>();
            }
        }
        total
    }
    /// An estimate of the bytes this index holds for an upload: the resource, the tables
    /// made of it, and the facts and name index made so far. 0 for one not made by `upload`.
    pub fn held_bytes(&self) -> usize {
        let held = self.held.load(std::sync::atomic::Ordering::Relaxed);
        if held == 0 {
            return 0;
        }
        held + *self
            .resource_bytes
            .get_or_init(|| crate::packed::value_bytes(&self.resource))
            + self.packed.as_ref().map_or(0, |p| p.held_bytes())
    }
    /// The walk of the concepts (`Walked`, and the `Concepts` it makes), made on first use.
    fn walked(&self) -> &Walked {
        let c = self.concept_index();
        c.walked.get_or_init(|| {
            let (walked, concepts) = Self::walk_concepts(&self.resource, &c.declared_base);
            if self.stored.is_none() {
                let _ = c.concepts.set(Box::new(concepts));
            }
            Box::new(walked)
        })
    }
    fn walk_concepts(resource: &Value, declared: &HashSet<String>) -> (Walked, Concepts) {
        let mut idx = Walked {
            declared: declared.clone(),
            ..Walked::default()
        };
        let mut c = Concepts::default();
        // (by ordinal: the node its first occurrence is nested in)
        let mut containers: Vec<Option<u32>> = vec![];
        let standard = "http://hl7.org/fhir/concept-properties#notSelectable";
        let mut abstract_codes =
            std::collections::HashSet::from(["notSelectable", "not-selectable", "abstract"]);
        for property in list(resource, "property") {
            let code = field(property, "code");
            match field(property, "uri") {
                "" => {}
                uri if uri == standard => {
                    abstract_codes.insert(code);
                }
                _ => {
                    abstract_codes.remove(code);
                }
            }
        }
        let case_insensitive = case_insensitive(resource);
        let complete = resource["content"] == "complete";
        // A concept's properties as its fact has them: its own, then `parent` for the
        // concept it is nested in when it does not name that one already (`build_fact`).
        fn with_nesting<'a>(
            node: &'a Value,
            parent: Option<&'a str>,
        ) -> (&'a [Value], Option<Value>) {
            let nesting = parent
                .filter(|p| !values(node, "parent").any(|v| v == *p))
                .map(|p| prop("parent", p));
            (list(node, "property"), nesting)
        }
        // (sized for every node, a code repeated under another parent counted again)
        fn nodes(concepts: &[Value]) -> usize {
            let mut total = 0usize;
            let mut stack: Vec<&[Value]> = vec![concepts];
            while let Some(slice) = stack.pop() {
                total += slice.len();
                for c in slice {
                    let children = list(c, "concept");
                    if !children.is_empty() {
                        stack.push(children);
                    }
                }
            }
            total
        }
        let count = nodes(list(resource, "concept"));
        c.reserve(count);
        idx.nodes.reserve(count);
        idx.concept_nodes.reserve(count);
        containers.reserve(count);
        // (the node of each entry of `idx.nodes`, as walked: `node_in` would find each from the
        // top, through each node it is nested in)
        let mut node_values: Vec<&Value> = Vec::with_capacity(count);
        // The values of each property its concepts have, by property in the order first met.
        let mut by_property: Vec<(String, HashMap<String, Vec<usize>>)> = Vec::new();
        let mut prop_index: HashMap<String, usize> = HashMap::new();
        // Only populated when a supplement has duplicate concept codes and an earlier ord is
        // revisited for a (property_idx, value, ord) triple, avoiding O(N^2) linear scans.
        let mut supp_seen: HashMap<(usize, String), HashSet<usize>> = HashMap::new();
        let is_supplement = resource["content"] == "supplement";
        let mut add_prop_value = |name: &str, v: &Value, ord: usize, dedup: bool, is_dup: bool| {
            let at = match prop_index.get(name) {
                Some(&at) => at,
                None => {
                    let at = by_property.len();
                    prop_index.insert(name.to_owned(), at);
                    by_property.push((name.to_owned(), HashMap::new()));
                    at
                }
            };
            let by_value = &mut by_property[at].1;
            let value: std::borrow::Cow<'_, str> = match v {
                Value::String(s) => s.as_str().into(),
                Value::Object(_) => field(v, "code").into(),
                _ => v.to_string().into(),
            };
            match by_value.get_mut(value.as_ref()) {
                Some(ords) => {
                    if !dedup || (!is_dup && ords.last().is_none_or(|&last| last < ord)) {
                        ords.push(ord);
                    } else if ords.last() != Some(&ord) {
                        let key = (at, value.into_owned());
                        let seen = supp_seen
                            .entry(key)
                            .or_insert_with(|| ords.iter().copied().collect());
                        if seen.insert(ord) {
                            ords.push(ord);
                        }
                    }
                }
                None => {
                    by_value.insert(value.into_owned(), vec![ord]);
                }
            }
        };
        // All nesting edges `(child_ord, parent_code)` in pre-order across every occurrence.
        let mut nested_edges: Vec<(usize, &str)> = Vec::new();
        // (node, the code of the node it is nested in, that node, position there)
        let mut pending: Vec<(&Value, Option<&str>, Option<u32>, u32)> = list(resource, "concept")
            .iter()
            .enumerate()
            .rev()
            .map(|(i, c)| (c, None, None, i as u32))
            .collect();
        while let Some((node, parent, container, position)) = pending.pop() {
            let code = field(node, "code");
            if code.is_empty() {
                continue;
            }
            let at = idx.nodes.len() as u32;
            idx.nodes.push((container, position));
            node_values.push(node);
            pending.extend(
                list(node, "concept")
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(i, c)| (c, Some(code), Some(at), i as u32)),
            );
            let (ord, is_dup) = idx.record(&mut c, code, at, is_supplement);
            if is_dup {
                containers[ord] = container;
            } else {
                containers.push(container);
            }
            if let Some(parent) = parent {
                nested_edges.push((ord, parent));
            }
            if is_supplement {
                // tx/workers/supplement-filters.js `SupplementPropertyFilter.#scan` scans every
                // concept entry in a supplement, accumulating property values across duplicate codes.
                let (own, nesting) = with_nesting(node, parent);
                for p in own.iter().chain(nesting.as_ref()) {
                    let name = field(p, "code");
                    if let Some(v) = primitive(p) {
                        add_prop_value(name, v, ord, true, is_dup);
                    }
                }
            }
        }
        if !is_supplement {
            for (ord, _) in c.order.iter().enumerate() {
                let (at, container) = (idx.concept_nodes[ord], containers[ord]);
                let node = node_values[at as usize];
                let parent = container.map(|n| field(node_values[n as usize], "code"));
                let (own, nesting) = with_nesting(node, parent);
                for p in own.iter().chain(nesting.as_ref()) {
                    let name = field(p, "code");
                    if let Some(v) = primitive(p) {
                        add_prop_value(name, v, ord, false, false);
                    }
                }
            }
        }
        drop(add_prop_value);
        for (name, by_value) in by_property {
            if !idx.declared.contains(&name) {
                idx.declared.insert(name.clone());
            }
            idx.values.insert(name, by_value);
        }
        c.set_positions(case_insensitive, complete);
        let mut parent_props: HashSet<&str> = HashSet::from(["parent", "subsumedBy"]);
        let mut child_props: HashSet<&str> = HashSet::from(["child"]);
        for p in list(resource, "property") {
            match field(p, "uri") {
                "http://hl7.org/fhir/concept-properties#parent" => {
                    parent_props.insert(field(p, "code"));
                }
                "http://hl7.org/fhir/concept-properties#child" => {
                    child_props.insert(field(p, "code"));
                }
                _ => {}
            }
        }
        // Auxiliary O(1) edge-dedup sets so star graphs with thousands of children stay linear.
        let mut seen_parents: HashSet<(String, String)> = HashSet::new();
        let mut seen_children: HashSet<(usize, String)> = HashSet::new();
        // Pass 2 (tx/library/codesystem.js `_buildHierarchyMaps`): parent/child properties across
        // every concept node in pre-order come before nested hierarchy edges.
        for node in &node_values {
            let code = field(node, "code");
            for p in list(node, "property") {
                let name = field(p, "code");
                let raw = match p.get("valueCode").and_then(Value::as_str) {
                    Some(v) => v,
                    None => continue,
                };
                let target = if case_insensitive {
                    c.positions
                        .get(&raw.to_lowercase())
                        .and_then(|i| c.order.get(*i))
                        .map(String::as_str)
                        .unwrap_or(raw)
                } else {
                    raw
                };
                let (child, parent) = if parent_props.contains(name) {
                    (code, target)
                } else if child_props.contains(name) {
                    (target, code)
                } else {
                    continue;
                };
                if c.has(child) && c.has(parent) {
                    if seen_parents.insert((child.to_owned(), parent.to_owned())) {
                        c.parents
                            .entry(child.into())
                            .or_default()
                            .push(parent.into());
                    }
                    if let Some(p_ord) = c.ordinal(parent)
                        && seen_children.insert((p_ord, child.to_owned()))
                    {
                        c.children.entry(p_ord).or_default().push(child.to_owned());
                    }
                } else if name == "parent"
                    && seen_parents.insert((child.to_owned(), parent.to_owned()))
                {
                    c.parents
                        .entry(child.into())
                        .or_default()
                        .push(parent.into());
                }
            }
        }
        // Pass 3 (tx/library/codesystem.js `_buildNestedHierarchySteps`): nested concept edges.
        for (child_ord, parent) in nested_edges {
            let child = c.order[child_ord].clone();
            if seen_parents.insert((child.clone(), parent.to_owned())) {
                c.parents
                    .entry(child.clone())
                    .or_default()
                    .push(parent.into());
            }
            if let Some(p_ord) = c.ordinal(parent)
                && seen_children.insert((p_ord, child.clone()))
            {
                c.children.entry(p_ord).or_default().push(child);
            }
        }
        c.nesting = containers
            .iter()
            .map(|n| {
                n.and_then(|n| {
                    c.ordinal(field(node_values[n as usize], "code"))
                        .map(|o| o as u32)
                })
            })
            .collect();
        idx.abstract_codes = abstract_codes.into_iter().map(str::to_owned).collect();
        idx.facts = std::iter::repeat_with(OnceLock::new)
            .take(c.order.len())
            .collect();
        (idx, c)
    }
    /// Node `at` of `nodes` (see `Indexed::nodes`) in `resource`.
    fn node_in<'a>(resource: &'a Value, nodes: &[(Option<u32>, u32)], mut at: u32) -> &'a Value {
        let mut path = Vec::new();
        loop {
            let (container, position) = nodes[at as usize];
            path.push(position);
            match container {
                Some(c) => at = c,
                None => break,
            }
        }
        let mut current = resource;
        for position in path.into_iter().rev() {
            current = &list(current, "concept")[position as usize];
        }
        current
    }
    fn node_at(&self, at: u32) -> std::borrow::Cow<'_, Value> {
        let walked = self.walked();
        match &self.packed {
            Some(packed) => std::borrow::Cow::Owned(packed.node(at)),
            None => std::borrow::Cow::Borrowed(Self::node_in(&self.resource, &walked.nodes, at)),
        }
    }
    /// The winning occurrence of the concept of ordinal `ord` in the resource in memory.
    pub(crate) fn node_of(&self, ord: usize) -> std::borrow::Cow<'_, Value> {
        let at = self.walked().concept_nodes[ord];
        self.node_at(at)
    }
    /// `fhirsmith_walk` with the children it walks and where it reached each concept from;
    /// None when no property carries the hierarchy.
    pub(crate) fn walk_details(&self) -> Option<&Walk> {
        self.fhirsmith_walk();
        self.concept_index().walk.get()?.as_deref()
    }
    /// The concept of ordinal `ord` as a fact (`fact_of`), from the resource in memory.
    /// The fact of ordinal `ord` made afresh, not kept (an importer writing each once).
    pub(crate) fn uncached_fact(&self, ord: usize) -> Value {
        self.build_fact(ord)
    }
    fn build_fact(&self, ord: usize) -> Value {
        let mut fact = match self.node_of(ord) {
            std::borrow::Cow::Borrowed(node) => self.fact_of(ord, node),
            std::borrow::Cow::Owned(mut node) => {
                // (a packed node has no `concept` array; anything else of that name goes)
                if let Some(members) = node.as_object_mut() {
                    members.shift_remove("concept");
                }
                self.fact_from(ord, node)
            }
        };
        if let Some(earlier_nodes) = self.walked().duplicate_supp_nodes.get(&ord) {
            for &earlier in earlier_nodes {
                let node = self.node_at(earlier);
                for p in list(&node, "property") {
                    let mut extra = p.clone();
                    extra["_filterOnly"] = Value::Bool(true);
                    properties(&mut fact).push(extra);
                }
            }
        }
        fact
    }
    /// The concept of ordinal `ord`, whose first occurrence is `node`, as a fact: its own
    /// elements without its nested concepts, designations in the resource's language when
    /// they name none, `parent` for the concept it is nested in, `abstract`, `inactive`, and
    /// `child` for the concepts that name it as their parent. The same for a resource in
    /// memory and one in a package store (whose nodes are stored as written).
    pub(crate) fn fact_of(&self, ord: usize, node: &Value) -> Value {
        self.fact_from(
            ord,
            Value::Object(
                node.as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| k.as_str() != "concept")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
        )
    }
    pub(crate) fn has_concepts(&self) -> bool {
        self.concept_index().concepts.get().is_some()
    }
    /// `fact_of` for a node already without its nested concepts, taken as it is.
    pub(crate) fn fact_from(&self, ord: usize, fact: Value) -> Value {
        let c = self.c();
        let parent = c
            .nesting
            .get(ord)
            .copied()
            .flatten()
            .and_then(|n| c.order.get(n as usize))
            .map(String::as_str);
        self.enrich_fact(
            fact,
            parent,
            c.children.get(&ord).map_or(&[], Vec::as_slice),
        )
    }
    pub(crate) fn enrich_fact(
        &self,
        mut fact: Value,
        parent: Option<&str>,
        kids: &[String],
    ) -> Value {
        if let Some(language) = self.resource["language"].as_str()
            && let Some(names) = fact.get_mut("designation").and_then(Value::as_array_mut)
        {
            for name in names {
                if name["language"].is_null() {
                    name["language"] = language.into();
                }
            }
        }
        if let Some(p) = parent
            && !values(&fact, "parent").any(|v| v == p)
        {
            let mut parent = prop("parent", p);
            // the concept's place in the hierarchy, not one of its own properties
            parent["_hierarchy"] = true.into();
            properties(&mut fact).push(parent);
        }
        let abstract_codes = &self.walked().abstract_codes;
        if let Some(property) = list(&fact, "property")
            .iter()
            .find(|p| abstract_codes.contains(field(p, "code")))
        {
            fact["abstract"] = json!(property["valueBoolean"] == true);
        } else if !abstract_codes.contains("notSelectable")
            && list(&fact, "property")
                .iter()
                .any(|p| p["code"] == "notSelectable")
        {
            fact["abstract"] = false.into();
        }
        let known = self.known_values(&fact);
        fact["inactive"] = json!(known.inactive);
        // (what a validation reports of it: cs-cs.js getStatus)
        fact["_status"] = json!(known.status);
        fact["_deprecated"] = json!(known.deprecated);
        if !kids.is_empty() {
            // Snapshot the concept's own `child` property values once so checking shadows
            // across thousands of derived children is O(1) instead of O(N^2).
            let own_children: HashSet<String> = values(&fact, "child")
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let props = properties(&mut fact);
            props.reserve(kids.len());
            for ch in kids {
                // a `child` property of the concept's own does not hide the hierarchy's
                // (cs-cs.js extendLookup lists both); an expansion shows it once
                let shadow = own_children.contains(ch.as_str());
                let mut child = prop("child", ch);
                // derived from the hierarchy: not one of the concept's own properties
                child["_derived"] = true.into();
                if shadow {
                    child["_shadow"] = true.into();
                }
                props.push(child);
            }
        }
        fact
    }
    /// Every fact built now, as an installed resource has them at start: a resource
    /// sent with a request builds only the facts it reads.
    pub fn with_facts(mut self) -> Self {
        if self.stored.is_some() || self.packed.is_some() {
            return self;
        }
        for ord in 0..self.order().len() {
            self.fact_at(ord);
        }
        let walked = self
            .concept_index
            .get_mut()
            .unwrap()
            .walked
            .get_mut()
            .expect("walked by fact_at");
        for fact in walked.facts.iter_mut().filter_map(OnceLock::get_mut) {
            if let Some(fact) = Arc::get_mut(fact) {
                compact(fact);
            }
        }
        self
    }
    /// The concepts' codes, ordinals and hierarchy.
    pub(crate) fn c(&self) -> &Concepts {
        if self.stored.is_none() {
            self.walked();
        }
        self.concept_index().concepts.get_or_init(|| {
            Box::new(match &self.stored {
                Some(stored) => stored.concepts(&self.resource),
                None => Concepts::default(),
            })
        })
    }
    /// The codes in traversal order (first occurrences), by ordinal.
    pub fn order(&self) -> &[String] {
        &self.c().order
    }
    /// The parents the hierarchy gives a concept, in the order FHIRsmith finds them.
    pub fn parents_of(&self, code: &str) -> Option<&Vec<String>> {
        self.c().parents.get(code)
    }
    /// The children the hierarchy gives a concept, in traversal order.
    pub(crate) fn children_of(&self, code: &str) -> Option<&Vec<String>> {
        let ord = self.c().ordinal(code)?;
        self.c().children.get(&ord)
    }
    /// Whether this code system defines or carries a concept hierarchy.
    pub(crate) fn has_hierarchy(&self) -> bool {
        !field(&self.resource, "hierarchyMeaning").is_empty()
            || !self.c().parents.is_empty()
            || !self.c().children.is_empty()
    }
    /// The declared `CodeSystem.property.type` of `key`, if declared.
    pub(crate) fn property_type(&self, key: &str) -> Option<&str> {
        list(&self.resource, "property")
            .iter()
            .find(|p| field(p, "code") == key)
            .map(|p| field(p, "type"))
            .filter(|t| !t.is_empty())
    }
    /// Whether this code system understands property `key` for VCL `of` or set-valued `in`/`not-in`.
    pub(crate) fn understands_ext_prop(&self, key: &str) -> bool {
        if list(&self.resource, "property")
            .iter()
            .any(|p| field(p, "code") == key)
        {
            return true;
        }
        if matches!(key, "notSelectable" | "status" | "inactive" | "deprecated") {
            return true;
        }
        matches!(key, "parent" | "child") && self.has_hierarchy()
    }
    /// The concept of ordinal `ord` (a position in `order`).
    pub(crate) fn fact_at(&self, ord: usize) -> Option<Arc<Value>> {
        if let Some(stored) = &self.stored {
            return stored.fact(self, ord);
        }
        if let Some(packed) = &self.packed {
            if ord >= self.order().len() {
                return None;
            }
            return Some(packed.fact(ord, || self.build_fact(ord)));
        }
        Some(
            self.walked()
                .facts
                .get(ord)?
                .get_or_init(|| Arc::new(self.build_fact(ord)))
                .clone(),
        )
    }
    /// Read these concepts' facts ahead of a loop over them: for a stored resource, one read
    /// of the store for those not kept; nothing for a resource in memory.
    pub(crate) fn prefetch(&self, ords: &[usize]) {
        if let Some(stored) = &self.stored {
            stored.prefetch(self, ords);
        }
    }
    /// Read what a stored code system keeps in memory (codes, hierarchy, which concepts
    /// are active) now rather than on its first use.
    pub fn warm(&self) {
        if self.stored.is_some() {
            self.c();
            let _ = self.active_as_written(self.order().first().map_or("", String::as_str));
        }
    }
    /// `prefetch` by code (codes that are not concepts are passed over).
    pub(crate) fn prefetch_codes(&self, codes: &[String]) {
        if self.stored.is_some() && codes.len() > 1 {
            let c = self.c();
            let ords: Vec<usize> = codes.iter().filter_map(|code| c.ordinal(code)).collect();
            self.prefetch(&ords);
        }
    }
    /// For a code system in a package store, when every one of `filters` is one `matches`
    /// decides by the values of a declared property (`=`, `in`, `exists = true`, which it
    /// never refuses), the ordinals (in order) of the concepts with such a value of each: a
    /// superset of the concepts that pass. None for a resource in memory, or when a filter
    /// is of another kind.
    pub(crate) fn with_filter_values(&self, filters: &[Value]) -> Option<Vec<usize>> {
        // tx/cs/cs-cs.js `_handleConceptFilter` (`generalizes`): emits `[value, ...ancestors]`
        // in child-before-parent order (`codesystem.js` `getAncestors`), so expansion naturally
        // keeps them flat in that order instead of nesting under ancestors.
        if let Some(first) = filters.first()
            && matches!(field(first, "property"), "concept" | "code")
            && field(first, "op") == "generalizes"
        {
            let operand = field(first, "value");
            let Some(anchor) = self.code_as_written(operand) else {
                return (filters.len() == 1).then(Vec::new);
            };
            let c = self.c();
            let mut out = Vec::new();
            if let Some(ord) = c.ordinal(anchor) {
                out.push(ord);
            }
            let mut visited: HashSet<&str> = HashSet::from([anchor]);
            let mut stack: Vec<&str> = vec![anchor];
            while let Some(cur) = stack.pop() {
                for parent in c.parents.get(cur).into_iter().flatten() {
                    if visited.insert(parent.as_str()) {
                        if let Some(ord) = c.ordinal(parent) {
                            out.push(ord);
                        }
                        stack.push(parent.as_str());
                    }
                }
            }
            return Some(out);
        }
        let stored = self.stored.as_ref()?;
        let definitions = list(&self.resource, "property");
        let mut found: Option<BTreeSet<usize>> = None;
        for f in filters {
            let (key, op, operand) = (field(f, "property"), field(f, "op"), field(f, "value"));
            if matches!(
                key,
                "concept" | "code" | "notSelectable" | "status" | "inactive" | "deprecated"
            ) || !definitions.iter().any(|p| field(p, "code") == key)
            {
                return None;
            }
            let values: Option<Vec<&str>> = match op {
                "=" => Some(vec![operand]),
                "in" => Some(operand.split(',').map(str::trim).collect()),
                "exists" if operand == "true" => None,
                _ => return None,
            };
            let ords: BTreeSet<usize> = stored.ordinals_with_values(key, values.as_deref())?;
            found = Some(match found {
                None => ords,
                Some(before) => before.intersection(&ords).copied().collect(),
            });
        }
        found.map(|ords| ords.into_iter().collect())
    }
    /// Whether the concept with this code as written is not `inactive` (as its `fact`
    /// says); None for a code that is not one of the resource's as written.
    pub(crate) fn active_as_written(&self, code: &str) -> Option<bool> {
        let ord = self.c().ordinal(code)?;
        let flags = self
            .concept_index()
            .active_flags
            .get_or_init(|| match &self.stored {
                Some(stored) => stored.active_flags(),
                None => (0..self.c().order.len())
                    .map(|ord| self.fact_at(ord).is_some_and(|f| !inactive(&f)))
                    .collect(),
            });
        flags.get(ord).copied()
    }
    /// The code as the resource writes it (`fact(code)`'s code) without building the fact.
    pub(crate) fn code_as_written(&self, code: &str) -> Option<&str> {
        let c = self.c();
        let ord = match c.ordinal(code) {
            Some(ord) => ord,
            None => {
                if !case_insensitive(&self.resource) {
                    return None;
                }
                *c.positions.get(&code.to_lowercase())?
            }
        };
        c.order.get(ord).map(String::as_str)
    }
    pub fn fact(&self, code: &str) -> Option<Arc<Value>> {
        if let Some(store) = &self.stored
            && !self.has_concepts()
            && let Ok(hit) = store.point(code, case_insensitive(&self.resource))
        {
            return self.fact_at(hit?);
        }
        let c = self.c();
        match c.ordinal(code) {
            Some(ord) => self.fact_at(ord),
            None => {
                if !case_insensitive(&self.resource) {
                    return None;
                }
                let pos = *c.positions.get(&code.to_lowercase())?;
                self.fact_at(pos)
            }
        }
    }
    /// The codes in the order FHIRsmith lists a whole code system: a walk from the concepts
    /// without a parent down through their children, each concept once
    /// (tx/workers/expand.js includeCodeAndDescendants over tx/library/codesystem.js
    /// buildMaps). Children come from `parent` and `child` properties, by that code or by
    /// their declared standard URI, in the order the concepts and their properties are
    /// written, and then from nesting. It differs from `order` only when properties carry
    /// the hierarchy (v3-ActCode's `subsumedBy`). Concepts the walk does not reach follow in
    /// stored order. Computed on first use; nothing asks for it unless
    /// `fhirsmith_expansion_order` is on.
    pub(crate) fn fhirsmith_walk(&self) -> &[String] {
        self.concept_index()
            .walk
            .get_or_init(|| {
                match &self.stored {
                    Some(stored) => stored.walk(),
                    None => self.compute_walk(),
                }
                .map(|walk| self.count_held(Box::new(walk), |w| walk_bytes(w)))
            })
            .as_deref()
            .and_then(|(walk, _, _)| walk.as_ref())
            .unwrap_or(&self.c().order)
    }
    /// `fhirsmith_walk` worked out from the resource in memory (a package store keeps what
    /// its importer worked out this way).
    pub(crate) fn compute_walk(&self) -> Option<Walk> {
        // (a packed code system's tree, put back together for the walk)
        let whole = self.resource_with_concepts();
        let resource: &Value = &whole;
        {
            {
                let declared = |uri: &str| -> Vec<&str> {
                    list(resource, "property")
                        .iter()
                        .filter(|p| field(p, "uri") == uri)
                        .map(|p| field(p, "code"))
                        .collect()
                };
                let parent_props = declared("http://hl7.org/fhir/concept-properties#parent");
                let child_props = declared("http://hl7.org/fhir/concept-properties#child");
                let mut concepts: Vec<(&Value, Option<&str>)> = vec![];
                let mut pending: Vec<(&Value, Option<&str>)> = list(resource, "concept")
                    .iter()
                    .rev()
                    .map(|c| (c, None))
                    .collect();
                while let Some((node, parent)) = pending.pop() {
                    let code = field(node, "code");
                    if code.is_empty() {
                        continue;
                    }
                    pending.extend(list(node, "concept").iter().rev().map(|c| (c, Some(code))));
                    concepts.push((node, parent));
                }
                let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
                let mut seen_links: HashSet<(&str, &str)> = HashSet::new();
                let mut has_parent: HashSet<&str> = HashSet::new();
                fn link<'a>(
                    children: &mut HashMap<&'a str, Vec<&'a str>>,
                    seen_links: &mut HashSet<(&'a str, &'a str)>,
                    has_parent: &mut HashSet<&'a str>,
                    parent: &'a str,
                    child: &'a str,
                ) {
                    if seen_links.insert((parent, child)) {
                        children.entry(parent).or_default().push(child);
                    }
                    has_parent.insert(child);
                }
                for (node, _) in &concepts {
                    let code = field(node, "code");
                    for p in list(node, "property") {
                        let name = field(p, "code");
                        let Some(target) = p["valueCode"].as_str().filter(|v| !v.is_empty()) else {
                            continue;
                        };
                        if name == "parent" || parent_props.contains(&name) {
                            link(
                                &mut children,
                                &mut seen_links,
                                &mut has_parent,
                                target,
                                code,
                            );
                        } else if name == "child" || child_props.contains(&name) {
                            link(
                                &mut children,
                                &mut seen_links,
                                &mut has_parent,
                                code,
                                target,
                            );
                        }
                    }
                }
                if children.is_empty() && concepts.len() == self.c().order.len() {
                    return None;
                }
                for (node, parent) in &concepts {
                    if let Some(parent) = parent {
                        link(
                            &mut children,
                            &mut seen_links,
                            &mut has_parent,
                            parent,
                            field(node, "code"),
                        );
                    }
                }
                let mut seen: HashSet<&str> = HashSet::new();
                let mut walk = Vec::with_capacity(self.c().order.len());
                let mut reached = HashMap::new();
                let mut stack: Vec<(&str, Option<&str>)> = self
                    .c()
                    .order
                    .iter()
                    .rev()
                    .map(String::as_str)
                    .filter(|code| !has_parent.contains(code))
                    .map(|code| (code, None))
                    .collect();
                let mut revisited = false;
                while let Some((code, from)) = stack.pop() {
                    if !self.c().has(code) {
                        continue;
                    }
                    if !seen.insert(code) {
                        revisited = true;
                        continue;
                    }
                    walk.push(code.to_owned());
                    if let Some(from) = from {
                        reached.insert(code.to_owned(), from.to_owned());
                    }
                    if let Some(next) = children.get(code) {
                        stack.extend(next.iter().rev().map(|c| (*c, Some(code))));
                    }
                }
                let rest: Vec<String> = self
                    .c()
                    .order
                    .iter()
                    .filter(|code| !seen.contains(code.as_str()))
                    .cloned()
                    .collect();
                walk.extend(rest);
                let children = children
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v.into_iter().map(str::to_owned).collect()))
                    .collect();
                // a concept the walk comes to twice: FHIRsmith lists the expansion flat
                // (expand.js includeCodeAndDescendants: canBeHierarchy = false)
                if revisited {
                    reached.clear();
                }
                Some(((walk != self.c().order).then_some(walk), children, reached))
            }
        }
    }
    /// The concept `fhirsmith_walk` reached `code` from, when properties carry the hierarchy:
    /// FHIRsmith lists a whole code system from its roots down `getChildren`, each concept
    /// once, under the first parent the walk comes through (tx/workers/expand.js
    /// includeCodeAndDescendants). None: no property carries the hierarchy (the concept tree
    /// is the walk), or the code is a root.
    pub(crate) fn walk_parent(&self, code: &str) -> Option<Option<&str>> {
        self.fhirsmith_walk();
        let (_, _, reached) = self.concept_index().walk.get()?.as_deref()?;
        Some(reached.get(code).map(String::as_str))
    }
    /// The descendants of `anchor` (with it when `inclusive`) in the order FHIRsmith finds
    /// them when properties carry the hierarchy: depth first from the anchor, children in
    /// `fhirsmith_walk`'s order, each once (tx/library/codesystem.js getDescendants). None
    /// when no property carries the hierarchy (the stored order is then that walk).
    fn walk_from(&self, anchor: &str, inclusive: bool) -> Option<Vec<String>> {
        self.fhirsmith_walk();
        let (_, children, _) = self.concept_index().walk.get()?.as_deref()?;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut out = vec![];
        let mut stack = vec![anchor];
        while let Some(code) = stack.pop() {
            if !seen.insert(code) {
                continue;
            }
            if (code != anchor || inclusive) && self.c().has(code) {
                out.push(code.to_owned());
            }
            if let Some(next) = children.get(code) {
                stack.extend(next.iter().rev().map(String::as_str));
            }
        }
        Some(out)
    }
    /// The position of a code in `order` (of a code system that ignores case, by its
    /// lower-case form, as `positions` holds it).
    pub(crate) fn traversal_position(&self, code: &str) -> Option<usize> {
        if case_insensitive(&self.resource) {
            self.c().positions.get(&code.to_lowercase()).copied()
        } else {
            self.c().position(code)
        }
    }
    pub fn search(&self, query: &str) -> Vec<String> {
        self.search_language(query, None)
    }
    pub fn search_language(&self, raw: &str, language: Option<&str>) -> Vec<String> {
        self.search_ranked(raw, language)
            .into_iter()
            .map(|(code, _)| code)
            .collect()
    }

    pub(crate) fn search_ranked(&self, raw: &str, language: Option<&str>) -> Vec<(String, f64)> {
        let default = self.resource["language"].as_str().unwrap_or("en");
        let store: Option<&dyn crate::layer_store::NameStore> = match (&self.disk, &self.stored) {
            (Some(db), _) => Some(db.as_ref()),
            (None, Some(stored)) => Some(stored.store()),
            (None, None) => None,
        };
        if let Some(db) = store {
            return self
                .stored_search_ranked(db, raw, language)
                .unwrap_or_else(|e| {
                    eprintln!("{}", e.message);
                    vec![]
                });
        }
        let index = self.concept_index().text_index.get_or_init(|| {
            Box::new(self.count_held(TextIndex::build(self), TextIndex::held_bytes))
        });
        let mut ranked = self.matching_names(index, raw, language, true);
        if self.has_user_assigned_codes() {
            ranked.retain(|&i, _| !user_assigned(&index.concept(self, i)));
        }
        let query = Query::new(raw, language.unwrap_or(default));
        let code = query.code_key();
        if !code.is_empty() {
            for (_, matches) in index
                .codes
                .range(code.to_owned()..)
                .take_while(|(k, _)| k.starts_with(code))
            {
                for &i in matches {
                    let score = query.code_rank(field(&index.concept(self, i), "code"));
                    ranked
                        .entry(i)
                        .and_modify(|s| *s = s.max(score))
                        .or_insert(score);
                }
            }
        }
        let mut ranked: Vec<_> = ranked.into_iter().collect();
        ranked.sort_unstable_by(|(ai, a), (bi, b)| b.total_cmp(a).then_with(|| ai.cmp(bi)));
        ranked
            .into_iter()
            .map(|(i, score)| (field(&index.concept(self, i), "code").to_owned(), score))
            .collect()
    }

    /// Whether the code system has codes whose display is a placeholder: ISO 3166's
    /// user-assigned codes ('User-assigned', the bundled table's `user-assigned` property).
    /// A text filter finds them by code only (cs-country.js searchFilter).
    fn has_user_assigned_codes(&self) -> bool {
        self.resource["url"] == crate::finite_geography::COUNTRIES
            && list(&self.resource, "property")
                .iter()
                .any(|p| p["code"] == "user-assigned")
    }
    pub(crate) fn supplement_search(&self, raw: &str, language: Option<&str>) -> Vec<String> {
        let store: Option<&dyn crate::layer_store::NameStore> = match (&self.disk, &self.stored) {
            (Some(db), _) => Some(db.as_ref()),
            (None, Some(stored)) => Some(stored.store()),
            (None, None) => None,
        };
        if let Some(db) = store {
            return self
                .stored_matching_names(db, raw, language, false)
                .and_then(|ranked| {
                    let ords: Vec<usize> = ranked.into_keys().collect();
                    let codes: HashMap<usize, String> = db.codes_at(&ords)?.into_iter().collect();
                    Ok(ords.iter().filter_map(|o| codes.get(o).cloned()).collect())
                })
                .unwrap_or_else(|e| {
                    eprintln!("{}", e.message);
                    vec![]
                });
        }
        let index = self.concept_index().text_index.get_or_init(|| {
            Box::new(self.count_held(TextIndex::build(self), TextIndex::held_bytes))
        });
        self.matching_names(index, raw, language, false)
            .into_keys()
            .map(|i| field(&index.concept(self, i), "code").to_owned())
            .collect()
    }

    /// `search_ranked` over a store: the same vocabulary, by the store's ordinals, which
    /// keep the order of first occurrences as the in-memory ordinals do.
    fn stored_search_ranked(
        &self,
        db: &dyn crate::layer_store::NameStore,
        raw: &str,
        language: Option<&str>,
    ) -> Result<Vec<(String, f64)>, TxError> {
        let default = self.resource["language"].as_str().unwrap_or("en");
        let mut ranked = self.stored_matching_names(db, raw, language, true)?;
        if self.has_user_assigned_codes() {
            let ords: Vec<usize> = ranked.keys().copied().collect();
            let bodies = db.bodies_at(&ords)?;
            ranked.retain(|i, _| !bodies.get(i).is_some_and(user_assigned));
        }
        let query = Query::new(raw, language.unwrap_or(default));
        let code = query.code_key();
        if !code.is_empty() {
            for (i, found) in db.code_prefix(code)? {
                let score = query.code_rank(&found);
                ranked
                    .entry(i)
                    .and_modify(|s| *s = s.max(score))
                    .or_insert(score);
            }
        }
        let mut ranked: Vec<_> = ranked.into_iter().collect();
        ranked.sort_unstable_by(|(ai, a), (bi, b)| b.total_cmp(a).then_with(|| ai.cmp(bi)));
        let ords: Vec<usize> = ranked.iter().map(|(i, _)| *i).collect();
        let codes: HashMap<usize, String> = db.codes_at(&ords)?.into_iter().collect();
        Ok(ranked
            .into_iter()
            .filter_map(|(i, score)| Some((codes.get(&i)?.clone(), score)))
            .collect())
    }
    /// `matching_names` over a store.
    fn stored_matching_names(
        &self,
        db: &dyn crate::layer_store::NameStore,
        raw: &str,
        language: Option<&str>,
        score_names: bool,
    ) -> Result<BTreeMap<usize, f64>, TxError> {
        let default = self.resource["language"].as_str().unwrap_or("en");
        let mut ranked = BTreeMap::<usize, f64>::new();
        let languages: Vec<String> = match language.filter(|&l| l != "*") {
            Some(lang) => {
                let primary = text_search::primary(lang);
                db.name_languages()
                    .iter()
                    .filter(|l| **l == primary)
                    .cloned()
                    .collect()
            }
            None => db.name_languages().to_vec(),
        };
        for lang in &languages {
            let query = Query::new(raw, lang);
            let candidates = db.names(lang, &query)?.candidates(&query);
            if !score_names && query.tokens.len() == 1 {
                ranked.extend(candidates.into_iter().map(|i| (i, 1.0)));
                continue;
            }
            let ords: Vec<usize> = candidates.into_iter().collect();
            // A code system in a package store ranks its facts, which it keeps: they have
            // the concept's display and designations, with the resource's language where a
            // designation names none, which is the `default` a body as written is ranked with.
            let bodies = if self.stored.is_some() {
                self.prefetch(&ords);
                ords.iter()
                    .filter_map(|&o| Some((o, self.fact_at(o)?)))
                    .collect::<HashMap<usize, Arc<Value>>>()
            } else {
                db.bodies_at(&ords)?
                    .into_iter()
                    .map(|(o, b)| (o, Arc::new(b)))
                    .collect()
            };
            for i in ords {
                let Some(body) = bodies.get(&i) else { continue };
                let score = name_rank(body, &query, Some(lang), default);
                if score > 0.0 {
                    ranked
                        .entry(i)
                        .and_modify(|s| *s = s.max(score))
                        .or_insert(score);
                }
            }
        }
        Ok(ranked)
    }

    fn matching_names(
        &self,
        index: &TextIndex,
        raw: &str,
        language: Option<&str>,
        score_names: bool,
    ) -> BTreeMap<usize, f64> {
        let default = self.resource["language"].as_str().unwrap_or("en");
        let mut ranked = BTreeMap::<usize, f64>::new();
        let mut search = |lang: &str, postings: &NamePostings<usize>| {
            let query = Query::new(raw, lang);
            let candidates = postings.candidates(&query);
            // Supplement-only hits retain source order. A single matching token
            // already proves membership in one name in this language.
            if !score_names && query.tokens.len() == 1 {
                ranked.extend(candidates.into_iter().map(|i| (i, 1.0)));
                return;
            }
            for i in candidates {
                let score = name_rank(&index.concept(self, i), &query, Some(lang), default);
                if score > 0.0 {
                    ranked
                        .entry(i)
                        .and_modify(|s| *s = s.max(score))
                        .or_insert(score);
                }
            }
        };
        if let Some(lang) = language.filter(|&l| l != "*") {
            let primary = text_search::primary(lang);
            if let Some(postings) = index.names.get(&primary) {
                search(&primary, postings);
            }
        } else {
            for (lang, postings) in &index.names {
                search(lang, postings);
            }
        }
        ranked
    }
    pub fn property_candidates(&self, key: &str, op: &str, operand: &str) -> Option<Vec<String>> {
        match self.try_property_candidates(key, op, operand) {
            Ok(candidates) => candidates,
            Err(e) => {
                eprintln!("{}", e.message);
                None
            }
        }
    }
    pub(crate) fn try_property_candidates(
        &self,
        key: &str,
        op: &str,
        operand: &str,
    ) -> Result<Option<Vec<String>>, TxError> {
        let order = &self.c().order;
        Ok(self.try_property_ordinals(key, op, operand)?.map(|ords| {
            ords.into_iter()
                .filter_map(|i| order.get(i).cloned())
                .collect()
        }))
    }
    /// The ordinals (positions in `order`) of `property_candidates`, in the same order.
    pub(crate) fn try_property_ordinals(
        &self,
        key: &str,
        op: &str,
        operand: &str,
    ) -> Result<Option<Vec<usize>>, TxError> {
        if let Some(stored) = &self.stored {
            return stored.try_property_ordinals(key, op, operand);
        }
        let table = self.walked().values.get(key);
        let ids: BTreeSet<usize> = match op {
            "=" => table
                .and_then(|m| m.get(operand))
                .into_iter()
                .flatten()
                .copied()
                .collect(),
            "in" => operand
                .split(',')
                .filter_map(|s| table.and_then(|m| m.get(s.trim())))
                .flatten()
                .copied()
                .collect(),
            "exists" if operand == "true" => table
                .into_iter()
                .flat_map(|m| m.values())
                .flatten()
                .copied()
                .collect(),
            _ => return Ok(None),
        };
        Ok(Some(ids.into_iter().collect()))
    }
    /// The ordinals of the concepts with a value of property `key` that passes the positive
    /// operator `op` (`=`, `in`, `exists`, `regex`), in this resource's order.
    pub(crate) fn positive_ordinals(
        &self,
        key: &str,
        op: &str,
        operand: &str,
    ) -> Result<Vec<usize>, TxError> {
        if let Some(db) = &self.disk {
            return db.positive_ords(key, op, operand);
        }
        if op == "regex" {
            let regex = compile_filter_regex(operand, false)
                .map_err(|e| TxError::new(400, "invalid", e))?;
            if let Some(stored) = &self.stored {
                return stored.regex_ordinals(key, &regex);
            }
            return Ok((0..self.c().order.len())
                .filter(|&i| {
                    self.fact(&self.c().order[i])
                        .is_some_and(|f| values(&f, key).any(|v| regex.is_match(&str_value(v))))
                })
                .collect());
        }
        Ok(self
            .try_property_ordinals(key, op, if op == "exists" { "true" } else { operand })?
            .unwrap_or_default())
    }
    /// These concepts (by ordinal) as local IDs of the edition file `file`: `Ok(id)` for a
    /// concept code of the edition as written, else `Err(code)`. `resolve` maps codes to IDs;
    /// each ordinal is resolved once for the life of this resource.
    pub(crate) fn edition_members(
        &self,
        file: &std::path::Path,
        ordinals: &[usize],
        resolve: impl FnOnce(&[String]) -> Result<HashMap<String, u32>, TxError>,
    ) -> Result<Vec<Result<u32, String>>, TxError> {
        let mut all = self
            .concept_index()
            .edition_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let known = all.entry(file.to_owned()).or_default();
        let missing: Vec<usize> = ordinals
            .iter()
            .copied()
            .filter(|&o| known.ids.get(o).is_none_or(|id| *id == UNRESOLVED))
            .collect();
        if !missing.is_empty() {
            let codes: Vec<(usize, String)> = match &self.disk {
                Some(db) => db.codes_at(&missing)?,
                None => {
                    let order = &self.c().order;
                    missing
                        .iter()
                        .filter_map(|&o| order.get(o).map(|code| (o, code.clone())))
                        .collect()
                }
            };
            let found = resolve(&codes.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>())?;
            for (ord, code) in codes {
                if ord >= known.ids.len() {
                    known.ids.resize(ord + 1, UNRESOLVED);
                }
                known.ids[ord] = match found.get(&code) {
                    Some(id) => *id,
                    None => {
                        known.others.insert(ord, code);
                        0
                    }
                };
            }
        }
        Ok(ordinals
            .iter()
            .map(|o| match known.ids.get(*o).copied() {
                Some(id) if id != 0 && id != UNRESOLVED => Ok(id),
                _ => Err(known.others.get(o).cloned().unwrap_or_default()),
            })
            .collect())
    }
    /// The first parent the hierarchy gives a concept, by nesting or by a parent property
    /// (v3-ActCode's `subsumedBy`).
    pub(crate) fn first_parent(&self, code: &str) -> Option<&str> {
        self.c().parents.get(code)?.first().map(String::as_str)
    }
    /// The codes of `order` (`order` or `fhirsmith_walk`) that `matches` accepts for
    /// `concept is-a anchor` (`inclusive`) or `descendent-of anchor`, in that order: the
    /// anchor's descendants found down `children` from the anchor, or, where a parent is
    /// not a concept here, by `descendants_test` for each code.
    pub(crate) fn hierarchy_selection(
        &self,
        order: &[String],
        operand: &str,
        inclusive: bool,
        fhirsmith_order: bool,
    ) -> Vec<String> {
        let anchor = self.code_as_written(operand).unwrap_or(operand);
        // in FHIRsmith's order, the anchor's own walk (another parent of a descendant
        // earlier in the code system does not take it out of the anchor's place)
        if fhirsmith_order
            && self.c().has(anchor)
            && let Some(walked) = self.walk_from(anchor, inclusive)
        {
            return walked;
        }
        let exact = *self
            .concept_index()
            .parents_are_concepts
            .get_or_init(|| self.c().parents.values().flatten().all(|p| self.c().has(p)));

        let mut below: HashSet<&str> = HashSet::new();
        if let Some(root) = self.c().ordinal(anchor).filter(|_| exact) {
            let mut todo = vec![root];
            while let Some(ord) = todo.pop() {
                for child in self.c().children.get(&ord).into_iter().flatten() {
                    if below.insert(child) {
                        todo.extend(self.c().ordinal(child));
                    }
                }
            }
        } else {
            let mut rev: HashMap<&str, Vec<&str>> = HashMap::new();
            for (child, ps) in &self.c().parents {
                for p in ps {
                    rev.entry(p.as_str()).or_default().push(child.as_str());
                }
            }
            let mut todo = vec![anchor];
            while let Some(cur) = todo.pop() {
                for &child in rev.get(cur).into_iter().flatten() {
                    if below.insert(child) {
                        todo.push(child);
                    }
                }
            }
        }
        order
            .iter()
            .filter(|c| (inclusive && c.as_str() == anchor) || below.contains(c.as_str()))
            .cloned()
            .collect()
    }
    pub fn descendants_test(&self, child: &str, parent: &str) -> bool {
        let mut visited = HashSet::new();
        let mut todo = vec![child];
        while let Some(c) = todo.pop() {
            if !visited.insert(c) {
                continue;
            }
            for p in self.c().parents.get(c).into_iter().flatten() {
                if p == parent {
                    return true;
                }
                todo.push(p);
            }
        }
        false
    }
    /// `notSelectable`, `status`, `inactive` and `deprecated` of a concept as cs-cs.js reads
    /// them (`isAbstract`, `getStatus`, `isInactive`, `isDeprecated`), for
    /// `_handleKnownPropertyFilter` (`known_test`). A code system in a package store keeps
    /// them by ordinal (`x_fsn_known`), so that a filter on them reads no concept.
    pub(crate) fn known_values(&self, fact: &Value) -> KnownValues {
        known_values(list(&self.resource, "property"), fact)
    }
    /// Whether a concept with these `known_values` passes `key op operand`
    /// (cs-cs.js `_handleKnownPropertyFilter`): `=` and `in` the concepts whose value is (one
    /// of) those given, `not-in` those whose value is not, a concept with none included,
    /// `exists` true / false those that do / do not have one, `regex` those whose value matches
    /// the whole pattern (an invalid one matches nothing). `inactive` and `deprecated` always
    /// have a value, `true` or `false`.
    pub(crate) fn known_test(
        not_selectable: Option<&str>,
        status: Option<&str>,
        (inactive, deprecated): (bool, bool),
        key: &str,
        op: &str,
        operand: &str,
    ) -> bool {
        let flag = |b: bool| Some(if b { "true" } else { "false" });
        let v = match key {
            "notSelectable" => not_selectable,
            "status" => status,
            "inactive" => flag(inactive),
            _ => flag(deprecated),
        };
        let listed = || operand.split(',').any(|o| Some(o.trim()) == v);
        match op {
            "=" => v == Some(operand),
            "in" => v.is_some() && listed(),
            "not-in" => v.is_none() || !listed(),
            "exists" => match operand {
                "true" => v.is_some(),
                "false" => v.is_none(),
                _ => false,
            },
            "regex" => v.is_some_and(|v| {
                literal(std::iter::once(v.to_owned()), "regex", operand).unwrap_or(false)
            }),
            _ => false,
        }
    }
    /// Whether every one of `filters` is one `matches` decides without the concept's fact
    /// for this code system in a package store (`matches_without_fact`): a `concept` or
    /// `code` filter (read from the hierarchy) or a filter on `notSelectable`, `status`,
    /// `inactive` or `deprecated` with their standard meaning (read from the stored values).
    pub(crate) fn decides_without_facts(&self, filters: &[Value]) -> bool {
        let Some(stored) = &self.stored else {
            return false;
        };
        filters.iter().all(|f| {
            let key = field(f, "property");
            matches!(key, "concept" | "code")
                || (matches!(key, "notSelectable" | "status" | "inactive" | "deprecated")
                    && !self.redefines_standard(key)
                    && stored.known(self.order().len()).is_some())
        })
    }
    /// cs-cs.js redefinesStandardProperty: the resource defines `name` with a meaning of its
    /// own.
    fn redefines_standard(&self, name: &str) -> bool {
        let standard = format!("http://hl7.org/fhir/concept-properties#{name}");
        list(&self.resource, "property").iter().any(|p| {
            field(p, "code") == name && !field(p, "uri").is_empty() && field(p, "uri") != standard
        })
    }
    /// `matches` of the concept with this code, without its fact, when
    /// `decides_without_facts` holds for the filter.
    pub(crate) fn matches_without_fact(
        &self,
        code: &str,
        f: &Value,
        validating: bool,
    ) -> Result<bool, TxError> {
        self.matches_on(code, None, f, validating)
    }
    /// Whether a concept passes a filter, as FHIRsmith's provider for a code system resource
    /// decides it (tx/cs/cs-cs.js `filter`, and `doesFilter` for a validation): a property
    /// the resource declares takes `=`, `in`, `not-in`, `regex` and `exists`; a concept with
    /// no value of it (no `property` element at all included) passes `not-in` and
    /// `exists = false`, and `exists` with a value other than true or false selects nothing
    /// (FHIRsmith 4c4faac0, #440). Any other operator on it selects nothing, and is not
    /// understood when validating. `notSelectable`, `status`, `inactive` and `deprecated`, unless the
    /// resource gives them a meaning of its own, keep their own reading. A property it does
    /// not declare, `concept exists`, and `parent` and `child` (other
    /// than `child exists`) are not understood.
    pub fn matches(&self, fact: &Value, f: &Value, validating: bool) -> Result<bool, TxError> {
        self.matches_on(field(fact, "code"), Some(fact), f, validating)
    }
    /// Checks whether a filter is understood by this code system resource even when no
    /// candidate concepts are tested against it (e.g. an empty text-search candidate set).
    pub(crate) fn check_filter(&self, f: &Value, validating: bool) -> Result<(), TxError> {
        let key = field(f, "property");
        let op = field(f, "op");
        let operand = field(f, "value");
        let not_understood = || {
            TxError::unsupported(format!(
                "The filter \"{key} {op} {operand}\" is not understood or supported"
            ))
            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
        };
        if matches!(key, "concept" | "code") {
            if op == "exists" {
                return Err(not_understood());
            }
            if !matches!(
                op,
                "is-a"
                    | "generalizes"
                    | "descendent-of"
                    | "child-of"
                    | "is-not-a"
                    | "descendent-leaf"
                    | "="
                    | "in"
                    | "not-in"
                    | "regex"
            ) {
                return Err(not_understood());
            }
            if op == "regex" && !validating {
                check_concept_regex(operand)?;
            }
            return Ok(());
        }
        if key == "child" && op == "exists" {
            return Ok(());
        }
        let definitions = list(&self.resource, "property");
        let defined = definitions.iter().any(|p| field(p, "code") == key);
        let standard = |name: &str| format!("http://hl7.org/fhir/concept-properties#{name}");
        let redefines = |name: &str| {
            definitions.iter().any(|p| {
                field(p, "code") == name
                    && !field(p, "uri").is_empty()
                    && field(p, "uri") != standard(name)
            })
        };
        if matches!(key, "notSelectable" | "status" | "inactive" | "deprecated") && !redefines(key)
        {
            if !KNOWN_PROPERTY_OPS.contains(&op) || (validating && operand.is_empty()) {
                return Err(not_understood());
            }
            return Ok(());
        }
        if !defined {
            return Err(not_understood());
        }
        if validating && !matches!(op, "=" | "in" | "not-in" | "regex" | "exists") {
            return Err(not_understood());
        }
        Ok(())
    }
    /// `matches` of a concept by its code and, unless `decides_without_facts` holds for the
    /// filter, its fact.
    fn matches_on(
        &self,
        code: &str,
        fact: Option<&Value>,
        f: &Value,
        validating: bool,
    ) -> Result<bool, TxError> {
        let key = field(f, "property");
        let op = field(f, "op");
        let operand = field(f, "value");
        let needed = || -> &Value { fact.expect("a filter that reads the concept's fact") };
        let not_understood = || {
            TxError::unsupported(format!(
                "The filter \"{key} {op} {operand}\" is not understood or supported"
            ))
            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
        };
        if matches!(key, "concept" | "code") && op == "exists" {
            return Err(not_understood());
        }
        if matches!(key, "concept" | "code") {
            let anchor = self.code_as_written(operand).unwrap_or(operand);
            // (the walk up the hierarchy only for the operators that read it)
            let is_a = || self.descendants_test(code, anchor);
            return Ok(match op {
                "is-a" => code == anchor || is_a(),
                "descendent-of" => is_a(),
                // the code and the codes it is a kind of, when it is known (cs-cs.js
                // _handleConceptFilter)
                "generalizes" => {
                    self.code_as_written(operand).is_some()
                        && (code == anchor || self.descendants_test(anchor, code))
                }
                "child-of" => self
                    .c()
                    .parents
                    .get(code)
                    .is_some_and(|ps| ps.iter().any(|p| p == anchor)),
                "is-not-a" => code != anchor && !is_a(),
                // R5: a descendant with no children of its own (cs-cs.js _handleConceptFilter)
                "descendent-leaf" => {
                    self.code_as_written(operand).is_some()
                        && code != anchor
                        && is_a()
                        && self
                            .c()
                            .ordinal(code)
                            .is_none_or(|o| self.c().children.get(&o).is_none_or(Vec::is_empty))
                }
                // `in` names each listed code, and the other operators their one code, as the
                // code system has it: in another case on a code system that is not case
                // sensitive (cs-cs.js _handleConceptFilter, getConceptByCode; `not-in` of a list
                // compares the codes as written)
                "in" => operand
                    .split(',')
                    .map(str::trim)
                    .any(|p| self.code_as_written(p).unwrap_or(p) == code),
                "regex" => {
                    return literal([code.to_string()].into_iter(), op, operand)
                        .map_err(|e| invalid_concept_regex(operand, &e.message));
                }
                _ => return literal([code.to_string()].into_iter(), op, anchor),
            });
        }
        if key == "child" && op == "exists" {
            return literal(values(needed(), key).map(str_value), op, operand);
        }
        let definitions = list(&self.resource, "property");
        let defined = definitions.iter().any(|p| field(p, "code") == key);
        let standard = |name: &str| format!("http://hl7.org/fhir/concept-properties#{name}");
        // a definition of this code with a meaning of its own (cs-cs.js redefinesStandardProperty)
        let redefines = |name: &str| {
            definitions.iter().any(|p| {
                field(p, "code") == name
                    && !field(p, "uri").is_empty()
                    && field(p, "uri") != standard(name)
            })
        };
        if matches!(key, "notSelectable" | "status" | "inactive" | "deprecated") && !redefines(key)
        {
            // (cs-cs.js doesFilter / filter: these operators only, whether or not the resource
            // declares the property; a validation's filter needs a value)
            if !KNOWN_PROPERTY_OPS.contains(&op) || (validating && operand.is_empty()) {
                return Err(not_understood());
            }
            return Ok(match fact {
                Some(fact) => {
                    let k = self.known_values(fact);
                    Self::known_test(
                        k.not_selectable.as_deref(),
                        k.status.as_deref(),
                        (k.inactive, k.deprecated),
                        key,
                        op,
                        operand,
                    )
                }
                None => {
                    let ord = self.c().ordinal(code);
                    if let Some(known) = self
                        .stored
                        .as_ref()
                        .and_then(|s| s.known(self.order().len()))
                    {
                        let (n, s, flags) =
                            ord.map_or((None, None, (false, false)), |o| known.at(o));
                        Self::known_test(n, s, flags, key, op, operand)
                    } else if let Some(fact) = self.fact(code) {
                        let k = self.known_values(&fact);
                        Self::known_test(
                            k.not_selectable.as_deref(),
                            k.status.as_deref(),
                            (k.inactive, k.deprecated),
                            key,
                            op,
                            operand,
                        )
                    } else {
                        Self::known_test(None, None, (false, false), key, op, operand)
                    }
                }
            });
        }
        // (the resource's property definitions, not every property code its concepts use)
        if !defined {
            return Err(not_understood());
        }
        match op {
            "=" | "in" | "not-in" => literal(values(needed(), key).map(str_value), op, operand),
            // (an invalid pattern matches nothing: cs-cs.js _conceptMatchesPropertyFilter)
            "regex" => {
                Ok(literal(values(needed(), key).map(str_value), op, operand).unwrap_or(false))
            }
            "exists" if matches!(operand, "true" | "false") => {
                literal(values(needed(), key).map(str_value), op, operand)
            }
            "exists" => Ok(false),
            _ if validating => Err(not_understood()),
            _ => Ok(false),
        }
    }
}

pub(crate) fn exercise_indexed(data: &[u8]) {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = js_parse_float(text);
        let _ = language_range(text);
        let _ = language_matches(text, "en");
        let _ = language_matches("en-US", text);
        let _ = tokens(text);
        let _ = reject_re2_nested_repetition(text);
        let _ = date_passed(text);
        let _ = literal(std::iter::once("abc".to_owned()), "in", text);
        if text.len() <= 256 {
            let _ = literal(std::iter::once("abc".to_owned()), "regex", text);
        }
    }
    let parsed: Option<Value> = if crate::json_deep::too_deep(data).is_none() {
        crate::json_deep::from_slice(data).ok()
    } else {
        serde_json::from_slice(data).ok()
    };
    let Some(value) = parsed else {
        return;
    };
    let _ = Indexed::binding_key(&value);
    let _ = known_values(list(&value, "property"), &value);
    let idx = Indexed::new(value.clone()).with_facts();
    exercise_one_indexed(&idx);
    let uploaded = Indexed::upload(value.clone());
    exercise_one_indexed(&uploaded);
    if let Ok(installed) = Indexed::installed(value, None) {
        exercise_one_indexed(&installed);
    }
}

pub(crate) fn exercise_one_indexed(idx: &Indexed) {
    let order = idx.order();
    let walk = idx.fhirsmith_walk();
    let _ = idx.walk_details();
    let _ = idx.declared();
    let _ = idx.text_languages();
    let _ = idx.has_hierarchy();
    let _ = idx.has_reserved();
    let _ = idx.unknown_modifier();
    let _ = idx.resource_with_concepts();
    let _ = idx.whole_resource();
    let _ = idx.definition_text();
    let _ = idx.value_set_row();
    let _ = idx.held_bytes();
    let _ = idx.metadata();

    for (o, code) in order.iter().take(16).enumerate() {
        let _ = idx.fact_at(o);
        let _ = idx.fact(code);
        let _ = idx.code_as_written(code);
        let _ = idx.active_as_written(code);
        let _ = idx.traversal_position(code);
        let _ = idx.parents_of(code);
        let _ = idx.children_of(code);
        let _ = idx.first_parent(code);
        let _ = idx.walk_parent(code);
        let _ = idx.reserved_fact(code);
    }
    if let Some(first) = order.first() {
        let _ = idx.hierarchy_selection(order, first, true, false);
        let _ = idx.hierarchy_selection(walk, first, false, true);
        if let Some(last) = order.last() {
            let _ = idx.descendants_test(last, first);
            let _ = idx.descendants_test(first, last);
        }
        let _ = idx.search_ranked(first, None);
        let _ = idx.search_ranked(first, Some("en"));
        let _ = idx.supplement_search(first, Some("*"));
    }
    let _ = idx.hierarchy_selection(order, "nonexistent", true, false);
    let _ = idx.search_ranked("a", None);

    let first_fact = idx.fact_at(0);
    let sample_code = order.first().map_or("a", String::as_str);
    let mut keys: Vec<String> = vec![
        "concept".into(),
        "code".into(),
        "notSelectable".into(),
        "status".into(),
        "inactive".into(),
        "deprecated".into(),
        "child".into(),
    ];
    for d in idx.declared().iter().take(4) {
        keys.push(d.clone());
    }
    for key in &keys {
        for op in [
            "=",
            "in",
            "not-in",
            "exists",
            "regex",
            "is-a",
            "generalizes",
            "descendent-of",
            "child-of",
            "is-not-a",
            "descendent-leaf",
        ] {
            let val = match op {
                "exists" => "true",
                "regex" => "a.*",
                _ => sample_code,
            };
            let filter = json!({"property": key, "op": op, "value": val});
            let _ = idx.check_filter(&filter, false);
            let _ = idx.check_filter(&filter, true);
            let _ = idx.with_filter_values(std::slice::from_ref(&filter));
            if let Some(fact) = &first_fact {
                let _ = idx.matches(fact, &filter, false);
                let _ = idx.matches(fact, &filter, true);
            }
            if idx.decides_without_facts(std::slice::from_ref(&filter)) {
                let _ = idx.matches_without_fact(sample_code, &filter, false);
            }
        }
        let _ = idx.property_candidates(key, "=", sample_code);
        let _ = idx.property_candidates(key, "exists", "true");
        let _ = idx.positive_ordinals(key, "regex", ".*");
    }
}

#[cfg(test)]
mod preferred_designation_tests {
    use super::*;

    #[test]
    fn compacted_values_are_equal_and_keep_their_order() {
        let mut v: Value = serde_json::from_str(
            r#"{"z":1,"a":[{"code":"x","b":[1,2,3,4,5]},{"y":null,"c":"d"}],"m":{"q":true,"p":1.5}}"#,
        )
        .unwrap();
        let before = v.clone();
        let text = v.to_string();
        compact(&mut v);
        assert_eq!(v, before);
        assert_eq!(v.to_string(), text);
        assert_eq!(v["a"].as_array().unwrap().capacity(), 2);
    }

    #[test]
    fn languages_in_turn_then_match_depth_then_use() {
        let candidate = |language, preferred, active| Candidate {
            language: Some(language),
            base: None,
            preferred,
            is_display: preferred,
            active,
        };
        let list = [
            candidate("en", true, true),
            candidate("de-AT", true, true),
            candidate("de", false, true),
            candidate("en-US", false, true),
            candidate("en-US", true, false),
        ];
        // an exact match on a current designation of any use before a retired display
        assert_eq!(preferred_designation(&list, &["en-US"]), Some(3));
        // the language alone: a display before another designation
        assert_eq!(preferred_designation(&list, &["de-CH"]), Some(1));
        assert_eq!(preferred_designation(&list, &["de"]), Some(2));
        // the first language that matches anything wins
        assert_eq!(preferred_designation(&list, &["fr", "de-AT"]), Some(1));
        assert_eq!(preferred_designation(&list, &["fr"]), None);
        assert_eq!(preferred_designation(&list, &["*"]), Some(0));
    }

    #[test]
    fn compile_filter_regex_enforces_size_limit_and_re2_strict() {
        // Anchored full-string match.
        let re = compile_filter_regex("foo|bar", true).unwrap();
        assert!(re.is_match("foo"));
        assert!(!re.is_match("foobar"));

        // RE2 nested repetition rejected only when re2_strict = true.
        assert!(compile_filter_regex("a*+", true).is_err());
        assert!(compile_filter_regex("c*+?", true).is_err());
        assert!(compile_filter_regex("a*+", false).is_ok());

        // Moderate regex (< 10 MiB) is accepted; pathological NFA blowup (> 10 MiB) is rejected
        // in both modes.
        assert!(compile_filter_regex("c1|[a-z]{50000}", true).is_ok());
        let huge = "(?:[a-z]{1000}){1000}";
        assert!(compile_filter_regex(huge, false).is_err());
        assert!(compile_filter_regex(huge, true).is_err());
    }

    #[test]
    fn definitions_cache_skips_oversized_without_evicting_existing() {
        let mut cache = crate::cache::ByteBoundedLru::<usize, Arc<Value>>::new(
            usize::MAX,
            DEFINITION_TEXT_BYTES,
        );
        let warm = Arc::new(json!({"resourceType": "ValueSet", "url": "urn:warm"}));
        let warm_key = Arc::as_ptr(&warm) as usize;
        assert!(cache.insert(warm_key, Arc::clone(&warm), 1024));
        assert_eq!(cache.len(), 1);

        let oversized = Arc::new(json!({"resourceType": "ValueSet", "url": "urn:huge"}));
        let huge_key = Arc::as_ptr(&oversized) as usize;
        assert!(!cache.insert(huge_key, Arc::clone(&oversized), DEFINITION_TEXT_BYTES + 1));
        assert_eq!(cache.len(), 1, "oversized entry must not evict warm entry");
        assert!(cache.peek(&warm_key).is_some());
        assert!(cache.peek(&huge_key).is_none());
    }

    #[test]
    fn language_preferences_parses_orders_and_summarizes() {
        let raw = LanguagePreferences::parse_raw("fr;q=0.4, de;q=0.9, *, es;q=0");
        assert!(raw.has_named_tag());
        assert!(raw.has_non_empty_tag());
        assert_eq!(raw.active_tags(), vec!["*", "de", "fr"]);
        assert_eq!(raw.active_named_tags(), vec!["de", "fr"]);
        assert!(raw.matches_any("de-AT"));
        assert_eq!(raw.format_summary(true), "de; q=0.9, fr; q=0.4, es; q=0");

        let zero_only = LanguagePreferences::parse_raw("fr;q=0");
        assert!(zero_only.has_named_tag());
        assert!(!zero_only.matches_any("fr"));

        let multi = LanguagePreferences::parse_many(["en;q=0.5, de", "fr;q=0.8"]);
        assert_eq!(multi.active_tags(), vec!["de", "fr", "en"]);
    }
}
