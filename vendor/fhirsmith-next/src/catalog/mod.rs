mod associations;
mod concept_maps;
mod edition_maps;
mod facts;
mod lazy;
mod load;
mod readers;
#[cfg_attr(target_arch = "wasm32", path = "offline.rs")]
mod remote;
use crate::clock::Instant;
mod resolve;
mod rest;
mod rest_text;
mod selection;
mod supplements;
mod version_rules;

use crate::ecosystem::EcosystemResolver;
use crate::fact::{Designation, Fact};
use crate::hgvs::{self, HGVS};
use crate::ocl::OclProvider;
use crate::{
    Page, TxError,
    edition::{Edition, SCT},
    field,
    indexed::{Indexed, inactive, literal, str_value, values},
    list, primitive,
    procedural::{ICF, LANG, MIME, Registries, UCUM, UCUM_COMMON, URI, listed_codes},
};
#[cfg(not(target_arch = "wasm32"))]
use crate::{ecosystem, ocl};
pub(crate) use edition_maps::EditionMap;
pub use lazy::{
    LazyEntry, LazyExtra, indexes_parameter, needs_nesting_refusal, placeholder, placeholder_number,
};
pub(crate) use load::lowest_priority;
use readers::{ReaderLease, Readers};
use remote::RemoteState;
pub(crate) use resolve::{explicit_preference, version_key};
use resolve::{
    nonempty, proc_meta, proc_version, provider_metadata, resource_version_matches, versioned_url,
};
pub use rest::{Hit, id_order};
pub use rest_text::RowSet;
pub(crate) use selection::{CandidateOrder, ExtEvalResult};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

struct Source {
    /// The structures derived from the edition on first use, shared by its readers
    shared: Arc<crate::edition::EditionShared>,
    /// Validated immutable file metadata from the initial open, reused by pooled readers.
    template: Arc<crate::edition::EditionTemplate>,
    /// The primary language subtags of the edition's names (meta `languages`)
    text_languages: HashSet<String>,
    path: PathBuf,
    meta: Value,
    config: crate::edition::Config,
    /// When true (`?` in `library.yml`), this edition never acts as the unversioned default
    /// and only answers requests that explicitly name its version.
    named_only: bool,
}
impl Source {
    fn open_reader(&self) -> Result<Edition, crate::edition::EditionError> {
        Edition::open_with_template(&self.path, &self.template)
    }
}

/// Result of testing subsumption between two codes, separating cyclic hierarchies from
/// standard outcomes so `$subsumes` can match upstream JS without string-sniffing.
pub(crate) enum Subsumption {
    Outcome(&'static str),
    Cyclic(crate::edition::EditionError),
}

type Bindings = Vec<Arc<Indexed>>;
/// A request-supplied code system that provides no codes: `(url, version, content)`, its
/// content `example` or `not-present`.
pub type UnindexedCs = (String, String, String);
/// Whether an include or exclude filter of a ValueSet compose is decided by evaluating a
/// whole set whose first evaluation can take a second or more: a SNOMED CT ECL
/// expression other than one concept, `<` or `<<` one concept, or `*`; or a regular
/// expression. The other filters are a seek per code. (Once evaluated, a set is kept by
/// the filter-set cache, so a repeat is cheap.)
pub fn costly_filter(filter: &Value) -> bool {
    let value = field(filter, "value").trim();
    match field(filter, "op") {
        "regex" => true,
        // (`constraint`: the snomed grammar's ECL, the one grammar filter that can be costly)
        "=" if field(filter, "property") == "constraint" => {
            let concept = value
                .strip_prefix("<<")
                .or_else(|| value.strip_prefix('<'))
                .unwrap_or(value)
                .trim();
            value != "*" && (concept.is_empty() || !concept.bytes().all(|b| b.is_ascii_digit()))
        }
        _ => false,
    }
}
/// Whether a ValueSet's own compose has a `costly_filter` (imports not followed).
pub fn costly_compose(vs: &Value) -> bool {
    ["include", "exclude"].iter().any(|part| {
        list(&vs["compose"], part)
            .iter()
            .any(|clause| list(clause, "filter").iter().any(costly_filter))
    })
}

/// The id space a resource was loaded into (see `Catalog::bind_resources_in_id_spaces`).
#[derive(Clone)]
pub struct IdSpace {
    pub space: Arc<str>,
    /// The resource's 1-based position among its source's resources of the same type:
    /// the id FHIRsmith gives a code system that has none
    /// (tx/cs/cs-provider-list.js prefixIds).
    pub position: usize,
    /// The source is a VSAC snapshot, served as FHIRsmith serves its VSAC provider
    /// (tx/vs/vs-vsac.js): listed by a search only when the search has a criterion (a
    /// parameter other than `_id`, `_count`, ...), as that provider answers a search with
    /// none with nothing (searchValueSets); and, for a canonical it has, chosen over the
    /// other sources but the FHIR core package, as FHIRsmith asks its VSAC provider
    /// before every package and file (tx/library.js registers it while the code systems
    /// load) and takes the first provider that has the value set (tx/provider.js
    /// findValueSet). Read by id as any other.
    pub vsac: bool,
}

/// Compile each bundled table once, shared by both FHIR releases and catalog generations.
static BUILTINS: std::sync::LazyLock<Bindings> = std::sync::LazyLock::new(|| {
    crate::finite::currency_and_states()
        .into_iter()
        .chain(crate::finite_geography::countries_and_areas())
        .map(|r| Arc::new(Indexed::new(r).with_facts()))
        .collect()
});

fn is_builtin(index: &Arc<Indexed>) -> bool {
    BUILTINS.iter().any(|builtin| Arc::ptr_eq(builtin, index))
}

/// What FHIRsmith lists and reads for the code system factories behind the bundled
/// tables (tx/workers/search.js searchCodeSystemProviders, tx/workers/read.js
/// handleCodeSystem): a placeholder under the factory's id, with the codes and
/// displays when the factory can list them.
/// Each returns the placeholder a search lists and the body a read returns, which for
/// the one factory FHIRsmith can iterate (US states, `iteratable()`) also has its
/// codes and displays.
fn factory_metadata() -> Vec<(Value, Value)> {
    BUILTINS
        .iter()
        .map(|builtin| {
            let r = &builtin.resource;
            let system = field(r, "url");
            let (id, name) = factory(system);
            let listed = provider_metadata(id, system, field(r, "version"), name);
            let mut read = listed.clone();
            if id == "x-us-states" {
                read["content"] = "complete".into();
                read["concept"] = list(r, "concept")
                    .iter()
                    .map(|c| json!({"code":c["code"],"display":c["display"]}))
                    .collect();
            }
            (listed, read)
        })
        .collect()
}

/// The id and name of FHIRsmith's factory behind a bundled table.
fn factory(system: &str) -> (&'static str, &'static str) {
    match system {
        crate::finite_geography::COUNTRIES => ("x-countries", "Country Codes"),
        crate::procedural::M49 => ("x-areas", "Region Codes"),
        "urn:iso:std:iso:4217" => ("x-currencies", "Currencies"),
        _ => ("x-us-states", "US State Codes"),
    }
}

type DigestKey = [u8; 32];
/// The edition facts a view has read for its request (`View::prefetch`, and each code looked
/// up), by edition file and code.
type EditionFactCache = HashMap<(PathBuf, String), Option<Fact>>;
/// How many facts of single-code lookups a view keeps for the rest of its request.
pub(crate) const VIEW_FACTS_KEPT: usize = 256;
// Disk-backed layers are installed indexes held alive by the catalog for the view lifetime.
type LayerFactCache = HashMap<usize, HashMap<String, Option<Value>>>;
/// The upload indexes kept (`Catalog::index`), least recently used first out, bounded by
/// `upload_cache_bytes` of what they hold (`Indexed::held_bytes`, at least
/// `UPLOAD_ENTRY_BYTES` each), counted again as they are used.
struct Uploads {
    entries: crate::cache::ByteBoundedLru<DigestKey, Arc<Indexed>>,
    /// indexes stored since every index was last counted again (`Uploads::recount`)
    since_recount: usize,
    /// how many times an index was counted (for the tests: work per index stored)
    countings: u64,
    building: HashMap<DigestKey, Arc<OnceLock<Arc<Indexed>>>>,
}

impl Default for Uploads {
    fn default() -> Self {
        Self {
            entries: crate::cache::ByteBoundedLru::new(usize::MAX, usize::MAX),
            since_recount: 0,
            countings: 0,
            building: HashMap::new(),
        }
    }
}
pub(crate) struct ListedOrdinals {
    pub(crate) present: Vec<usize>,
    pub(crate) missing: Vec<usize>,
}

const LISTED_INDEX_MAX_ENTRIES: usize = 128;
const LISTED_INDEX_MAX_ORDINALS: usize = 1024 * 1024;

/// (the resource, the edition file, the compose list and the clause's position in it)
/// What a `listed_ordinals` entry is for.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ListedKey {
    /// An installed or supplied resource's include (the clause), by the resource's address,
    /// in an edition (its path).
    Resource(usize, PathBuf, &'static str, usize),
    /// A list no resource is kept for (an inline value set), by the edition's path and the
    /// SHA-256 of its codes: the same codes are the same list.
    Content(PathBuf, [u8; 32]),
}
/// A resource's entry keeps a weak reference to its resource: while it is held, no other
/// resource can be at that address, and an entry whose resource is gone is not taken.
type ListedEntry = (Option<std::sync::Weak<Indexed>>, Arc<ListedOrdinals>);
type ListedIndex = Mutex<crate::cache::ByteBoundedLru<ListedKey, ListedEntry>>;

/// Resource type and URL. Hash owned and borrowed keys the same way so that
/// probing the installed index never needs to copy either string.
#[derive(Hash, PartialEq, Eq)]
struct CanonicalKey<T>(T, T);

impl hashbrown::Equivalent<CanonicalKey<String>> for CanonicalKey<&str> {
    fn equivalent(&self, key: &CanonicalKey<String>) -> bool {
        self.0 == key.0 && self.1 == key.1
    }
}

type CanonicalIndex = hashbrown::HashMap<CanonicalKey<String>, Vec<usize>, std::hash::RandomState>;

pub type PackRoutes = HashMap<(u32, String, String, Option<String>), Option<Arc<Indexed>>>;
/// Optional mount-local lookup for instance canonicals outside the static closure.
pub trait PackFallback: Send + Sync {
    fn has_code_system(&self, _system: &str, _version: &str) -> bool { false }
    fn get(&self, kind: &str, url: &str, version: Option<&str>) -> Option<&Arc<Indexed>>;
}
pub struct Catalog {
    fallback: Option<Arc<dyn PackFallback>>,
    point: Option<Arc<dyn PointProvider>>,
    pack_routes: Option<PackRoutes>,
    readers: Arc<Readers>,
    rest: HashMap<String, rest::RestTable>,
    /// The ValueSet REST table, made after start rather than before it (`rest_table`).
    rest_value_sets: OnceLock<rest::RestTable>,
    rest_id_spaces: HashMap<usize, IdSpace>,
    editions: Arc<[Source]>,
    /// `editions` positions by the edition's url, in `editions` order (`View::source`).
    editions_by_url: HashMap<String, Vec<usize>>,
    stored_valuesets: Arc<HashMap<String, Vec<usize>>>,
    listed_index: ListedIndex,
    installed: Bindings,
    by_canonical: CanonicalIndex,
    /// FHIR core package resources whose canonical URL an `hl7.terminology` package
    /// also provides, by address. See `yields_to_tho`.
    yields_to_tho: HashSet<usize>,
    /// Resources from a VSAC snapshot, and from the FHIR core package, by address. See
    /// `IdSpace::vsac`.
    vsac: HashSet<usize>,
    core: HashSet<usize>,
    /// The order FHIRsmith asks its value set and concept map providers in (core
    /// package, VSAC snapshot, then the sources as they load), by address.
    provider_rank: HashMap<usize, usize>,
    by_type: HashMap<String, Vec<usize>>,
    /// The ids of the installed ValueSets, found on first use (`View::value_set_with_id`).
    value_set_ids: OnceLock<HashSet<String>>,
    /// The urls of installed ValueSets whose compose, or that of a value set they import,
    /// needs a costly set evaluation (`costly_compose`). See `costly_value_set`.
    costly_value_sets: HashSet<String>,
    concept_maps: concept_maps::MapIndex,
    by_target: HashMap<String, Vec<usize>>,
    global_supplements: HashSet<String>,
    code_system_defaults: HashMap<String, String>,
    registries: Arc<Registries>,
    ucum_enumeration: Option<Arc<[String]>>,
    /// The canonical units of each `ucum_enumeration` code as `$lookup` gives them (None: no
    /// lookup), worked out on the first `canonical =` filter over the enumeration.
    ucum_canonical: Arc<std::sync::OnceLock<Vec<Option<String>>>>,
    hgvs: Option<Arc<hgvs::Service>>,
    ecosystem: Option<Arc<EcosystemResolver>>,
    ocl: Option<Arc<OclProvider>>,
    uploads: Mutex<Uploads>,
    upload_cache_bytes: usize,
    /// Additional special CodeSystem URLs configured via manifest `special_code_systems`.
    special_code_systems: HashSet<String>,
    /// Server administrator email reported in `TX_SPECIAL_CODE_SYSTEM_SENT`.
    administrator_email: Option<String>,
}
/// Whether code system version `a` is more recent than `b`, as FHIRsmith decides which of two
/// loaded versions holds the url (tx/library/canonical-resource.js isMoreRecent): numbers
/// (a semantic version or a date) compared part by part, anything else as text.
fn version_is_more_recent(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() || a == b {
        return false;
    }
    let numeric = |v: &str| -> Option<Vec<u64>> { v.split('.').map(|p| p.parse().ok()).collect() };
    match (numeric(a), numeric(b)) {
        (Some(x), Some(y)) if x.len() == 1 && y.len() == 1 => x[0] > y[0],
        (Some(x), Some(y)) => x > y,
        _ => a > b,
    }
}
fn is_tho_package(index: &Indexed) -> bool {
    index
        .source_package
        .as_deref()
        .is_some_and(|name| name.starts_with("hl7.terminology"))
}
fn split_url<'a>(canonical: &'a str, version: Option<&'a str>) -> (&'a str, Option<&'a str>) {
    canonical
        .split_once('|')
        .map_or((canonical, version), |(u, v)| (u, Some(v)))
}
fn err(s: String) -> TxError {
    TxError::new(500, "exception", s)
}
/// Whether a package name or `name#version` id is `fhir.tx.support` or a FHIR-version-specific
/// `fhir.tx.support.rN` package (NOT `fhir.tx.support.tests`), matching FHIRsmith
/// `Provider.isTxSupportPackage` (`tx/provider.js`, `05a916c9`).
pub fn is_tx_support_package(name: &str) -> bool {
    let base = name.split_once('#').map_or(name, |(b, _)| b);
    base == "fhir.tx.support"
        || base
            .strip_prefix("fhir.tx.support.r")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn procedural(system: &str) -> bool {
    matches!(system, UCUM | MIME | LANG | URI | HGVS)
}
impl Catalog {
    /// Whether this server supports the code system itself:
    /// - configured via `special_code_systems` -> `Some("configuration")`
    /// - backed by a loaded edition, procedural provider, or bundled finite provider -> `Some("provider")`
    ///
    /// Mirrors FHIRsmith `Provider.specialCodeSystem` + `modules.tx.specialCodeSystems` (`05a916c9`).
    /// A CodeSystem resource, fhir.tx.support's included, is not special unless configured
    /// (FHIRsmith `147b8e56`: other packages have copies of some, in other versions, and
    /// clients send those).
    pub fn special_code_system(&self, url: &str) -> Option<&'static str> {
        let u = url.split('|').next().unwrap_or("");
        if u.is_empty() {
            return None;
        }
        if self.special_code_systems.contains(u) {
            return Some("configuration");
        }
        if self.editions_by_url.contains_key(u)
            || procedural(u)
            || BUILTINS.iter().any(|b| field(&b.resource, "url") == u)
        {
            return Some("provider");
        }
        None
    }

    /// Refuse an inline `CodeSystem` (`tx-resource`, `codeSystem`, `valueSet`) that this server
    /// supports itself (FHIRsmith `TerminologyWorker.refuseSpecialCodeSystem`, `05a916c9`).
    pub fn refuse_special_code_system(
        &self,
        resource_type: &str,
        url: Option<&str>,
        version: Option<&str>,
    ) -> Result<(), TxError> {
        if resource_type != "CodeSystem" {
            return Ok(());
        }
        let Some(raw_url) = url else {
            return Ok(());
        };
        let base_url = raw_url.split('|').next().unwrap_or("");
        if self.special_code_system(base_url).is_none() {
            return Ok(());
        }
        let what = match version.filter(|v| !v.is_empty()) {
            Some(v) => format!("{base_url}|{v}"),
            None => base_url.to_owned(),
        };
        let admin = self
            .administrator_email
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("the administrator of this server");
        let message = format!(
            "This server supports the code system {what} itself, so it is not to be sent (as a tx-resource): leave it out, and the server uses its own. Only a user who is logged in, with the role 'upload-special-code-systems', may send it. If you believe you really need to, consult the server's administrator ({admin})"
        );
        Err(TxError::new(403, "forbidden", message)
            .with_terminology("invalid-data", "TX_SPECIAL_CODE_SYSTEM_SENT"))
    }

    /// Refuse any special `CodeSystem` supplied in `tx-resource`, `valueSet`, or `codeSystem`
    /// parameters (and for `$batch-validate-code`, inside nested `validation` Parameters too).
    pub fn refuse_special_in_params<'a>(
        &self,
        params: &'a Value,
        batch: bool,
        resolve: impl Fn(&'a Value) -> Option<&'a Value>,
    ) -> Result<(), TxError> {
        let check_list = |entries: &'a [Value]| -> Result<(), TxError> {
            for entry in entries {
                if matches!(
                    crate::parameter_name(entry),
                    Some("tx-resource" | "valueSet" | "codeSystem")
                ) && let Some(raw) = entry.get("resource")
                {
                    let res = resolve(raw).unwrap_or(raw);
                    self.refuse_special_code_system(
                        field(res, "resourceType"),
                        res.get("url").and_then(Value::as_str),
                        res.get("version").and_then(Value::as_str),
                    )?;
                }
            }
            Ok(())
        };
        let entries = list(params, "parameter");
        check_list(entries)?;
        if batch {
            for entry in entries {
                if crate::parameter_name(entry) == Some("validation")
                    && let Some(nested) = entry.get("resource")
                {
                    check_list(list(nested, "parameter"))?;
                }
            }
        }
        Ok(())
    }

    /// The systems whose installed editions' grammars answer `?fhir_vs` URLs
    /// (`implicitValueSets` `{"grammar":"fhir_vs"}`).
    pub(crate) fn grammar_value_set_systems(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for e in self.editions.iter() {
            let system = field(&e.meta, "url").to_owned();
            if e.config
                .reading
                .implicit_value_sets
                .contains(&crate::edition::reading::ValueSetTemplate::Grammar)
                && !out.contains(&system)
            {
                out.push(system);
            }
        }
        out
    }
}
/// What a deployment's manifest assigns an edition beside its file, without changing
/// the file: each, when given, takes precedence over what the file says: the `id` and
/// `name` of its `code_system.resource`, the `$lookup` name its `compatibility.lookupNameIsTitle`
/// and meta `titles` select, and `code_system.name`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct EditionOverrides {
    /// The id the edition's CodeSystem is listed and read under.
    pub id: Option<String>,
    /// `CodeSystem.name` of the resource the catalog lists and reads for the edition.
    pub name: Option<String>,
    /// The `name` `$lookup` reports for a code of the edition, in every language.
    pub lookup_name: Option<String>,
    /// When true, this edition is never selected as the default version and only answers
    /// requests that explicitly name its version (FHIRsmith `library.yml` `?` suffix).
    pub named_only: bool,
}

#[derive(Clone)]
enum FactProjection {
    Full,
    /// `Full` without the links a lookup lists only when a property names them (RxNorm).
    /// When `skip_designations` is true, native designations are omitted because `$lookup`
    /// fetches them once via `status_lookup_designations`.
    UnnamedLookup {
        skip_designations: bool,
    },
    /// Full properties with native designations omitted (`property=*` on editions whose
    /// `$lookup` fetches designations once via `status_lookup_designations`).
    FullWithoutDesignations,
    /// Named-property `$lookup`: push `PropertyMask::Named`, `definition`, and
    /// `DesignationMask` down into `Edition::facts_masked`.
    NamedLookup {
        properties: Rc<[String]>,
        definition: bool,
        skip_designations: bool,
    },
    ValidationNames,
    ValidationCodes,
}

/// See `View::unknown_code`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UnknownCode {
    /// The value set can't be expanded: 422 with the `_ERROR` message id.
    Error,
    /// Left out (a filter on it selects nothing), with an `expansion-issue` warning.
    Warning,
}

pub(crate) enum ResourceRef<'a> {
    Borrowed(&'a Value),
    Indexed(Arc<Indexed>),
}
impl std::ops::Deref for ResourceRef<'_> {
    type Target = Value;
    fn deref(&self) -> &Value {
        match self {
            Self::Borrowed(v) => v,
            Self::Indexed(idx) => &idx.resource,
        }
    }
}

pub(crate) enum CodeSystemSource {
    /// Installed native edition (`Source` pointer address).
    Edition(usize),
    /// Base CodeSystem resource (installed or extra/supplied).
    Indexed(Arc<Indexed>),
    /// Procedural or otherwise not backed by an edition/resource.
    None,
}

/// Resources to index from the Parameters envelope when constructing a view.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParameterIndex {
    All,
    WithoutCodeSystem,
    AlreadyIndexed,
}

#[derive(Clone)]
pub struct View {
    pack_scope: u32,
    pub(crate) release: crate::release::Release,
    catalog: Arc<Catalog>,
    extra: Bindings,
    /// Demand-driven request-supplied resource layers (shared behind `Rc` for O(1) `View::clone`).
    lazy_layers: Vec<Rc<LazyExtra>>,
    /// `tx-resource` CodeSystems with `content: example | not-present`, not indexed as
    /// providers, as `(url, version, content)`: `listed_versions` lists them as known but
    /// unusable (worker.js listVersions).
    unindexed_cs: Vec<UnindexedCs>,
    /// The indexes the request's placeholders name (`placeholder`), by number.
    supplied: Rc<Vec<Arc<Indexed>>>,
    requested: Vec<String>,
    langs: Vec<String>,
    /// The quality of each of `langs`.
    langs_quality: Vec<f32>,
    /// The operation does not validate: FHIRsmith's implicit `*` follows the languages
    /// (`with_implicit_wildcard`).
    implicit_wildcard: bool,
    /// The languages are the request's `defaultDisplayLanguage` (no displayLanguage, no
    /// Accept-Language), which FHIRsmith does not read.
    langs_default: bool,
    /// The request's HTTP languages (Accept-Language, else Content-Language: tx/params.js
    /// readParams), which messages are given in.
    http_languages: Option<String>,
    props: Vec<String>,
    all_designations: bool,
    designation_selectors: Vec<String>,
    defer_version_check: bool,
    selection_sources: Option<Rc<RefCell<Vec<String>>>>,
    fact_projection: FactProjection,
    versions: HashMap<(String, String), String>,
    /// Every version rule given, as (parameter name, `url|version`), in order: the request's,
    /// then a value set's embedded ones (`version_rules`).
    version_rules: Vec<(String, String)>,
    /// Incoming request carried `X-FHIRsmith-Ecosystem-Forwarded` (loop prevention).
    ecosystem_forwarded: bool,
    /// Per-request remote provider caches (HGVS, ecosystem, OCL) behind one `Rc`.
    remote: Rc<RemoteState>,
    fact_cache: Rc<RefCell<EditionFactCache>>,
    layer_cache: Rc<RefCell<LayerFactCache>>,
    connections: Rc<RefCell<HashMap<PathBuf, Rc<ReaderLease>>>>,
    control: Option<(Instant, Arc<AtomicBool>)>,
}

/// Map `$lookup` `property` names (matched case-insensitively by `lookup.rs`) to the
/// edition's canonical property/alias names expected by `PropertyMask::Named`.
fn canonicalize_lookup_properties(edition: &Edition, requested: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(requested.len());
    let mut push_unique = |name: &str| {
        if !out.iter().any(|existing: &String| existing == name) {
            out.push(name.to_owned());
        }
    };
    for req in requested {
        let mut matched = false;
        for prop in edition.catalog().by_id.values() {
            if prop.name().eq_ignore_ascii_case(req) {
                push_unique(prop.name());
                matched = true;
            }
            if prop.code.eq_ignore_ascii_case(req) {
                push_unique(&prop.code);
                matched = true;
            }
            for alias in &prop.also_asked_as {
                if alias.eq_ignore_ascii_case(req) {
                    push_unique(alias);
                    matched = true;
                }
            }
        }
        for (alias, _) in &edition.config.property_names.lookup_aliases {
            if alias.eq_ignore_ascii_case(req) {
                push_unique(alias);
                matched = true;
            }
        }
        for (_, map_name) in &edition.config.map_properties {
            if map_name.eq_ignore_ascii_case(req) {
                push_unique(map_name);
                matched = true;
            }
        }
        if let Some((_, prop_name)) = &edition.config.reported_use
            && prop_name.eq_ignore_ascii_case(req)
        {
            push_unique(prop_name);
            matched = true;
        }
        if !matched {
            push_unique(req);
        }
    }
    out
}

impl Catalog {
    pub fn with_pack_fallback(mut self, fallback: Arc<dyn PackFallback>) -> Self {
        self.fallback = Some(fallback);
        self
    }
    pub fn with_pack_routes(mut self, routes: PackRoutes) -> Self {
        self.pack_routes = Some(routes);
        self
    }
}
impl View {
    pub fn with_pack_scope(mut self, scope: u32) -> Self {
        self.pack_scope = scope;
        self
    }
    pub(crate) fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(crate) fn for_expansion(&self) -> Self {
        let mut bound = self.clone();
        bound.selection_sources = Some(Default::default());
        bound
    }

    pub(crate) fn without_selection_sources(&self) -> Self {
        let mut bound = self.clone();
        bound.selection_sources = None;
        bound
    }

    pub(crate) fn selection_supplements(&self) -> Vec<Value> {
        self.selection_sources
            .iter()
            .flat_map(|s| s.borrow().clone())
            .map(Value::String)
            .collect()
    }

    fn record_selection_layer(&self, layer: &Indexed) {
        let Some(sources) = &self.selection_sources else {
            return;
        };
        let canonical = versioned_url(&layer.resource);
        let mut sources = sources.borrow_mut();
        if !sources.contains(&canonical) {
            sources.push(canonical);
        }
    }

    pub(crate) fn for_code_system_batch(&self, code_only: bool) -> Self {
        let mut bound = self.clone();
        // Validation facts belong only to this operation. A later lookup on
        // the caller's snapshot must still have access to every property.
        bound.fact_projection = if code_only && self.langs.is_empty() {
            FactProjection::ValidationCodes
        } else {
            FactProjection::ValidationNames
        };
        bound.fact_cache = Default::default();
        bound
    }
    pub(crate) fn for_validation(&self) -> Self {
        self.clone().into_validation()
    }
    fn into_validation(self) -> Self {
        let mut bound = self;
        bound.defer_version_check = true;
        // Validation reads a concept's code, activity and names, never its
        // relationships. A batch has already chosen its projection and warmed
        // its facts. Lookup facts already read stay with the caller.
        if matches!(bound.fact_projection, FactProjection::Full) {
            bound.fact_projection = FactProjection::ValidationNames;
            bound.fact_cache = Default::default();
        }
        bound
    }
    /// A `$lookup` that names no property: an edition's facts are read without the links it
    /// lists only when a property names them (`Edition::bulk_without_named_links`). When
    /// `skip_designations` is true, native designations are omitted because `$lookup` reads
    /// them once via `status_lookup_designations`. The facts read go into a cache of this
    /// view alone.
    pub(crate) fn for_unnamed_lookup(&self, skip_designations: bool) -> Self {
        let mut bound = self.clone();
        if matches!(bound.fact_projection, FactProjection::Full) {
            bound.fact_projection = FactProjection::UnnamedLookup { skip_designations };
            bound.fact_cache = Default::default();
        }
        bound
    }
    /// A `$lookup` asking for `*` where native designations will be read once via
    /// `status_lookup_designations` (no display languages or supplements active).
    pub(crate) fn for_full_lookup_without_designations(&self) -> Self {
        let mut bound = self.clone();
        if matches!(bound.fact_projection, FactProjection::Full) {
            bound.fact_projection = FactProjection::FullWithoutDesignations;
            bound.fact_cache = Default::default();
        }
        bound
    }
    /// A `$lookup` asking for specific named properties (neither empty nor `*`): push
    /// `PropertyMask::Named`, `definition`, and `DesignationMask` down into SQLite so
    /// unrequested links, literals, children, and designations are not materialized.
    pub(crate) fn for_named_lookup(
        &self,
        properties: Vec<String>,
        definition: bool,
        skip_designations: bool,
    ) -> Self {
        let mut bound = self.clone();
        if matches!(bound.fact_projection, FactProjection::Full) {
            bound.fact_projection = FactProjection::NamedLookup {
                properties: Rc::from(properties),
                definition,
                skip_designations,
            };
            bound.fact_cache = Default::default();
        }
        bound
    }
    /// The view a batch's entries start from: the supplements the batch names at its top
    /// level are dropped, as FHIRsmith passes only its listed globals (`tx-resource`, the
    /// value set or code system, languages) on to the entries
    /// (tx/workers/batch-validate.js `valueSetGlobalNames`, `codeSystemGlobalNames`).
    pub(crate) fn for_batch_entries(&self) -> Self {
        let mut bound = self.clone();
        bound.requested.clear();
        bound
    }
    /// A batch of ValueSet validations: every entry reads validation facts.
    pub(crate) fn for_value_set_batch(&self) -> Self {
        let mut bound = self.clone();
        bound.fact_projection = FactProjection::ValidationNames;
        bound.fact_cache = Default::default();
        bound
    }
    fn edition_facts(
        &self,
        edition: &Edition,
        codes: &[String],
    ) -> Result<HashMap<String, Fact>, TxError> {
        match &self.fact_projection {
            FactProjection::ValidationCodes => edition.bulk_validation_codes(codes),
            FactProjection::ValidationNames => edition.bulk_validation_names(codes),
            FactProjection::Full => edition.facts(codes),
            FactProjection::UnnamedLookup {
                skip_designations: false,
            } => edition.bulk_without_named_links(codes),
            FactProjection::UnnamedLookup {
                skip_designations: true,
            } => {
                let listed_links = edition.catalog().by_id.values().any(|p| {
                    matches!(
                        p.shape,
                        crate::edition::Shape::Link | crate::edition::Shape::Both
                    ) && !edition.config.property_names.named_only.contains(p.name())
                        && !edition
                            .config
                            .property_names
                            .filter_only
                            .iter()
                            .any(|f| f == &p.code)
                });
                let mask = crate::fact::FactMask {
                    definition: true,
                    designations: crate::fact::DesignationMask::None,
                    properties: crate::fact::PropertyMask::All {
                        links: listed_links,
                        postcoordination: true,
                    },
                    property_parts: true,
                };
                edition.facts_masked(codes, &mask)
            }
            FactProjection::FullWithoutDesignations => {
                let mask = crate::fact::FactMask {
                    definition: true,
                    designations: crate::fact::DesignationMask::None,
                    properties: crate::fact::PropertyMask::All {
                        links: true,
                        postcoordination: true,
                    },
                    property_parts: true,
                };
                edition.facts_masked(codes, &mask)
            }
            FactProjection::NamedLookup {
                properties,
                definition,
                skip_designations,
            } => {
                let designations = if *skip_designations {
                    crate::fact::DesignationMask::None
                } else {
                    crate::fact::DesignationMask::All
                };
                if edition.config.postcoordination {
                    // ICD-11 postcoordination axes require `PropFilter::All { postcoordination: true }`.
                    let mask = crate::fact::FactMask {
                        definition: *definition,
                        designations,
                        properties: crate::fact::PropertyMask::All {
                            links: true,
                            postcoordination: true,
                        },
                        property_parts: true,
                    };
                    edition.facts_masked(codes, &mask)
                } else {
                    let canonical = canonicalize_lookup_properties(edition, properties);
                    let mask = crate::fact::FactMask {
                        definition: *definition,
                        designations,
                        properties: crate::fact::PropertyMask::Named {
                            codes: &canonical,
                            need_parent: false,
                        },
                        property_parts: true,
                    };
                    edition.facts_masked(codes, &mask)
                }
            }
        }
        .map_err(TxError::from)
    }
    pub(crate) fn is_validation(&self) -> bool {
        self.defer_version_check
    }
    pub(crate) fn version_matches(&self, system: &str, criteria: &str, candidate: &str) -> bool {
        if criteria == candidate {
            return true;
        }
        // an edition: its file's `version.match` (5.9): `prefix`, a non-empty requested
        // version the file's starts with; `exact`, only the exact version
        if let Some(source) = self.specialized(system, Some(candidate)) {
            return source.config.reading.version.match_
                == crate::edition::reading::VersionMatch::Prefix
                && !criteria.is_empty()
                && candidate.starts_with(criteria);
        }
        // a virtual provider: `cs-virtual.js` `versionIsMoreDetailed`
        if self.virtual_provider(system, Some(candidate)).is_some() {
            return !criteria.is_empty() && candidate.starts_with(criteria);
        }
        // a code system resource: what it declares
        self.base(system, Some(candidate))
            .ok()
            .flatten()
            .is_some_and(|r| resource_version_matches(&r.resource, criteria))
    }

    pub fn with_control(mut self, deadline: Instant, cancelled: Arc<AtomicBool>) -> Self {
        // Distinct cancellation scopes must have exclusive SQLite handles.
        if !self.connections.borrow().is_empty() || Rc::strong_count(&self.connections) > 1 {
            self.connections = Default::default();
        }
        self.control = Some((deadline, cancelled));
        self
    }
    pub fn check(&self) -> Result<(), TxError> {
        if let Some((deadline, c)) = &self.control
            && (c.load(Ordering::Relaxed) || Instant::now() >= *deadline)
        {
            return Err(TxError::new(
                503,
                "timeout",
                "Request cancelled or deadline exceeded",
            ));
        }
        Ok(())
    }
    pub fn with_params(&self, p: &Value) -> Self {
        self.clone().with_params_inner(p, ParameterIndex::All)
    }
    /// Apply a `$batch-validate-code` entry's merged parameters (`bound`) on top of the
    /// batch view's uploaded/cached resources, replacing the outer request's per-operation
    /// parameters so entry-local overrides (e.g. `system-version`) do not collide with the
    /// batch's top-level rules.
    pub(crate) fn with_batch_entry(&self, p: &Value) -> Self {
        let mut base = self.clone();
        base.versions.clear();
        base.version_rules.clear();
        base.props.clear();
        base.designation_selectors.clear();
        base.requested.clear();
        base.langs.clear();
        base.langs_quality.clear();
        base.langs_default = false;
        base.all_designations = false;
        base.with_params_inner(p, ParameterIndex::All)
            .into_validation()
    }
    pub(crate) fn with_params_inner(self, p: &Value, index: ParameterIndex) -> Self {
        let mut v = self;
        // record `tx-resource` CodeSystems with `content: example | not-present` for
        // `listed_versions` (worker.js listVersions)
        for item in list(p, "parameter") {
            if field(item, "name") == "tx-resource"
                && let Some(r) = item.get("resource")
            {
                let supplied = placeholder_number(r).and_then(|n| v.supplied.get(n).cloned());
                let resource = supplied.as_ref().map_or(r, |index| &index.resource);
                if resource["resourceType"] == "CodeSystem"
                    && let Some(content @ ("example" | "not-present")) =
                        resource["content"].as_str()
                    && let Some(url) = resource["url"].as_str()
                {
                    let ver = field(resource, "version").to_owned();
                    let entry = (url.to_owned(), ver, content.to_owned());
                    if !v.unindexed_cs.contains(&entry) {
                        v.unindexed_cs.push(entry);
                    }
                }
            }
        }
        if index != ParameterIndex::AlreadyIndexed {
            let mut added: Vec<Arc<Indexed>> = Vec::new();
            for item in list(p, "parameter") {
                let name = field(item, "name");
                if (matches!(name, "tx-resource" | "valueSet")
                    || (name == "codeSystem" && index == ParameterIndex::All))
                    && let Some(r) = item.get("resource")
                {
                    // (one the request holds as an index already: `placeholder`)
                    let supplied = placeholder_number(r).and_then(|n| v.supplied.get(n).cloned());
                    let resource = supplied.as_ref().map_or(r, |index| &index.resource);
                    if !indexes_parameter(name, resource) {
                        continue;
                    }
                    added.push(match supplied {
                        Some(index) => index,
                        None => v.catalog.index(r),
                    });
                }
            }
            if !added.is_empty() {
                // (the added resources follow the lazy layers' and a resource given again
                // moves: those are held in `extra` first)
                v.materialize_lazy_into_extra();
                // the indexes `extra` holds, by address: a resource given again moves to the end
                let mut held: HashSet<usize> =
                    v.extra.iter().map(|x| Arc::as_ptr(x) as usize).collect();
                for idx in added {
                    if !held.insert(Arc::as_ptr(&idx) as usize) {
                        v.extra.retain(|x| !Arc::ptr_eq(x, &idx));
                    }
                    v.extra.push(idx);
                }
            }
        }
        // the parameters the view reads, in one pass over them (a request may carry many)
        const TAGS: [&str; 6] = [
            "system-version",
            "force-system-version",
            "check-system-version",
            "default-valueset-version",
            "force-valueset-version",
            "check-valueset-version",
        ];
        const LANGS: [&str; 3] = [
            "displayLanguage",
            "__Accept-Language",
            // the HTTP language when there is no Accept-Language (tx/params.js readParams)
            "__Content-Language",
        ];
        let mut hints: [Vec<String>; 6] = Default::default();
        let mut given_langs: [Vec<String>; 3] = Default::default();
        let (mut properties, mut designations, mut supplements) = (vec![], vec![], vec![]);
        for x in list(p, "parameter") {
            let name = field(x, "name");
            if name == "includeDesignations" && x["valueBoolean"] == true {
                v.all_designations = true;
            }
            let Some(text) = primitive(x).and_then(Value::as_str) else {
                continue;
            };
            let text = text.to_owned();
            match name {
                "property" => properties.push(text),
                "designation" => designations.push(text),
                "useSupplement" => supplements.push(text),
                _ => {
                    if let Some(i) = TAGS.iter().position(|t| *t == name) {
                        v.version_rules.push((name.to_owned(), text.clone()));
                        hints[i].push(text);
                    } else if let Some(i) = LANGS.iter().position(|l| *l == name) {
                        given_langs[i].push(text);
                    }
                }
            }
        }
        for (tag, given) in TAGS.iter().zip(hints) {
            for hint in given {
                // (url|version split at the first '|': tx/params.js seeVersionRule)
                if let Some((url, ver)) = hint.split_once('|') {
                    // (the first one given: FHIRsmith reads its rules in order, and another
                    // with a different version is refused, `version_rules`)
                    v.versions
                        .entry(((*tag).into(), url.into()))
                        .or_insert_with(|| ver.into());
                }
            }
        }
        // (each named once: a property or designation given again asks for nothing more)
        let once = |held: &mut Vec<String>, given: Vec<String>| {
            let mut seen: HashSet<String> = held.iter().cloned().collect();
            for g in given {
                if !seen.contains(&g) {
                    seen.insert(g.clone());
                    held.push(g);
                }
            }
        };
        once(&mut v.props, properties);
        once(&mut v.designation_selectors, designations);
        v.requested.extend(supplements);
        v.http_languages = given_langs[1]
            .first()
            .or_else(|| given_langs[2].first())
            .cloned();
        let langs = LANGS
            .into_iter()
            .zip(given_langs)
            .find(|(_, a)| !a.is_empty());
        if let Some((key, l)) = langs {
            v.langs_default = key == "defaultDisplayLanguage";
            let prefs = crate::LanguagePreferences::parse_many(l.iter().map(String::as_str));
            v.langs_quality = prefs.ranges().iter().map(|(_, q)| *q).collect();
            v.langs = prefs
                .ranges()
                .iter()
                .map(|(tag, _)| tag.to_ascii_lowercase())
                .collect();
            v.apply_implicit_wildcard();
        }
        v
    }
    /// The view of an operation that does not validate: FHIRsmith adds `*` at quality 0.01 to
    /// the languages it reads (library/languages.js fromAcceptLanguage, `addWildcard` =
    /// !validating), which matches the code system's own display first, so a requested
    /// language of a lower quality is never reached; the views made from it read their
    /// languages so too.
    pub(crate) fn with_implicit_wildcard(&self) -> Self {
        let mut v = self.clone();
        v.implicit_wildcard = true;
        v.apply_implicit_wildcard();
        v
    }
    /// Whether the request named display languages.
    pub(crate) fn names_languages(&self) -> bool {
        !self.langs.is_empty()
    }
    pub(crate) fn requested_langs(&self) -> &[String] {
        if self.langs_default { &[] } else { &self.langs }
    }
    fn apply_implicit_wildcard(&mut self) {
        if !self.implicit_wildcard || self.langs.iter().any(|l| l == "*") {
            return;
        }
        let keep = self
            .langs_quality
            .iter()
            .take_while(|q| **q >= 0.01)
            .count();
        self.langs.truncate(keep);
        self.langs_quality.truncate(keep);
    }
    pub(crate) fn with_term_languages(&self, languages: &str) -> Self {
        self.with_params(&json!({"resourceType":"Parameters","parameter":[
            {"name":"displayLanguage","valueCode":languages}
        ]}))
    }
    pub(crate) fn has_required_supplements(&self) -> bool {
        !self.requested.is_empty()
    }

    pub(crate) fn requested_supplements(&self) -> &[String] {
        &self.requested
    }

    /// Within a compiled validation tree, imports inherit the parent view and
    /// can only add supplements. This is not a comparison of unrelated views.
    pub(crate) fn same_validation_supplements(&self, child: &Self) -> bool {
        self.requested == child.requested
    }

    pub fn with_required(&self, required: &[String]) -> Result<Self, TxError> {
        let mut v = self.clone();
        // Record required supplements without failing eagerly during compose compilation:
        // FHIRsmith (tx/workers/expand.js:2481-2484,2596-2606) collects required supplements
        // up front, walks compose (reporting UNKNOWN_CODESYSTEM_EXP or stopping on a full
        // page first), and checks unused/missing supplements in `check_required_for` after.
        for s in required {
            if !v.requested.contains(s) {
                v.requested.push(s.clone());
            }
        }
        Ok(v)
    }
    /// Whether a value set has `id` as its resource id: FHIRsmith's package value set maps
    pub(crate) fn expression_relation(
        &self,
        version: Option<&str>,
        a: &str,
        b: &str,
    ) -> Result<&'static str, TxError> {
        let unsupported = || {
            TxError::unsupported(format!(
                "Unable to determine the subsumption relationship between '{a}' and '{b}': at least one is a postcoordinated expression and no relationship follows from comparing their normal forms. Establishing that there is no relationship would require classification, which this server does not do, so no outcome is returned rather than one that may be wrong"
            ))
            .with_terminology("cannot-determine", "")
        };
        let source = self
            .specialized(crate::edition::SCT, version)
            .ok_or_else(unsupported)?;
        self.edition(source)?
            .expression_relation(a, b)
            .map_err(|e| {
                if e.as_str() == "Cannot determine SNOMED expression subsumption" {
                    unsupported()
                } else if e.as_str().starts_with("Unknown expression concept")
                    || e.as_str().starts_with("Not a valid expression:")
                {
                    TxError::new(404, "code-invalid", e.to_string())
                        .with_terminology("invalid-code", "Unknown_Code_in_Version")
                } else {
                    TxError::from(e)
                }
            })
    }
    pub(crate) fn subsumption(
        &self,
        system: &str,
        version: Option<&str>,
        a: &str,
        b: &str,
    ) -> Result<&'static str, TxError> {
        match self.subsumption_relation(system, version, a, b)? {
            Subsumption::Outcome(outcome) => Ok(outcome),
            Subsumption::Cyclic(err) => Err(err.into()),
        }
    }
    pub(crate) fn subsumption_relation(
        &self,
        system: &str,
        version: Option<&str>,
        a: &str,
        b: &str,
    ) -> Result<Subsumption, TxError> {
        if a == b {
            return Ok(Subsumption::Outcome("equivalent"));
        }
        if let Some(source) = self.specialized(system, version) {
            let edition = self.edition(source)?;
            // (an edition with no hierarchy: every pair of different codes is not-subsumed)
            if edition.catalog().hierarchy.is_none() {
                return Ok(Subsumption::Outcome("not-subsumed"));
            }
            return edition
                .subsumption(a, b)
                .map(Subsumption::Outcome)
                .map_err(TxError::from);
        }
        if let Some(vp) = self.virtual_provider(system, version) {
            return Err(vp.not_supported("subsumesTest"));
        }
        if procedural(system) {
            return self
                .catalog
                .registries
                .subsumption(system, a, b)
                .map(Subsumption::Outcome);
        }
        let base = self
            .base(system, version)?
            .ok_or_else(|| TxError::unsupported("No hierarchy provider"))?;
        // UPSTREAM-BUG-004: tx/cs/cs-cs.js subsumesTest does not check hierarchyMeaning
        // (part-of / grouped-by are treated as subsumption hierarchies), as `$compare` asks
        // it; `$subsumes` refuses such a code system before (`engine::subsumes`).
        if !self
            .parity()
            .reproduces(crate::parity::Bug::IgnoresHierarchyMeaning)
            && !matches!(field(&base.resource, "hierarchyMeaning"), "" | "is-a")
        {
            return Err(TxError::unsupported(format!(
                "The hierarchy of '{system}' does not describe is-a relationships"
            )));
        }
        let covers = |parent: &str, child: &str| {
            let unqualified = if system == ICF {
                child.split(['.', '+']).next().unwrap_or(child)
            } else {
                child
            };
            unqualified == parent || base.descendants_test(unqualified, parent)
        };
        match (covers(a, b), covers(b, a)) {
            (true, true) => Ok(Subsumption::Cyclic(
                crate::edition::EditionError::CyclicHierarchy(format!(
                    "Cyclic hierarchy between '{a}' and '{b}' in '{system}'"
                )),
            )),
            (true, false) => Ok(Subsumption::Outcome("subsumes")),
            (false, true) => Ok(Subsumption::Outcome("subsumed-by")),
            (false, false) if field(&base.resource, "content") == "complete" => {
                Ok(Subsumption::Outcome("not-subsumed"))
            }
            _ => Err(TxError::unsupported(format!(
                "Incomplete hierarchy for '{system}'"
            ))),
        }
    }
    /// `$closure` (`crate::closure`): how each of `codes[new_from..]` (codes of `system` as
    /// the code system writes them) relates to every code before it, as
    /// `subsumption(new, old)` answers; the pairs it says are `not-subsumed` are left out.
    /// An installed edition answers from two reads per added code
    /// (`Edition::closure_relations`), a code system resource from each concept's
    /// ancestors, read once; anything else is asked pair by pair.
    pub(crate) fn closure_relations(
        &self,
        system: &str,
        version: Option<&str>,
        codes: &[String],
        new_from: usize,
    ) -> Result<Vec<crate::edition::ClosureRelation>, TxError> {
        if let Some(vp) = self.virtual_provider(system, version) {
            return Err(vp.not_supported("subsumesTest"));
        }
        let mut relations = Vec::new();
        let mut pairs_of: Option<HashSet<usize>> = None;
        if let Some(source) = self.specialized(system, version) {
            if self.edition(source)?.catalog().hierarchy.is_none() {
                // (every pair of different codes is not-subsumed: `subsumption`)
                return Ok(relations);
            }
            if let Some((found, unresolved)) = self
                .edition(source)?
                .closure_relations(codes, new_from)
                .map_err(TxError::from)?
            {
                relations = found;
                pairs_of = Some(unresolved.into_iter().collect());
            }
        } else if let Some(base) = (!procedural(system) && system != ICF && system != HGVS)
            .then(|| self.base(system, version))
            .transpose()?
            .flatten()
            .filter(|b| {
                // (a hierarchy that is not is-a relates nothing: `engine::closure::relate`)
                matches!(field(&b.resource, "hierarchyMeaning"), "" | "is-a")
                    && field(&b.resource, "content") == "complete"
            })
        {
            // each concept's ancestors, and the concepts of the table below each code
            let ancestors: Vec<HashSet<&str>> = codes
                .iter()
                .map(|code| {
                    let mut seen = HashSet::new();
                    let mut todo = vec![code.as_str()];
                    while let Some(c) = todo.pop() {
                        for p in base.parents_of(c).into_iter().flatten() {
                            if seen.insert(p.as_str()) {
                                todo.push(p);
                            }
                        }
                    }
                    seen
                })
                .collect();
            let at: HashMap<&str, usize> = codes
                .iter()
                .enumerate()
                .map(|(n, c)| (c.as_str(), n))
                .collect();
            let mut below: HashMap<&str, Vec<usize>> = HashMap::new();
            for (n, up) in ancestors.iter().enumerate() {
                for a in up {
                    below.entry(a).or_default().push(n);
                }
            }
            for n in new_from..codes.len() {
                let code = codes[n].as_str();
                let under: HashSet<usize> = below
                    .get(code)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&m| m < n)
                    .collect();
                for &m in &under {
                    if ancestors[n].contains(codes[m].as_str()) {
                        return Err(crate::edition::EditionError::CyclicHierarchy(format!(
                            "Cyclic hierarchy between '{code}' and '{}' in '{system}'",
                            codes[m]
                        ))
                        .into());
                    }
                    relations.push((n, m, "subsumes"));
                }
                for a in &ancestors[n] {
                    if let Some(&m) = at.get(a).filter(|&&m| m < n && *a != code) {
                        relations.push((n, m, "subsumed-by"));
                    }
                }
            }
            return Ok(relations);
        }
        for n in new_from..codes.len() {
            for m in 0..n {
                if pairs_of
                    .as_ref()
                    .is_some_and(|p| !p.contains(&n) && !p.contains(&m))
                {
                    continue;
                }
                self.check()?;
                match self.subsumption(system, version, &codes[n], &codes[m])? {
                    "not-subsumed" => {}
                    outcome => relations.push((n, m, outcome)),
                }
            }
        }
        Ok(relations)
    }
    /// `$closure`: the display of each code, as FHIRsmith's providers give a concept's
    /// (`display(context)`): an installed edition's stored display, unless a supplement
    /// applies or LOINC is asked for in another language than English (tx/sqlite-v2/
    /// provider.js display); a code system resource's in the request's languages, as a
    /// lookup shows it (tx/cs/cs-cs.js display).
    pub(crate) fn closure_displays(
        &self,
        system: &str,
        version: &str,
        codes: &[String],
    ) -> Result<HashMap<String, String>, TxError> {
        let v = nonempty(version);
        // Only fast-path stored_displays when no specific language was requested (empty or `*`);
        // any explicit displayLanguage / Accept-Language (e.g. `nl` on SNOMED NL, `en-GB` on
        // SNOMED UK, or non-English LOINC/ICD-11) resolves preferred designations via `facts()`,
        // matching tx/workers/closure.js `preferredDesignation(txp.workingLanguages())`.
        let no_lang = self.langs.iter().all(|l| l == "*");
        if self.specialized(system, v).is_some()
            && self.layers(system, version).is_empty()
            && no_lang
        {
            return self.stored_displays(system, v, codes);
        }
        // tx/workers/closure.js (3eccc57e): uses designations.preferredDesignation(), which
        // picks UCUM's base code designation (e.g. "min-1") over ucum.analyse() ("(minute ^ -1)")
        // unless a supplement supplies a preferred designation.
        if system == crate::procedural::UCUM && self.layers(system, version).is_empty() {
            return Ok(codes.iter().map(|c| (c.clone(), c.clone())).collect());
        }
        Ok(self
            .facts(system, v, codes)?
            .into_iter()
            .filter_map(|(code, fact)| Some((code, fact.display()?.to_owned())))
            .collect())
    }
    pub(crate) fn snomed_reference_set(
        &self,
        v: Option<&str>,
        code: &str,
    ) -> Result<bool, TxError> {
        let Some(src) = self.specialized(SCT, v) else {
            return Ok(false);
        };
        self.edition(src)?.is_refset(code).map_err(TxError::from)
    }
    /// The codes of an edition's reference sets with members, sorted as text.
    pub(crate) fn snomed_reference_sets(&self, v: Option<&str>) -> Result<Vec<String>, TxError> {
        let Some(src) = self.specialized(SCT, v) else {
            return Ok(vec![]);
        };
        self.edition(src)?.refset_codes().map_err(TxError::from)
    }
    /// Whether `$lookup` should load designations via `status_lookup_designations` for `code`:
    /// always on SNOMED CT (`snomed_grammar`), or when `code` itself has inactive `item` rows
    /// (indexed by `item_concept`, never a global `SCAN item`).
    pub(crate) fn has_status_designations_for(
        &self,
        system: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<bool, TxError> {
        let Some(src) = self.specialized(system, v) else {
            return Ok(false);
        };
        if src.config.snomed_grammar {
            return Ok(true);
        }
        self.edition(src)?
            .concept_has_inactive_items(code)
            .map_err(TxError::from)
    }
    /// Concept-local indexed check for `item(kind=0, use_id IS NULL)` on `code` (never a global scan).
    pub(crate) fn concept_has_item_without_use(
        &self,
        system: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<bool, TxError> {
        let Some(src) = self.specialized(system, v) else {
            return Ok(false);
        };
        self.edition(src)?
            .concept_has_item_without_use(code)
            .map_err(TxError::from)
    }
    /// A concept's designations as `$lookup` lists them where inactive ones are listed with
    /// their status (`Edition::lookup_designations`), using concept-local indexed checks.
    pub(crate) fn status_lookup_designations(
        &self,
        system: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<Option<Vec<Designation>>, TxError> {
        let Some(src) = self.specialized(system, v) else {
            return Ok(None);
        };
        let ed = self.edition(src)?;
        if !src.config.snomed_grammar
            && !ed
                .concept_has_inactive_items(code)
                .map_err(TxError::from)?
        {
            return Ok(None);
        }
        ed.lookup_designations(code).map_err(TxError::from)
    }
    /// Every name of a concept, retired ones included, in display order, where FSN/synonym roles
    /// exist and inactive ones are listed with their status; empty otherwise (zero `SCAN item`).
    pub(crate) fn status_display_terms(
        &self,
        system: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<Vec<Designation>, TxError> {
        let Some(src) = self.specialized(system, v) else {
            return Ok(vec![]);
        };
        if !src.config.has_fsn_or_synonym_role() {
            return Ok(vec![]);
        }
        let ed = self.edition(src)?;
        if !src.config.snomed_grammar
            && !ed
                .concept_has_inactive_items(code)
                .map_err(TxError::from)?
        {
            return Ok(vec![]);
        }
        ed.display_terms(code).map_err(TxError::from)
    }
    /// Whether `term` is a retired name of the concept (indexed by `item_concept` on `code`).
    pub(crate) fn retired_status_term(
        &self,
        system: &str,
        v: Option<&str>,
        code: &str,
        term: &str,
    ) -> Result<bool, TxError> {
        let Some(src) = self.specialized(system, v) else {
            return Ok(false);
        };
        self.edition(src)?
            .retired_term(code, term)
            .map_err(TxError::from)
    }
    pub(crate) fn check_ecl(
        &self,
        version: Option<&str>,
        text: &str,
        path: String,
    ) -> Result<(), TxError> {
        let Some(source) = self.specialized(SCT, version) else {
            return Ok(());
        };
        self.edition(source)?.check_ecl(text).map_err(|e| {
            if matches!(
                e,
                crate::edition::EditionError::Timeout(_)
                    | crate::edition::EditionError::EclInterrupted(_)
                    | crate::edition::EditionError::OutOfMemory(_)
                    | crate::edition::EditionError::Storage(_)
            ) {
                return TxError::from(e);
            }
            // (FHIRsmith's texts, translations/Messages.properties INVALID_ECL, UNSUPPORTED_ECL)
            let msg = e.as_str();
            let (id, message) = if let Some(rest) = msg.strip_prefix("Unsupported ECL: ") {
                (
                    "UNSUPPORTED_ECL",
                    format!("The ECL expression is not supported: '{text}': ({rest})"),
                )
            } else if msg.starts_with("Unsupported ECL") {
                (
                    "UNSUPPORTED_ECL",
                    format!("The ECL expression is not supported: '{text}': ({msg})"),
                )
            } else {
                (
                    "INVALID_ECL",
                    format!("Invalid ECL expression: '{text}': ({msg})"),
                )
            };
            // tx/cs/cs-snomed.js:1202,1225 passes location=null on INVALID_ECL / UNSUPPORTED_ECL.
            let _ = path;
            TxError::new(400, "invalid", message).with_terminology("vs-invalid", id)
        })
    }
    /// A concept's items that have a use, as (use code, text, language)
    /// (`Edition::typed_designations`).
    pub(crate) fn typed_designations(
        &self,
        system: &str,
        version: &str,
        code: &str,
    ) -> Option<Vec<(String, String, Option<String>)>> {
        let source = self.specialized(system, nonempty(version))?;
        self.edition(source).ok()?.typed_designations(code).ok()
    }
    pub(crate) fn concrete_attribute(
        &self,
        system: &str,
        version: Option<&str>,
        prop: &str,
    ) -> Result<bool, TxError> {
        let Some(source) = self.specialized(system, version) else {
            return Ok(false);
        };
        Ok(self.edition(source)?.concrete_attribute(prop))
    }

    /// Whether the installed edition of `system` has the snomed grammar (meta `grammar`).
    pub(crate) fn snomed_grammar(&self, system: &str) -> bool {
        self.edition_config(system, "")
            .is_some_and(|c| c.snomed_grammar)
    }
    /// The systems whose installed editions state implicit value sets (`implicitValueSets`),
    /// in the order of the editions.
    pub(crate) fn value_set_template_systems(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for e in self.catalog.editions.iter() {
            let system = field(&e.meta, "url").to_owned();
            if !e.config.reading.implicit_value_sets.is_empty() && !out.contains(&system) {
                out.push(system);
            }
        }
        out
    }
    /// The message an installed edition's `compatibility` member names (`member` picks it), for
    /// `code`, in the request's HTTP languages; None where the edition names none.
    pub(crate) fn edition_message(
        &self,
        system: &str,
        version: Option<&str>,
        member: impl Fn(
            &crate::edition::reading::Compatibility,
        ) -> Option<&crate::edition::reading::MessageRef>,
        code: &str,
    ) -> Option<String> {
        let s = self.specialized(system, version.and_then(nonempty))?;
        let m = member(&s.config.reading.compatibility)?;
        let url = s.meta["url"].as_str().unwrap_or(system);
        let edition_version = s.meta["version"].as_str().unwrap_or_default();
        Some(m.render(self.http_languages.as_deref(), code, url, edition_version))
    }
    /// The edition's own configuration, when an installed edition serves the system.
    pub(crate) fn edition_config(
        &self,
        system: &str,
        version: &str,
    ) -> Option<&crate::edition::Config> {
        self.specialized(system, nonempty(version))
            .map(|s| &s.config)
    }
    /// Any installed edition's configuration for `system` (including `named_only` editions,
    /// preferring non-`named_only` first), for inspecting system-wide schema metadata such as
    /// `implicitValueSets` or `version.partial`.
    pub(crate) fn any_edition_config(&self, system: &str) -> Option<&crate::edition::Config> {
        let of_url = self.catalog.editions_by_url.get(system)?;
        of_url
            .iter()
            .map(|&i| &self.catalog.editions[i])
            .find(|e| !e.named_only)
            .or_else(|| of_url.first().map(|&i| &self.catalog.editions[i]))
            .map(|e| &e.config)
    }
    /// Latest installed edition version for `system` starting with `prefix`, preferring
    /// non-`named_only` editions over `named_only` ones (tx/library/implicit-valuesets.js).
    pub(crate) fn latest_edition_version_with_prefix(
        &self,
        system: &str,
        prefix: &str,
    ) -> Option<String> {
        let of_url = self.catalog.editions_by_url.get(system)?;
        let regular = of_url
            .iter()
            .map(|&i| &self.catalog.editions[i])
            .filter(|e| !e.named_only)
            .map(|e| field(&e.meta, "version"))
            .filter(|v| v.starts_with(prefix))
            .max();
        regular
            .or_else(|| {
                of_url
                    .iter()
                    .map(|&i| &self.catalog.editions[i])
                    .map(|e| field(&e.meta, "version"))
                    .filter(|v| v.starts_with(prefix))
                    .max()
            })
            .map(str::to_owned)
    }
    /// Systems whose installed edition declares a grammar `grammar` picks out (an expansion
    /// of all of it is open).
    pub(crate) fn grammar_systems(
        &self,
        grammar: impl Fn(&crate::edition::Config) -> bool,
    ) -> Vec<String> {
        let mut systems: Vec<String> = self
            .catalog
            .editions
            .iter()
            .filter(|e| grammar(&e.config))
            .filter_map(|e| e.meta["url"].as_str().map(str::to_owned))
            .collect();
        systems.sort();
        systems.dedup();
        systems
    }
    /// The most codes of the system's edition an expansion lists or walks
    /// (`expansionLimits.maxCodes`; 0: no limit, or no edition serves it).
    pub(crate) fn expansion_limit(&self, system: &str, version: &str) -> usize {
        self.specialized(system, nonempty(version))
            .and_then(|s| s.config.reading.expansion_limits.max_codes)
            .unwrap_or(0)
    }
    pub(crate) fn uses_native_edition(&self, system: &str, version: &str) -> bool {
        self.specialized(system, nonempty(version)).is_some()
    }
    pub fn has_native_edition(&self, system: &str, version: &str) -> bool {
        self.source(system, Some(version)).is_some()
    }
    /// Whether this edition's expansion rows are never nested under a parent: a native
    /// edition whose file says so (`compatibility.expansionNeverNests`: SNOMED CT, LOINC), or
    /// one with no hierarchy (catalog: no `subsumption` property; RxNorm) with no supplement
    /// in force that could add one. Its rows then read the flat facts.
    pub(crate) fn rows_never_nest(&self, system: &str, version: &str) -> bool {
        let Some(source) = self.source(system, Some(version)) else {
            return false;
        };
        source.config.reading.compatibility.expansion_never_nests
            || source.config.hierarchy_is_tree == Some(false)
            || (self
                .specialized(system, nonempty(version))
                .and_then(|s| self.edition(s).ok())
                .is_some_and(|e| e.catalog().hierarchy.is_none())
                && self.layers(system, version).is_empty())
    }
    /// The reason a provider's locate gives for an empty code: a code system resource's
    /// (tx/cs/cs-cs.js) differs from every other provider's.
    pub fn empty_code_reason(&self, system: &str, version: &str) -> &'static str {
        if self.has_native_edition(system, version) || procedural(system) {
            "Empty code"
        } else {
            "Empty or invalid code"
        }
    }

    /// Content supported for the default release, as reported by R5 TerminologyCapabilities.
    pub fn terminology_content(&self, system: &str) -> &str {
        let version = self.system_default(system);
        if self.specialized(system, version).is_some() || procedural(system) {
            return "complete";
        }
        match self
            .base(system, version)
            .ok()
            .flatten()
            .as_deref()
            .and_then(|base| base.resource["content"].as_str())
        {
            Some("complete") => "complete",
            Some("fragment") => "fragment",
            Some("example") => "example",
            Some("supplement") => "supplement",
            _ => "not-present",
        }
    }
}

// Exact, point-only projections. The normal compose evaluator still owns all
// include, exclude, version, inactive and imported ValueSet semantics.
pub trait PointProvider: Send + Sync {
    fn handles(&self, system: &str, version: Option<&str>) -> bool;
    fn lookup(&self, system: &str, version: Option<&str>, code: &str) -> Result<Option<Value>, TxError>;
    fn matches(&self, system: &str, version: Option<&str>, code: Option<&str>, filters: &[Value]) -> Result<bool, TxError>;
}
impl Catalog {
    pub fn with_point_provider(mut self, provider: Arc<dyn PointProvider>) -> Self {
        self.point = Some(provider);
        self
    }
}
impl View {
    pub(crate) fn point(&self, sys: &str, v: Option<&str>) -> Option<&dyn PointProvider> {
        self.catalog.point.as_deref().filter(|p| p.handles(sys, v))
    }
}
