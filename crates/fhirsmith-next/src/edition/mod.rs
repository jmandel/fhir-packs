//! Read-only reader for the FHIRsmith sqlite-v2 single-edition format.
mod alias_codes;
mod associations;
pub mod bitmap;
mod closure;
pub(crate) use closure::Relation as ClosureRelation;
pub(crate) mod cpt_grammar;
pub const CPT: &str = "http://www.ama-assn.org/go/cpt";
mod ecl;
mod error;
pub use error::EditionError;
mod excluding;
pub(crate) use excluding::Bits;
pub(crate) use facts::Names;
pub(crate) use filters::DisplayTexts;
pub(crate) use filters::EditionOfSource;
mod expression;
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use ecl::single_hierarchy as ecl_single_hierarchy;
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use expression::{
    EditionTarget, exercise_parser as exercise_scg_parser, expression_syntax,
    fhirsmith_grammar_error, snomed_edition_name, snomed_release_key,
};
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use format1::Presentation as Format1Presentation;
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use id_set::IdSet as FuzzIdSet;
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use postcoordination::exercise_parser as exercise_icd11_parser;
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use regex_literals::required_literals as regex_required_literals;
mod facts;
mod maps;
pub(crate) use maps::Translation;
pub mod file_facts;
mod filters;
mod format1;
#[cfg(test)]
pub(crate) use format1::test_file;
pub(crate) mod filter_rows;
pub(crate) use format1::{PresentedPart, Shape};
mod id_set;
mod native_filters;
#[cfg(test)]
mod omop;
pub(crate) mod order;
mod postcoordination;
mod property_names;
pub mod reading;
mod regex_literals;
pub mod typed;
mod typed_bulk;
pub(crate) use native_filters::NativeFilters;
pub(crate) use typed_bulk::MappedDisplays;
#[cfg(test)]
mod derived_probe;
mod search;
mod selection;
mod stored;

mod caches;
mod filter_eval;
mod paging;
pub(crate) use caches::{EditionShared, LiveIds};
use caches::{FoldedNameSource, ProbeBitsCache};
#[cfg(test)]
use caches::{
    LanguageNamesOf, MAX_CONCURRENT_LANGUAGE_BUILDS, MAX_LANGUAGE_NAME_CACHE,
    PROBE_BITS_MAX_ENTRIES, PROBE_BITS_MAX_WORDS, try_acquire_build_slot,
};
pub(crate) use filter_eval::IdFilter;
use filter_eval::Membership;
use rusqlite::{Connection, OpenFlags, OptionalExtension, ToSql, params};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
pub const LOINC: &str = "http://loinc.org";
pub const SCT: &str = "http://snomed.info/sct";
/// A `constraint = *` filter carrying this key is listed in the stored walk order (the implicit
/// all-SNOMED CT value set), not in concept id order.
pub const WALK_ORDER: &str = "__walkOrder";
/// A filter carrying this key that reads on to a list (`filter.then_link`) is listed in the
/// list's order: the `enumerate` filter of an implicit value set template (4.6).
pub const LIST_ORDER: &str = "__listOrder";
pub const RXN: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
pub const NDC: &str = "http://hl7.org/fhir/sid/ndc";
pub(crate) type Id = u32;
pub(crate) use id_set::IdSet as Set;

type Result<T> = std::result::Result<T, EditionError>;
/// Why a reference set whose members are descriptions (a relation with role `language`)
/// cannot be read where concepts are wanted (`what`: ECL `^`, `concept in`).
pub(crate) fn description_members(code: &str, what: &str) -> String {
    format!(
        "The members of reference set {code} are descriptions, not concepts, so {what} cannot be evaluated for it"
    )
}

// Dynamic SQL also binds arrays through &dyn ToSql. Give SQLite a fresh
// strong reference in that case; the statement owns it until reset/finalize.
#[derive(Clone, Debug)]
pub(crate) struct Array(rusqlite::vtab::array::Array);
impl std::ops::Deref for Array {
    type Target = Vec<rusqlite::types::Value>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl ToSql for Array {
    fn to_sql(&self, a: rusqlite::types::Assign) -> rusqlite::Result<()> {
        self.0.clone().into_sql(a)
    }
    fn into_sql(self, a: rusqlite::types::Assign) -> rusqlite::Result<()> {
        self.0.into_sql(a)
    }
}
fn sql_array(values: impl IntoIterator<Item = impl Into<rusqlite::types::Value>>) -> Array {
    Array(std::rc::Rc::new(
        values.into_iter().map(Into::into).collect(),
    ))
}

fn sql_codes(codes: impl IntoIterator<Item = impl AsRef<str>>) -> Array {
    sql_array(codes.into_iter().map(|code| code.as_ref().to_owned()))
}

pub(super) fn absorb(into: &mut Set, other: Set) {
    into.absorb(other);
}
pub(crate) fn snomed_list_codes(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|code| !code.is_empty())
}

fn err(e: rusqlite::Error) -> EditionError {
    EditionError::from(e)
}

pub struct Edition {
    /// The edition's lazily built shared structures (`EditionShared`), set by the reader pool.
    pub(crate) shared: std::sync::Arc<EditionShared>,
    pub(crate) reuse: std::sync::Arc<crate::reuse::Reuse>,
    /// The kept display texts of the pool's editions and this edition's file
    /// (`DisplayTexts`), set by the reader pool.
    pub(crate) display_texts: Option<(std::sync::Arc<DisplayTexts>, std::path::PathBuf)>,
    db: Connection,
    progress: Progress,
    word_index: Option<search::WordSource>,
    pub system: String,
    pub version: String,
    pub name: String,
    control: std::cell::RefCell<
        Option<(
            crate::clock::Instant,
            std::sync::Arc<std::sync::atomic::AtomicBool>,
            std::time::Duration,
        )>,
    >,
    /// Per-ECL evaluation time limit configured by the server (`0` / `None`: unlimited).
    ecl_time_limit: std::cell::Cell<Option<std::time::Duration>>,
    /// Active ECL evaluation deadline and budget duration while evaluating an ECL expression.
    ecl_deadline: std::cell::Cell<Option<(crate::clock::Instant, std::time::Duration)>>,
    /// The server's parity profile, set for each lease (`crate::parity`). With its
    /// `expansion_order`, broad SNOMED CT selections that name concepts are listed as
    /// FHIRsmith does: the concept itself first, then ascending concept order, sorted for
    /// each request. Off, they are read in stored order without a sort.
    pub(crate) parity: crate::parity::Parity,
    shared_filters: Option<(std::sync::Arc<NativeFilters>, [u8; 32])>,
    filters: std::cell::RefCell<HashMap<String, std::sync::Arc<Set>>>,
    probe_bits: std::cell::RefCell<ProbeBitsCache>,
    /// The filter `filter_contains` tested last in this request and its members: concepts
    /// tested one by one against the same filter find it without writing the filter as a key.
    /// Kept when the same filter is tested twice in a row (`last_key`: the key of the filter
    /// tested last), so tests that alternate between filters copy none.
    last_probe: std::cell::RefCell<Option<(Value, Membership)>>,
    last_key: std::cell::RefCell<String>,
    /// The connection's statements are counted into a request trace (crate::trace).
    traced: std::cell::Cell<bool>,
    total: usize,
    active: usize,
    walk: Option<usize>,
    props: std::sync::Arc<HashMap<String, (i64, String)>>,
    pub(crate) config: std::sync::Arc<Config>,
    /// The file's served system and catalog.
    t1: std::sync::Arc<T1>,
}

/// Immutable parsed file metadata and catalog validated when an edition file is first
/// opened (`Catalog::load`). Reused by every subsequent pooled reader connection for the
/// same immutable file so opening a concurrent reader only opens the read-only SQLite
/// connection (~0.3 ms) instead of re-validating schema/metadata and scanning `item`.
pub(crate) struct EditionTemplate {
    word_index: Option<search::WordSource>,
    pub(crate) system: String,
    pub(crate) version: String,
    pub(crate) name: String,
    total: usize,
    active: usize,
    walk: Option<usize>,
    props: std::sync::Arc<HashMap<String, (i64, String)>>,
    pub(crate) config: std::sync::Arc<Config>,
    t1: std::sync::Arc<T1>,
}

/// The file's served system, catalog and meta.
pub(crate) struct T1 {
    cs: i64,
    catalog: format1::Catalog,
    lists: format1::Lists,
    /// `ix_order` has an `active` order (else the active concepts are a prefix of `walk`)
    active_order: bool,
    /// The primary language subtags (lower case) of the served system's items, from meta
    /// `languages` (the importer's list of every item language); None without it.
    item_languages: Option<Vec<String>>,
    /// Each language relation's id and the code of its reference set concept.
    language_refsets: Vec<(i64, String)>,
}

/// How the edition is presented, from its file (`Edition::open_t1`: catalog, the FHIR
/// reading of its meta keys, `code_system.resource`, meta).
#[derive(Clone, Default)]
pub(crate) struct Config {
    /// The file has identifiers that resolve (1: other spellings of a concept's code; 2: codes
    /// of their own).
    aliases: bool,
    /// The grammar `icd11`: postcoordinated expressions, so an expansion of all of it is not
    /// closed.
    pub open_grammar: bool,
    /// The grammar `cpt`: a code may be a base code with `:modifier` codes (`cpt_grammar`), a
    /// whole expansion or a `modified = true` selection is not closed.
    pub cpt_grammar: bool,
    /// Properties every expansion row carries (`property.expansion` = `always`).
    pub expansion_properties: Vec<String>,
    /// The edition's property names: what a request reads, what a row reports and lists.
    pub property_names: property_names::PropertyNames,
    /// The id the catalog lists the edition under (`code_system.resource` id).
    pub catalog_id: Option<String>,
    /// A `$validate-code` of a code in canonical form also reports the alias form as an
    /// output parameter of this name (the identifier scheme's `alias_parameter`).
    pub alias_property: Option<String>,
    /// The URI an expansion declares each listed property with (`property.uri` of the rows an
    /// expansion lists; empty with `compatibility.expansionDeclaresProperties` false).
    pub property_uris: HashMap<String, String>,
    /// The only properties an expansion of `*` lists, in their `expansion_rank` order (None:
    /// no row has an `expansion_rank`).
    pub(crate) expansion_listed: Option<Vec<String>>,
    /// A Coding extension that restates the alias form of its code; `$validate-code`
    /// checks it (the identifier scheme's `alias_extension`).
    pub alias_extension: Option<String>,
    /// `mapping` rows reported by `$lookup` as a Coding property (`mapping.property_id`):
    /// system, property.
    pub map_properties: Vec<(String, String)>,
    /// The code system admits ICD-11 postcoordinated expressions over the records
    /// `postcoordinationAxis` and `postcoordinationRoot` (the grammar `icd11`).
    pub postcoordination: bool,
    /// The implicit ConceptMaps over `mapping` (`implicitMaps` base and maps).
    pub implicit_maps: Option<ImplicitMaps>,
    /// SNOMED CT module dependencies (meta `moduleDependencies`, the module dependency reference
    /// set): module, the module it depends on, source and target effective times.
    pub module_dependencies: Vec<[String; 4]>,
    /// The display of each value of a literal property that the file names one for
    /// (`value_label`; LOINC CLASSTYPE "1" = "Laboratory class"), by property code, in value order.
    pub value_labels: HashMap<String, Vec<(String, String)>>,
    /// The language relations a display is chosen from, in the order they are tried, and the
    /// acceptability that counts as preferred in them (meta `displayContexts`: `relations`,
    /// `preferred`; SNOMED CT: the edition's display language reference sets). An English
    /// synonym preferred in an earlier one stands for `en`; another dialect's preferred term is
    /// reported under that dialect's tag.
    pub display_relations: Vec<String>,
    pub display_preferred: Option<String>,
    /// An alias is a code of its own, as valid as the canonical one (`identifier.resolves` =
    /// 2): it is answered under the code as written, as the code of `$lookup`,
    /// `$validate-code` and an enumerated expansion row, and is not a non-normal form.
    pub alias_as_written: bool,
    /// Literal properties a concept reports when it is read through an alias (the identifier
    /// scheme's `alias_literals`, property to value; `{code}` is the canonical code). Each
    /// replaces the concept's values of that property.
    pub alias_literals: Vec<(String, String)>,
    /// The orders FHIRsmith lists this edition in, followed when the parity profile's
    /// `expansion_order` is on (`order::js_order`).
    pub(crate) js_order: order::JsOrder,
    /// The copyright notice `$lookup` lists as a property with
    /// `compatibility.lookupListsCopyright` (`code_system.resource.copyright`).
    pub(crate) lookup_copyright: Option<String>,
    /// A flat expansion row (code, display, status; no designation, property, language or
    /// nesting) is the `concept` row alone (`flat_rows_from_concepts`).
    pub(crate) flat_rows_from_concepts: bool,
    /// A row that shows a display only, in display languages, can be chosen from the items
    /// in those languages (`display_rows_from_language_items`).
    pub(crate) display_rows_from_language_items: bool,
    /// The literal values whose reading is `unlisted` (`conceptStatus`): property id, value.
    pub(crate) unlisted: Vec<(i64, String)>,
    /// The literal values whose reading is `deprecated`: property id, value.
    pub(crate) deprecated: Vec<(i64, String)>,
    /// The literal values whose reading is `notSelectable`: property id, value.
    pub(crate) not_selectable: Vec<(i64, String)>,
    /// `item_use.role`: (use code, role) for the uses with one (`fsn`, `synonym`, `display`).
    pub(crate) use_roles: Vec<(String, String)>,
    /// The uses that give a display in a requested language, by `language_display_rank`.
    pub(crate) language_display_uses: Vec<String>,
    /// `code_system.resource.extension`: the extensions the catalog lists the edition with
    /// (SNOMED CT's web-source).
    pub(crate) resource_extension: Option<Value>,
    /// The item use whose items are a property, not designations, and that property's name
    /// (`item_use.as_property`; LOINC RELATEDNAMES2).
    pub(crate) reported_use: Option<(String, String)>,
    /// The names a text search reads, from `search.names` (None: the file has no search).
    pub(crate) search_names: Option<search::SearchNames>,
    /// The SNOMED CT grammar applies: codes may be post-coordinated expressions, a
    /// `constraint` filter is ECL, and the `expressions` filter selects them (meta `grammar`).
    pub(crate) snomed_grammar: bool,
    /// An expansion's fact read can be narrowed to its `designation` selectors: the rows then
    /// are those of the whole read less the designations not selected. True where every
    /// stored designation is kept and the display designation is added, not chosen among the
    /// stored terms (`compatibility.displayDesignation` = `always`); not where a designation
    /// is dropped for repeating the display or another (`once`), where terms are ranked
    /// against each other (the `snomed` grammar), or where the display designation is not
    /// listed (task 190).
    pub narrowed_designation_read: bool,
    /// `CodeSystem.name` of the resource the catalog lists and reads for the edition
    /// (`code_system.resource` name). Absent: `code_system.name`.
    pub resource_name: Option<String>,
    /// `$lookup`'s `name` (`compatibility.lookupNameIsTitle`: the edition's title, translated
    /// by meta `titles`), set when it is not `code_system.name`.
    pub lookup_name: Option<LookupName>,
    /// How text-search hits of equal score are ordered (`order.searchTies`).
    pub(crate) search_tie_break: order::SearchTieBreak,
    /// The SQL order of a concept's links and literals (`order.links`, `order.literals`).
    pub(crate) link_order_sql: String,
    pub(crate) literal_order_sql: String,
    /// The language of the display designation (5.2.2): `code_system.default_language`, else
    /// `en`.
    pub(crate) display_language: String,
    /// The file's `filter` rows: the filters the code system understands.
    pub(crate) filter_rows: filter_rows::FilterRows,
    /// Whether `ix.ix_set.hierarchyIsTree` is stated in `meta` (PR #520: polyhierarchies
    /// set `false` and never nest expansion rows).
    pub(crate) hierarchy_is_tree: Option<bool>,
    /// The file's FHIR reading (its meta keys of section 4 and `compatibility`).
    pub(crate) reading: reading::Reading,
}

impl Config {
    /// Whether this edition declares any `item_use` row with role `fsn` or `synonym`.
    pub(crate) fn has_fsn_or_synonym_role(&self) -> bool {
        self.use_roles
            .iter()
            .any(|(_, role)| matches!(role.as_str(), "fsn" | "synonym"))
    }
    /// The (reported name, value) pairs of the literal values that read `deprecated`.
    pub(crate) fn deprecated_values(&self) -> impl Iterator<Item = (&str, &str)> {
        self.deprecated.iter().filter_map(|(pid, value)| {
            let name = self.property_names.name_of(*pid)?;
            Some((name, value.as_str()))
        })
    }
    /// The reported name of the `role = 'status'` literal.
    pub(crate) fn status_property(&self) -> Option<&str> {
        self.property_names
            .status_pid()
            .and_then(|pid| self.property_names.name_of(pid))
    }
    /// The file has a `role = 'status'` literal that is never reported (RxNorm `status`).
    pub(crate) fn status_never_reported(&self) -> bool {
        self.property_names.status_row_never_reported
    }
    /// Edition-level prerequisite for `every_designation_has_use`: the display is not listed as
    /// a designation (`compatibility.displayDesignation` `none` or `universal` with SNOMED) and
    /// uses are reported (`designationUse` `source`). Concept-local `use_id IS NULL` is checked
    /// via `Edition::concept_has_item_without_use` (indexed on `concept_id`, never a full scan).
    pub(crate) fn every_designation_has_use_config(&self) -> bool {
        let c = &self.reading.compatibility;
        let no_display_desig = c.display_designation == reading::DisplayDesignation::None
            || (c.display_designation == reading::DisplayDesignation::Universal
                && self.snomed_grammar);
        no_display_desig && c.designation_use == reading::DesignationUse::Source
    }
    /// Whether a `display regex` filter reads the designations (the `display` filter row
    /// reads `designations`), not the display.
    pub(crate) fn display_regex_designations(&self) -> bool {
        self.filter_rows
            .find("display", "regex")
            .is_some_and(|(r, _)| r.reads == [filter_rows::Reads::Designations])
    }
}

/// The `name` a `$lookup` reports: the name in the first requested language that has one
/// (by primary subtag), else the default.
#[derive(Clone, Debug, Default)]
pub(crate) struct LookupName {
    pub default: String,
    /// primary language subtag, name
    pub by_language: Vec<(String, String)>,
}

impl LookupName {
    pub fn pick(&self, languages: &[String]) -> &str {
        languages
            .iter()
            .filter_map(|l| l.split('-').next())
            .find_map(|base| {
                self.by_language
                    .iter()
                    .find(|(lang, _)| lang.eq_ignore_ascii_case(base))
            })
            .map_or(&self.default, |(_, name)| name)
    }
}

/// ConceptMaps the code system implies (FHIRsmith `findImplicitConceptMaps`): `{base}{key}`
/// maps between this code system and the `external_map` rows to `system`, both ways round.
/// The keys also name LOINC's `$lookup` mapping properties.
#[derive(Clone, Debug)]
pub(crate) struct ImplicitMaps {
    pub base: String,
    /// system, key
    pub maps: Vec<(String, String)>,
    /// The maps are reported as used (`used-conceptmap`) as `{base}{used}{key}|{version}`
    /// instead of by their URL, and offered whether or not they translate the code (OMOP:
    /// cs-omop.js `getTranslations`, `findImplicitConceptMaps`).
    pub used: Option<String>,
    /// Maps within this system over one property's mapping rows (`implicitMaps.within`).
    pub within: Vec<reading::PropertyMap>,
    /// Cross-system maps through this system (`implicitMaps.through`).
    pub through: Option<reading::PropertyMap>,
}

impl Config {
    pub fn has_aliases(&self) -> bool {
        self.aliases
    }
    /// Whether a code of the system is a `concept.code` as written, but for a SNOMED CT
    /// expression: no identifier resolves to a concept, and no grammar makes a code of other
    /// codes (ICD-11 postcoordination, CPT modifiers).
    pub fn codes_are_concept_codes(&self) -> bool {
        !self.aliases && !self.postcoordination && !self.cpt_grammar
    }
}

/// Apply the read-only settings for an immutable edition file (`mmap`: map it
/// whole).
///
/// `mmap` maps the whole file (SQLite caps a mapping at 2 GiB) so a page beyond
/// the first is read from the mapping, not with a system call each time. The
/// shared file lock is then taken once and kept (`locking_mode=EXCLUSIVE`),
/// so a statement does not lock the file, look for a journal twice and unlock
/// it again every time -- but only on a rollback-journal file: a WAL database
/// opened read-only fails with a disk I/O error under exclusive locking, so it
/// keeps the default locking.
pub(crate) fn set_read_only(db: &Connection, mmap: bool) -> rusqlite::Result<()> {
    plan_without_bound_values(db)?;
    // (rusqlite keeps 16 prepared statements; a reader uses more, and parsing the evicted
    // ones again was 9% of the CPU of the corpus's small validations; compiled SQL, not
    // answers)
    db.set_prepared_statement_cache_capacity(256);
    db.execute_batch("PRAGMA query_only=ON")?;
    if cfg!(target_arch = "wasm32") || !mmap {
        return db.execute_batch("PRAGMA cache_size=-1024; PRAGMA temp_store=MEMORY");
    }
    if mmap {
        db.execute_batch("PRAGMA mmap_size=2147418112")?;
    }
    let wal = db
        .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?
        .eq_ignore_ascii_case("wal");
    if !wal {
        db.execute_batch("PRAGMA locking_mode=EXCLUSIVE")?;
    }
    Ok(())
}

/// Plan each statement once, without looking at the values bound to it (SQLite's query
/// planner stability guarantee). Otherwise SQLite 3.54 reads the bound value of an
/// equality in a join or with an ORDER BY while planning, and then marks the statement to
/// be planned again whenever that parameter is bound anew or cleared; the statement cache
/// clears the bindings of every statement it hands out, so each use of such a statement
/// parsed and planned it again (task 90).
pub(crate) fn plan_without_bound_values(db: &Connection) -> rusqlite::Result<()> {
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG,
        true,
    )?;
    Ok(())
}

type Progress = std::sync::Arc<
    std::sync::Mutex<(
        Option<crate::clock::Instant>,
        Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    )>,
>;
fn watch(db: &mut Connection) -> Result<Progress> {
    let state: Progress = Default::default();
    let shared = state.clone();
    db.progress_handler(
        4096,
        Some(move || {
            let Ok(g) = shared.lock() else { return true };
            g.1.as_ref()
                .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
                || g.0.is_some_and(|d| crate::clock::Instant::now() >= d)
        }),
    )
    .map_err(err)?;
    Ok(state)
}
pub(crate) fn reader(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    #[cfg(target_arch = "wasm32")]
    return Connection::open_with_flags_and_vfs(path, flags, "pack");
    #[cfg(not(target_arch = "wasm32"))]
    if crate::package_store::virtual_pack::active(path) {
        let db = Connection::open_with_flags_and_vfs(path, flags, "pack")?;
        db.execute_batch("PRAGMA threads=0")?;
        Ok(db)
    } else {
        Connection::open_with_flags(path, flags)
    }
}

pub(crate) fn configure_reader(db: &Connection, path: &Path) -> rusqlite::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    let disk = !crate::package_store::virtual_pack::active(path);
    #[cfg(target_arch = "wasm32")]
    let disk = { let _ = path; false };
    set_read_only(db, disk)
}
impl EditionTemplate {
    pub(crate) fn languages(&self) -> HashSet<String> {
        self.t1.item_languages.iter().flatten().cloned().collect()
    }
}
impl Edition {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_sqlite(path)
    }

    pub(crate) fn open_sqlite(path: &Path) -> Result<Self> {
        Self::open_connection(reader(path).map_err(err)?, path)
    }
    pub fn open_connection(db: Connection, path: &Path) -> Result<Self> {
        configure_reader(&db, path).map_err(err)?;
        rusqlite::vtab::array::load_module(&db).map_err(err)?;
        format1::detect(&db, path)?;
        file_facts::check_complete(&db, path).map_err(EditionError::Storage)?;
        Self::open_t1(db, path)
    }

    /// Extracts the immutable parsed metadata of an opened edition so additional pooled
    /// readers of the same immutable file can attach to a fresh read-only connection without
    /// re-running `open_t1`'s catalog loads and full-table `item` probes.
    pub(crate) fn into_template(self) -> EditionTemplate {
        EditionTemplate {
            word_index: self.word_index,
            system: self.system,
            version: self.version,
            name: self.name,
            total: self.total,
            active: self.active,
            walk: self.walk,
            props: self.props,
            config: self.config,
            t1: self.t1,
        }
    }

    /// Opens an additional read-only SQLite connection to an already-validated edition file,
    /// reusing its immutable `EditionTemplate`.
    pub(crate) fn open_with_template(path: &Path, template: &EditionTemplate) -> Result<Self> {
        let db = reader(path).map_err(err)?;
        configure_reader(&db, path).map_err(err)?;
        rusqlite::vtab::array::load_module(&db).map_err(err)?;
        file_facts::check_complete(&db, path).map_err(EditionError::Storage)?;
        Self::attach(db, template)
    }
    fn attach(mut db: Connection, template: &EditionTemplate) -> Result<Self> {
        Ok(Self {
            shared: Default::default(),
            reuse: Default::default(),
            display_texts: None,
            progress: watch(&mut db)?,
            db,
            word_index: template.word_index.clone(),
            system: template.system.clone(),
            version: template.version.clone(),
            name: template.name.clone(),
            control: Default::default(),
            ecl_time_limit: std::cell::Cell::new(None),
            ecl_deadline: std::cell::Cell::new(None),
            parity: Default::default(),
            shared_filters: None,
            filters: Default::default(),
            probe_bits: Default::default(),
            last_probe: Default::default(),
            last_key: Default::default(),
            traced: Default::default(),
            total: template.total,
            active: template.active,
            walk: template.walk,
            props: std::sync::Arc::clone(&template.props),
            config: std::sync::Arc::clone(&template.config),
            t1: std::sync::Arc::clone(&template.t1),
        })
    }
    pub fn set_ecl_time_limit(&self, limit: Option<std::time::Duration>) {
        self.ecl_time_limit.set(limit);
    }
    pub(crate) fn install_progress_handler(&self) {
        let control = self.control.borrow().clone();
        let ecl_deadline = self.ecl_deadline.get().map(|(t, _)| t);
        let effective_deadline = match (control.as_ref().map(|(t, _, _)| *t), ecl_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let cancelled = control.map(|(_, c, _)| c);
        *self.progress.lock().unwrap() = (effective_deadline, cancelled);
    }
    pub fn set_control(
        &self,
        deadline: crate::clock::Instant,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        self.control.replace(Some((
            deadline,
            cancelled,
            deadline.saturating_duration_since(crate::clock::Instant::now()),
        )));
        self.install_progress_handler();
    }
    fn each_connection(&self, mut visit: impl FnMut(&Connection)) {
        visit(&self.db);
    }
    /// Counts this connection's statements and rows into the request's trace until the
    /// reader is returned (crate::trace). `label` names the database in the trace.
    pub(crate) fn trace_hook(&self, label: impl FnOnce() -> String) {
        if crate::trace::active() && !self.traced.get() {
            let label = label();
            if crate::trace::hook_connection(&self.db, || label) {
                self.traced.set(true);
            }
        }
    }
    pub(crate) fn release_request(&mut self) -> bool {
        if self.traced.replace(false) {
            crate::trace::release_connection(&self.db);
        }
        let had_control =
            self.control.get_mut().take().is_some() || self.ecl_deadline.take().is_some();
        self.ecl_time_limit.set(None);
        let mut clean = true;
        self.each_connection(|db| {
            if had_control {
                *self.progress.lock().unwrap() = (None, None);
            }
            clean &= db.is_autocommit();
        });
        self.filters.get_mut().clear();
        self.probe_bits.get_mut().clear();
        *self.last_probe.get_mut() = None;
        self.last_key.get_mut().clear();
        clean
    }
    pub(crate) fn share_native_filters(
        &mut self,
        cache: &std::sync::Arc<NativeFilters>,
        path: &Path,
    ) {
        self.shared_filters = Some((cache.clone(), native_filters::source_key(path)));
    }
    fn check_control(&self) -> Result<()> {
        let now = crate::clock::Instant::now();
        if self.ecl_deadline.get().is_some_and(|(t, _)| now >= t) {
            return Err(EditionError::timeout());
        }
        if self
            .control
            .borrow()
            .as_ref()
            .is_some_and(|(t, c, _)| now >= *t || c.load(std::sync::atomic::Ordering::Relaxed))
        {
            return Err(EditionError::timeout());
        }
        Ok(())
    }
    pub(crate) fn is_refset(&self, code: &str) -> Result<bool> {
        match self.plain_id(code)? {
            Some(id) => self.is_refset_id(id),
            None => Ok(false),
        }
    }
    /// The concept with this code (no alias, no request memo).
    pub(crate) fn plain_id(&self, code: &str) -> Result<Option<Id>> {
        self.db
            .prepare_cached(self.sql("SELECT id FROM concept WHERE cs_id={cs} AND code=?"))
            .map_err(err)?
            .query_row([code], |r| r.get(0))
            .optional()
            .map_err(err)
    }
    pub(crate) fn retired_term(&self, code: &str, term: &str) -> Result<bool> {
        let code = self.term_concept(code);
        let code = code.as_ref();
        self.db.query_row(self.sql("SELECT EXISTS(SELECT 1 FROM item d JOIN concept c ON c.id=d.concept_id WHERE c.cs_id={cs} AND c.code=? AND d.cs_id={cs} AND (d.kind=0 OR d.use_id IS NOT NULL) AND d.active=0 AND d.text=? COLLATE NOCASE)"),params![code,term],|r|r.get(0)).map_err(err)
    }
    /// Concept-local indexed check (`item_concept`): whether `code` has any inactive `item` rows.
    pub(crate) fn concept_has_inactive_items(&self, code: &str) -> Result<bool> {
        let code = self.term_concept(code);
        let code = code.as_ref();
        self.db
            .prepare_cached(self.sql(
                "SELECT EXISTS(SELECT 1 FROM item d JOIN concept c ON c.id=d.concept_id \
                 WHERE c.cs_id={cs} AND c.code=? AND d.cs_id={cs} AND d.active=0)",
            ))
            .map_err(err)?
            .query_row([code], |r| r.get(0))
            .map_err(err)
    }
    /// Concept-local indexed check (`item_concept`): whether `code` has any `kind=0` term without `use_id`.
    pub(crate) fn concept_has_item_without_use(&self, code: &str) -> Result<bool> {
        let code = self.term_concept(code);
        let code = code.as_ref();
        self.db
            .prepare_cached(self.sql(
                "SELECT EXISTS(SELECT 1 FROM item d JOIN concept c ON c.id=d.concept_id \
                 WHERE c.cs_id={cs} AND c.code=? AND d.cs_id={cs} AND d.kind=0 AND d.use_id IS NULL)",
            ))
            .map_err(err)?
            .query_row([code], |r| r.get(0))
            .map_err(err)
    }
    /// The canonical code of each listed code written as an alias (an identifier that resolves).
    /// Canonical and unknown codes are absent.
    pub(crate) fn aliases(&self, codes: &[String]) -> Result<HashMap<String, String>> {
        let mut out = HashMap::new();
        if !self.config.aliases {
            return Ok(out);
        }
        let mut stmt = self.db.prepare_cached(self.sql("SELECT CAST(a.value AS TEXT),c.code FROM identifier a JOIN concept c ON c.id=a.subject_id AND c.cs_id={cs} WHERE a.resolves>0 AND a.value IN rarray(?) AND NOT EXISTS(SELECT 1 FROM concept k WHERE k.cs_id={cs} AND k.code=CAST(a.value AS TEXT)) ORDER BY a.resolves DESC,a.property_id DESC,a.subject_id DESC")).map_err(err)?;
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            // identifier values as the file stores them (`identifier_value`)
            let keys = sql_array(chunk.iter().map(|c| self.identifier_value(c)));
            let mut rows = stmt.query([keys]).map_err(err)?;
            // (the rows come lowest resolves last, so it wins)
            while let Some(r) = rows.next().map_err(err)? {
                out.insert(r.get(0).map_err(err)?, r.get(1).map_err(err)?);
            }
        }
        Ok(out)
    }
    /// Answer a read of canonical codes under the codes as they were written.
    fn with_canonical<V: Clone>(
        &self,
        codes: &[String],
        aliases: &HashMap<String, String>,
        read: impl FnOnce(&[String]) -> Result<HashMap<String, V>>,
    ) -> Result<HashMap<String, V>> {
        let canonical: Vec<String> = codes
            .iter()
            .map(|c| aliases.get(c).unwrap_or(c).clone())
            .collect();
        let found = read(&canonical)?;
        Ok(codes
            .iter()
            .filter_map(|c| Some((c.clone(), found.get(aliases.get(c).unwrap_or(c))?.clone())))
            .collect())
    }
    fn with_canonical_set(
        &self,
        codes: &[String],
        aliases: &HashMap<String, String>,
        read: impl FnOnce(&[String]) -> Result<HashSet<String>>,
    ) -> Result<HashSet<String>> {
        let canonical: Vec<String> = codes
            .iter()
            .map(|c| aliases.get(c).unwrap_or(c).clone())
            .collect();
        let found = read(&canonical)?;
        Ok(codes
            .iter()
            .filter(|c| found.contains(aliases.get(*c).unwrap_or(c)))
            .cloned()
            .collect())
    }
    fn id(&self, code: &str) -> Result<Option<Id>> {
        typed::Provider(self).resolve(code)
    }
    fn posting(&self, kind: i64, pid: i64, value: &dyn ToSql) -> Result<Set> {
        if kind == 7 {
            return Err(EditionError::Storage(
                "kind 7 sets are read through refset_members".into(),
            ));
        }
        let cat = self.catalog();
        if (kind == 5 || kind == 6)
            && let Some(p) = cat.by_id.get(&pid).filter(|p| !p.members.is_empty())
        {
            // a union's sets are its members' (never stored)
            let mut out = Set::new();
            for m in p.members.clone() {
                absorb(&mut out, self.posting(kind, m, value)?);
            }
            return Ok(out);
        }
        self.posting_key(kind, pid, value, cat.value_kind(kind, pid))
    }
    /// The stored text values of a literal property that differ from `value` in case only.
    fn literal_case_variants(&self, pid: i64, value: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT value FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=2 AND typeof(value)='text' AND value=?2 COLLATE NOCASE AND value<>?2",
            )
            .map_err(err)?;
        stmt.query_map(params![pid, value], |r| r.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)
    }
    /// One stored `ix_set` row, by its whole key.
    fn posting_key(&self, kind: i64, pid: i64, value: &dyn ToSql, vk: i64) -> Result<Set> {
        let read_at = crate::trace::active().then(crate::clock::Instant::now);
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT data FROM ix_set WHERE kind=+? AND property_id=+? AND value=+? AND value_kind=+?",
            )
            .map_err(err)?;
        let mut rows = stmt.query(params![kind, pid, value, vk]).map_err(err)?;
        let mut set = Set::new();
        if let Some(r) = rows.next().map_err(err)? {
            set = Set::decode_bounded(
                r.get_ref(0)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?,
                self.total as Id,
            )
            .map_err(EditionError::storage)?;
            if let Some(at) = read_at {
                let bytes = r.get_ref(0).map_err(err)?.as_blob().map_or(0, <[u8]>::len);
                let value = self.db.query_row("SELECT ?", [&value], |r| r.get(0)).ok();
                crate::trace::set_read(
                    || self.trace_set_name(kind, pid, value, vk),
                    set.len(),
                    bytes,
                    at.elapsed(),
                );
            }
        }
        Ok(set)
    }
    /// A stored set's name in a trace, as the JS engine names the same `ix_set` keys:
    /// `descendants(<code>)`, `<property> = <value>`, `has <property>`, `refset(<code>)`.
    fn trace_set_name(
        &self,
        kind: i64,
        pid: i64,
        value: Option<rusqlite::types::Value>,
        vk: i64,
    ) -> String {
        use rusqlite::types::Value as V;
        let code_of = |id: i64| {
            self.db
                .query_row("SELECT code FROM concept WHERE id=?", [id], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap_or_else(|_| format!("#{id}"))
        };
        let shown = match &value {
            Some(V::Integer(n)) if vk == 1 => code_of(*n),
            Some(V::Integer(n)) => n.to_string(),
            Some(V::Text(t)) => t.clone(),
            Some(V::Real(r)) => r.to_string(),
            _ => String::new(),
        };
        let property = self
            .catalog()
            .by_id
            .get(&pid)
            .map_or_else(|| format!("property {pid}"), |p| p.code.clone());
        match kind {
            1 => "all concepts".into(),
            2 => "active concepts".into(),
            3 => "leaf concepts".into(),
            4 => format!("descendants({shown})"),
            5 => format!("{property} = {shown}"),
            6 if shown.is_empty() || shown == "0" => format!("has {property}"),
            6 => format!("has {property} ({shown})"),
            7 => format!("refset({shown})"),
            _ => format!("ix_set kind {kind}, {property}, {shown}"),
        }
    }
    pub fn subsumption(&self, a: &str, b: &str) -> Result<&'static str> {
        if self.config.cpt_grammar {
            // no hierarchy: two known codes (expressions too) are equivalent or not-subsumed
            // (cs-cpt.js subsumesTest)
            let found = self.probe_codes(&[a.to_owned(), b.to_owned()])?;
            if !(found.contains_key(a) && found.contains_key(b)) {
                return Err(EditionError::unsupported("Missing CPT concept"));
            }
            return Ok(if a == b { "equivalent" } else { "not-subsumed" });
        }
        if self.config.postcoordination {
            // An expression is narrower than any concept, and outside the hierarchy.
            let known = |c: &str| -> Result<bool> {
                Ok(self.id(c)?.is_some() || self.postcoordinated_code(c)?.is_some())
            };
            if (self.id(a)?.is_none() || self.id(b)?.is_none()) && known(a)? && known(b)? {
                return Ok("not-subsumed");
            }
        }
        let a = self
            .id(a)?
            .ok_or_else(|| EditionError::unsupported("Missing first concept"))?;
        let b = self
            .id(b)?
            .ok_or_else(|| EditionError::unsupported("Missing second concept"))?;
        if a == b {
            return Ok("equivalent");
        }
        for (parent, child, relation) in [(a, b, "subsumes"), (b, a, "subsumed-by")] {
            if self.descendant_contains(parent, child)? {
                return Ok(relation);
            }
        }
        Ok("not-subsumed")
    }

    fn codes(&self, ids: &[Id]) -> Result<Vec<String>> {
        typed::Provider(self).codes(ids)
    }
    pub(crate) fn client_statement(&self) -> Option<&'static str> {
        if self.config.snomed_grammar || self.system == SCT {
            Some(crate::client_statements::SNOMED_CT_STATEMENT)
        } else if self.config.cpt_grammar || self.system == CPT {
            Some(crate::client_statements::CPT_STATEMENT)
        } else {
            None
        }
    }

    pub(crate) fn note_content(&self) {
        if let Some(stmt) = self.client_statement() {
            crate::client_statements::note(stmt);
        }
    }

    /// The codes of these local IDs, in the same order.
    pub(crate) fn codes_of(&self, ids: &[Id]) -> Result<Vec<String>> {
        self.codes(ids)
    }
    /// The local ID of each code that is a concept code exactly as written (no alias, no
    /// expression). Other codes are absent.
    pub(crate) fn concept_ids(&self, codes: &[String]) -> Result<HashMap<String, Id>> {
        let mut out = HashMap::with_capacity(codes.len());
        let wanted: HashSet<&str> = codes.iter().map(String::as_str).collect();
        if wanted.len() > self.total / 8 {
            // A large share of the edition: one pass over its concepts beats a probe each.
            let mut stmt = self
                .db
                .prepare_cached(self.sql("SELECT c.id,c.code FROM concept c WHERE c.cs_id={cs}"))
                .map_err(err)?;
            let mut rows = stmt.query([]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let code = row
                    .get_ref(1)
                    .map_err(err)?
                    .as_str()
                    .map_err(EditionError::storage)?;
                if wanted.contains(code) {
                    out.insert(code.to_owned(), row.get(0).map_err(err)?);
                }
            }
            if !out.is_empty() {
                self.note_content();
            }
            return Ok(out);
        }
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT c.id,c.code FROM concept c WHERE c.cs_id={cs} AND c.code IN rarray(?)",
            ))
            .map_err(err)?;
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            let mut rows = stmt.query([sql_codes(chunk)]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let code: String = row.get(1).map_err(err)?;
                // `IN` may compare without case; only a code as written is its concept's.
                if wanted.contains(code.as_str()) {
                    out.insert(code, row.get(0).map_err(err)?);
                }
            }
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(out)
    }
    /// One selection as local IDs in the order `page_in_language` lists it. None where the
    /// edition lists it otherwise (alias listings).
    /// `ordered`: how many of the leading concepts must be in the selection's order; a text
    /// search lists the rest in no order (the caller only counts and recognises them).
    pub(crate) fn selection_ids(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        lang: Option<&str>,
        ordered: usize,
    ) -> Result<Option<Vec<Id>>> {
        self.check_filters(filters)?;
        if self.alias_listing(filters)?.is_some() {
            return Ok(None);
        }
        if let Some((_, ids)) =
            self.sql_posting_window(filters, active_only, text, 0, usize::MAX)?
        {
            return Ok(Some(ids));
        }
        self.check_control()?;
        let text = text.filter(|s| !s.is_empty());
        Ok(Some(
            self.sql_page_ids_ordered(filters, active_only, text, 0, usize::MAX, lang, ordered)?
                .1,
        ))
    }
    /// `filter_codes` decided by local ID, for concepts found by `concept_ids`. None where
    /// `filter_codes` also answers for codes that are not concepts as written (CPT
    /// expressions, and post-coordinated expressions of a whole code system).
    pub(crate) fn id_filter(
        &self,
        filters: &[Value],
        active_only: bool,
        whole: bool,
    ) -> Result<Option<IdFilter>> {
        self.check_filters(filters)?;
        if self.config.cpt_grammar || (self.config.postcoordination && filters.is_empty()) {
            return Ok(None);
        }
        let selections = filters
            .iter()
            .filter(|f| !self.expressions_filter(f))
            .map(|f| self.cached_filter(f))
            .collect::<Result<Vec<_>>>()?;
        // a selection never holds an unlisted concept (5.1: every filter, and the whole
        // system, within the listed ones)
        let rx_live = self.listed_ids()?;
        let only_active = active_only || (whole && self.whole_active_only());
        Ok(Some(IdFilter {
            selections,
            domain: rx_live,
            last_active: only_active.then_some(self.active as Id),
        }))
    }
    /// The language of the display designation (5.2.2; `Config::display_language`).
    pub(crate) fn display_language(&self) -> Result<String> {
        Ok(self.config.display_language.clone())
    }
    /// A whole-system include holds active concepts only, and a walk starts at the active
    /// concepts without a parent (`compatibility.wholeSystemIncludeActiveOnly`).
    pub(crate) fn whole_active_only(&self) -> bool {
        self.config
            .reading
            .compatibility
            .whole_system_include_active_only
    }
    /// `count=0` total for a whole-system include with `compatibility.wholeSystemIncludeActiveOnly`
    /// (`tx/sqlite-v2/provider.js` `countAllCodes`, `cs-snomed.js` `countAllCodes`): counts every
    /// concept when `!active_only`, even though the stored walk omits inactive concepts.
    pub(crate) fn whole_system_count_all(&self, active_only: bool) -> Result<Option<usize>> {
        if active_only || !self.whole_active_only() || self.listed_ids()?.is_some() {
            return Ok(None);
        }
        Ok(Some(self.total))
    }
    /// An `is-a` (or ECL `<<`) selection lists its focus first, in the stored order
    /// (`compatibility.isAListsFocusFirst` with `order.expansion` `stored`).
    pub(crate) fn self_first(&self) -> bool {
        self.config.reading.compatibility.is_a_lists_focus_first
            && self.config.js_order.concept_rank
    }
    /// A designation with a text equal to the display is dropped after the first of each text
    /// (`compatibility.displayDesignation` `once`, 5.2.1 step 3).
    pub(crate) fn distinct_designation_texts(&self) -> bool {
        self.config.reading.compatibility.display_designation == reading::DisplayDesignation::Once
    }
    /// The served code system's stated default language (code_system.default_language).
    pub(crate) fn default_language(&self) -> Result<Option<String>> {
        self.db
            .prepare_cached("SELECT default_language FROM code_system WHERE served=1")
            .map_err(err)?
            .query_row([], |r| r.get(0))
            .optional()
            .map(Option::flatten)
            .map_err(err)
    }
    /// The primary language subtags (lower case) of the served system's names: meta
    /// `languages`, the importer's list of every item language, as the JS reader reads it
    /// (store.js `languages`). On every installed edition it is the set a scan of the
    /// searchable names (SNOMED CT: active ones) gives (docs/derived-structures.md, task 164).
    pub(crate) fn has_item_language(&self, lang: &str) -> bool {
        self.t1
            .item_languages
            .as_ref()
            .is_none_or(|languages| languages.iter().any(|l| l.eq_ignore_ascii_case(lang)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn text_languages(&self) -> Result<HashSet<String>> {
        Ok(self
            .t1
            .item_languages
            .as_ref()
            .map(|languages| languages.iter().cloned().collect())
            .unwrap_or_default())
    }

    /// The concepts whose status reading (5.1) is `meaning` (`inactive`, `deprecated`,
    /// `notSelectable`, `unlisted`): the union of the postings of the values that read it.
    pub(crate) fn reading_set(&self, meaning: &str) -> Result<std::sync::Arc<Set>> {
        let values = match meaning {
            "inactive" => {
                return Ok(std::sync::Arc::new(Set::from_range(
                    self.active as Id + 1,
                    self.total as Id,
                )));
            }
            "deprecated" => &self.config.deprecated,
            "notSelectable" => &self.config.not_selectable,
            "unlisted" => &self.config.unlisted,
            other => {
                return Err(EditionError::Unsupported(format!(
                    "no status reading {other}"
                )));
            }
        };
        if let Some(set) = self
            .shared
            .readings
            .lock()
            .map_err(EditionError::storage)?
            .get(meaning)
        {
            return Ok(set.clone());
        }
        let mut set = Set::new();
        for (pid, value) in values {
            absorb(&mut set, self.posting(5, *pid, &value.as_str())?);
        }
        if meaning == "deprecated" {
            set.retain(|id| (*id as usize) <= self.active);
        }
        let set = std::sync::Arc::new(set);
        self.shared
            .readings
            .lock()
            .map_err(EditionError::storage)?
            .insert(meaning.to_owned(), set.clone());
        Ok(set)
    }
    /// The stored display of the concept `code`.
    pub(crate) fn display_of(&self, code: &str) -> Result<Option<String>> {
        self.db
            .prepare_cached(self.sql("SELECT display FROM concept WHERE cs_id={cs} AND code=?1"))
            .map_err(err)?
            .query_row([code], |r| r.get::<_, Option<String>>(0))
            .optional()
            .map(Option::flatten)
            .map_err(err)
    }
    /// The name an identifier scheme whose values are codes of `system` is reported under.
    pub(crate) fn scheme_name<'a>(&'a self, system: &'a str) -> &'a str {
        self.catalog()
            .by_id
            .values()
            .find(|p| {
                p.shape == format1::Shape::Identifier && p.value_system.as_deref() == Some(system)
            })
            .map_or(system, |p| p.name())
    }
    /// Batched `$lookup` ranks from `compatibility.lookupRankWhenConceptHas` for a chunk of
    /// concept IDs (`rarray(?1)`), replacing per-concept N+1 SQLite queries.
    pub(crate) fn rank_when_batch(&self, ids: &Array) -> Result<HashMap<Id, Vec<(String, i64)>>> {
        let mut out: HashMap<Id, Vec<(String, i64)>> = HashMap::new();
        for r in &self
            .config
            .reading
            .compatibility
            .lookup_rank_when_concept_has
        {
            let Some(when) = self.catalog().get(&r.when) else {
                continue;
            };
            let Some(p) = self.catalog().get(&r.property) else {
                continue;
            };
            let prop_name = p.name().to_owned();
            let mut stmt = self
                .db
                .prepare_cached(
                    "SELECT DISTINCT subject_id FROM literal WHERE subject_id IN rarray(?1) AND property_id=?2 AND active=1 \
                     UNION \
                     SELECT DISTINCT subject_id FROM link WHERE subject_id IN rarray(?1) AND property_id=?2 AND active=1",
                )
                .map_err(err)?;
            let mut rows = stmt.query((ids.clone(), when.id)).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let id: Id = row.get(0).map_err(err)?;
                out.entry(id).or_default().push((prop_name.clone(), r.rank));
            }
        }
        Ok(out)
    }
    /// The role of an item use (`item_use.role`: `fsn`, `synonym`, `name`).
    pub(crate) fn use_role(&self, code: &str) -> Option<&str> {
        self.config
            .use_roles
            .iter()
            .find(|(c, _)| c == code)
            .map(|(_, r)| r.as_str())
    }
    /// The (first) use with a role.
    pub(crate) fn use_with_role(&self, role: &str) -> Option<&str> {
        self.config
            .use_roles
            .iter()
            .find(|(_, r)| r == role)
            .map(|(c, _)| c.as_str())
    }
    /// The property a filter names: itself, else the property that is also asked for by that
    /// name (catalog `also_asked_as`: LOINC `answer-list` for `Answer`).
    pub(crate) fn asked_name<'a>(&'a self, prop: &'a str) -> &'a str {
        let cat = self.catalog();
        if cat.by_code.contains_key(prop) {
            return prop;
        }
        cat.by_id
            .values()
            .find(|p| p.also_asked_as.iter().any(|a| a == prop))
            .map_or(prop, |p| p.code.as_str())
    }
    pub(crate) fn value_labels_of(&self, property: &str) -> &[(String, String)] {
        self.config
            .value_labels
            .get(property)
            .map_or(&[], Vec::as_slice)
    }
    /// Each concept's place in the stored `ix_order` rank, indexed by concept ID, decoded on
    /// first use and kept (`EditionShared::rank`).
    ///
    /// RxNorm: each concept's position when the codes are sorted as strings. FHIRsmith reads
    /// every RxNorm selection (the whole system, one filter or several) with one SQLite query
    /// grouped by RXCUI, a text column, and keeps the rows as they come: tx/cs/cs-rxnorm.js `#conceptQuery` (`GROUP BY rxnconso.RXCUI`) and the
    /// whole-system iterator (`ORDER BY rxnconso.RXCUI`). A text filter ranks the matches
    /// first and keeps this order among equals. The RxNorm file stores exactly this as its
    /// `ix_order` rank (the importer ranks by code text: orders.js `rankBy(n, rows, byText)`).
    pub(crate) fn stored_rank(&self) -> Result<&[Id]> {
        if self.shared.rank.get().is_none() {
            let _ = self
                .shared
                .rank
                .set(self.order_slice("rank", 0, self.total + 1)?);
        }
        Ok(self.shared.rank.get().unwrap())
    }
}

#[cfg(test)]
impl Edition {
    pub(crate) fn sql_progress_control_probe(&self) -> rusqlite::Result<i64> {
        self.db.query_row("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<20000) SELECT sum(i) FROM n", [], |r|r.get(0))
    }
}

#[cfg(test)]
pub(crate) fn test_editions_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("FHIRSMITH_EDITIONS").filter(|v| !v.is_empty()) {
        return std::path::PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("FHIRSMITH_EDITION_DIR").filter(|v| !v.is_empty()) {
        let p = std::path::PathBuf::from(dir);
        if p.file_name().and_then(|n| n.to_str()) == Some("fixtures")
            && let Some(parent) = p.parent()
        {
            return parent.to_path_buf();
        }
        return p;
    }
    if let Some(cas) = std::env::var_os("FHIRSMITH_SSD_CAS").filter(|v| !v.is_empty()) {
        return std::path::PathBuf::from(cas).join("gate-editions");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let p = std::path::PathBuf::from(home).join("hobby/.tx-cas/gate-editions");
        if p.exists() {
            return p;
        }
    }
    for anc in std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors() {
        let cand = anc.join(".tx-cas/gate-editions");
        if cand.exists() {
            return cand;
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tx-cas/gate-editions")
}

#[cfg(test)]
pub(crate) fn test_fixtures_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("FHIRSMITH_EDITION_DIR").filter(|v| !v.is_empty()) {
        let p = std::path::PathBuf::from(dir);
        if !p.join("fixtures").is_dir() {
            return p;
        }
        return p.join("fixtures");
    }
    test_editions_dir().join("fixtures")
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    /// A cached statement whose plan SQLite would otherwise take from its bound values (an
    /// equality with an ORDER BY, and the preferred-synonym join) is planned once, not again
    /// each time the statement cache hands it out with new values (task 90).
    #[test]
    #[ignore = "requires the SNOMED CT International 20250201 fixture"]
    fn cached_statements_are_not_planned_again_on_reuse() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        for sql in [
            "SELECT d.text FROM item d WHERE d.concept_id=?1 ORDER BY d.id",
            "SELECT d.text FROM item d JOIN concept c ON c.id=d.concept_id WHERE c.cs_id=1 AND c.code=?1",
        ] {
            for code in ["138875005", "404684003", "64572001"] {
                let value: rusqlite::types::Value = if sql.contains("c.code") {
                    code.to_owned().into()
                } else {
                    ed.id(code).unwrap().unwrap().into()
                };
                let mut stmt = ed.db.prepare_cached(sql).unwrap();
                let rows = stmt
                    .query_map([&value], |r| r.get::<_, String>(0))
                    .unwrap()
                    .count();
                assert!(rows > 0, "{sql} {code}");
            }
            let stmt = ed.db.prepare_cached(sql).unwrap();
            assert_eq!(stmt.get_status(rusqlite::StatementStatus::Run), 3, "{sql}");
            assert_eq!(
                stmt.get_status(rusqlite::StatementStatus::RePrepare),
                0,
                "{sql}"
            );
        }
    }

    /// An include with several filters is listed in its first filter's order where the file
    /// has `compatibility.isAListsFocusFirst` (SNOMED CT: is-a lists the concept first,
    /// child-of the release sequence), as FHIRsmith walks the first filter's set and checks the
    /// others (tx/workers/expand.js `fset[0]`; upstream answers `is-a 86273004` with
    /// `expressions = false`, `= true` or `inactive = false` with 86273004 first); elsewhere in
    /// the system order (a LOINC answer list, as FHIRsmith's sqlite-v2 `aeeadaa9` on the same
    /// file).
    #[test]
    #[ignore = "requires pinned International SNOMED and LOINC editions"]
    fn several_filters_are_listed_in_the_first_filters_order_or_the_system_order() {
        let dir = crate::edition::test_fixtures_dir();
        let f = |p: &str, op: &str, v: &str| serde_json::json!({"property":p,"op":op,"value":v});
        let page = |file: &str, filters: &[Value]| {
            let mut ed = Edition::open(&dir.join(file)).unwrap();
            ed.parity.expansion_order = true;
            ed.page(filters, false, None, 0, 10).unwrap().1
        };
        let sct = "sct-intl-20260701-lo.db";
        let no_expressions = f("expressions", "=", "false");
        let isa = f("concept", "is-a", "22253000");
        let focus_first = [
            "22253000", "175004", "330007", "2134003", "2177002", "2237002", "2733002", "3200003",
            "3368006", "4063001",
        ];
        assert_eq!(page(sct, std::slice::from_ref(&isa)), focus_first);
        assert_eq!(
            page(sct, &[isa.clone(), no_expressions.clone()]),
            focus_first
        );
        assert_eq!(page(sct, &[isa, f("inactive", "=", "false")]), focus_first);
        let child = f("concept", "child-of", "22253000");
        let children = page(sct, std::slice::from_ref(&child));
        assert_eq!(children[0], "102997000");
        assert_eq!(page(sct, &[child, no_expressions]), children);
        let answers = f("answers-for", "=", "LL1162-8");
        assert_eq!(
            page("loinc-2.83-ko.db", std::slice::from_ref(&answers)),
            ["LA137-2", "LA15679-6", "LA15680-4", "LA6751-7", "LA15681-2"]
        );
        assert_eq!(
            page("loinc-2.83-ko.db", &[answers.clone(), answers]),
            ["LA137-2", "LA6751-7", "LA15679-6", "LA15680-4", "LA15681-2"]
        );
    }

    /// A LOINC term's answers: its answer lists in the system order, each in its sequence,
    /// and a whole SNOMED CT include outside the provider's selection walked from the root,
    /// children in concept order. The expected pages are FHIRsmith's (#405 `8357c618`) on
    /// the same files (catalog loinc-answers-for-smoking, uscore-goal-description).
    #[test]
    #[ignore = "requires pinned International SNOMED and LOINC editions"]
    fn answers_of_a_term_and_the_usual_whole_walk_follow_fhirsmith() {
        let dir = crate::edition::test_fixtures_dir();
        let open = |file: &str| {
            let mut ed = Edition::open(&dir.join(file)).unwrap();
            ed.parity.expansion_order = true;
            ed
        };
        let loinc = open("loinc-2.83-ko.db");
        let answers = serde_json::json!({"property":"answers-for","op":"=","value":"72166-2"});
        assert_eq!(
            loinc.page(&[answers], false, None, 0, 4).unwrap().1,
            ["LA18976-3", "LA18977-1", "LA15920-4", "LA18978-9"]
        );
        // an answer list's answers in its sequence (provider.js _loincLookup)
        let fact = loinc
            .bulk(&["LL1162-8".to_owned()])
            .unwrap()
            .remove("LL1162-8")
            .unwrap();
        let answers: Vec<&str> = fact["property"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["code"] == "Answer")
            .filter_map(|p| p["valueCode"].as_str())
            .collect();
        assert_eq!(
            answers,
            ["LA137-2", "LA15679-6", "LA15680-4", "LA6751-7", "LA15681-2"]
        );
        let sct = open("sct-intl-20250201-lo.db");
        let (total, page) = sct.usual_whole_page(false, 0, 5).unwrap().unwrap();
        assert_eq!(
            page,
            ["138875005", "48176007", "14679004", "65853000", "160498000"]
        );
        assert_eq!(total, sct.active);
        assert_eq!(
            sct.usual_whole_page(false, 3, 2).unwrap().unwrap().1,
            ["65853000", "160498000"]
        );
        // an ungrouped attribute the MRCM groups is read in a group of its own
        // (tx/sct/expressions.js selfGroupRefinements): the code is not in its normal form
        let sct = open("sct-intl-20260701-lo.db");
        let fact = sct
            .expression_fact("22298006:363698007=80891009")
            .unwrap()
            .unwrap()
            .to_value();
        assert_eq!(fact["code"], "22298006:{363698007=80891009}");
        assert_eq!(
            fact["display"],
            "22298006|Myocardial infarction|:{363698007|Finding site|=80891009|Heart structure|}"
        );
        assert_eq!(fact["_inputNormal"], false);
        assert_eq!(
            fact["designation"][0]["use"]["code"],
            "preferredForLanguage"
        );
        let lateral = sct
            .expression_fact("22298006:{363698007=80891009}")
            .unwrap()
            .unwrap()
            .to_value();
        assert_eq!(lateral["_inputNormal"], true);
        // `<<<` (subsumed by) is kept in the code: `<<<X` is a subtype of X, not X (FHIRsmith
        // 66b25c2e, sqlite-v2 snomed.js _locate / _nativeAnswer); its display, designations
        // and properties are X's (upstream 4a524b60); `===X` and `X |term|` are X
        let plain = sct.expression_fact("22298006").unwrap();
        for written in ["<<<22298006", "<<< 22298006 |Myocardial infarction|"] {
            let subtype = sct.expression_fact(written).unwrap().unwrap();
            assert_eq!(subtype.code(), Some("<<<22298006"), "{written}");
            assert_eq!(subtype.input_normal, Some(written == "<<<22298006"));
            let mut as_x = subtype.to_value();
            as_x["code"] = "22298006".into();
            as_x.as_object_mut().unwrap().remove("_inputNormal");
            let mut x = plain.clone().unwrap().to_value();
            x.as_object_mut().unwrap().remove("_inputNormal");
            assert_eq!(as_x, x, "{written}");
            assert_eq!(subtype.display(), Some("Myocardial infarction"));
        }
        let refined = sct
            .expression_fact("<<< 22298006:{363698007=80891009}")
            .unwrap()
            .unwrap()
            .to_value();
        assert_eq!(refined["code"], "<<<22298006:{363698007=80891009}");
        for same in ["===22298006", "22298006 |Myocardial infarction|"] {
            let fact = sct.expression_fact(same).unwrap().unwrap().to_value();
            assert_eq!(fact["code"], "22298006", "{same}");
        }
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn compressed_pages_match_compiled_single_clause_order() {
        let dir = crate::edition::test_fixtures_dir();
        for fhirsmith_order in [false, true] {
            compressed_pages_match_compiled(&dir, fhirsmith_order);
        }
    }

    fn compressed_pages_match_compiled(dir: &Path, fhirsmith_order: bool) {
        let mut ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        ed.parity.expansion_order = fhirsmith_order;
        let expressions = serde_json::json!({"property":"expressions", "op":"=", "value":"false"});
        for (property, op, value, broad) in [
            ("concept", "is-a", "404684003", true),
            ("code", "descendent-of", "404684003", true),
            ("constraint", "=", " << 64572001 ", true),
            ("constraint", "=", "< 64572001", true),
            ("concept", "is-a", "22253000", false),
            ("constraint", "=", "<< 22253000", false),
        ] {
            let clause = serde_json::json!({"property":property,"op":op,"value":value});
            // The extra expression flag forces the established compiled path without changing
            // enumerated membership; two filters are listed in the system order, so the
            // single clause's own order puts the included root first.
            let compiled = [clause.clone(), expressions.clone()];
            let root = value.trim().trim_start_matches("<<").trim();
            let self_first = op == "is-a" || value.trim().starts_with("<<");
            for active in [false, true] {
                let (total, mut expected) =
                    ed.page(&compiled, active, None, 0, usize::MAX).unwrap();
                if self_first && let Some(pos) = expected.iter().position(|c| c == root) {
                    expected[..=pos].rotate_right(1);
                }
                assert_eq!(expected.len(), total);
                assert_eq!(
                    ed.broad_hierarchy_page(&clause, active, 0, 1)
                        .unwrap()
                        .is_some(),
                    broad
                );
                for (offset, count) in [
                    (0, 17),
                    (total / 2, 23),
                    (total - 1, 5),
                    (total, 10),
                    (usize::MAX, 1),
                    (0, 0),
                ] {
                    let (actual, page) = ed
                        .page(std::slice::from_ref(&clause), active, None, offset, count)
                        .unwrap();
                    assert_eq!(actual, total);
                    assert_eq!(
                        page,
                        expected[offset.min(total)..offset.saturating_add(count).min(total)]
                    );
                }
            }
        }
        // FHIRsmith lists a concept first and then its descendants in ascending concept order
        // (tx/cs/cs-snomed.js filterIsA), whatever the size of the selection.
        for (code, with_root) in [("442083009", true), ("243796009", false)] {
            if !fhirsmith_order {
                break;
            }
            let op = if with_root { "is-a" } else { "descendent-of" };
            let clause = serde_json::json!({"property":"concept","op":op,"value":code});
            let (total, page) = ed
                .page(std::slice::from_ref(&clause), false, None, 0, 1000)
                .unwrap();
            assert!(total > 4096);
            assert_eq!(page.first().map(String::as_str) == Some(code), with_root);
            let rest: Vec<u64> = page[usize::from(with_root)..]
                .iter()
                .map(|c| c.parse().unwrap())
                .collect();
            assert!(rest.is_sorted(), "{code}: {:?}", &rest[..8]);
        }
        // This fixture stores the root immediately before its contiguous descendants.
        // Move the ordinal activity boundary across the native-order threshold.
        let clause = serde_json::json!({"property":"concept","op":"is-a","value":"404684003"});
        let compiled = [clause.clone(), expressions];
        let root = ed.id("404684003").unwrap().unwrap() as usize;
        for (limit, total) in [(root - 1, 0), (root + 4095, 4096), (root + 4096, 4097)] {
            ed.active = limit;
            let direct = ed.broad_hierarchy_page(&clause, true, 0, 10).unwrap();
            assert_eq!(direct.is_some(), total > 4096);
            let mut oracle = ed.page(&compiled, true, None, 0, usize::MAX).unwrap();
            assert_eq!(oracle.0, total);
            if let Some(pos) = oracle.1.iter().position(|c| c == "404684003") {
                oracle.1[..=pos].rotate_right(1);
            }
            let actual = ed
                .page(std::slice::from_ref(&clause), true, None, 0, usize::MAX)
                .unwrap();
            assert_eq!(actual, oracle);
        }
    }

    /// Offset pages of a broad selection, read one after another, hold every concept of the
    /// selection exactly once.
    fn broad_pages_cover_the_selection_once(fhirsmith_order: bool) {
        let dir = crate::edition::test_fixtures_dir();
        let mut ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        ed.parity.expansion_order = fhirsmith_order;
        for (property, op, value) in [
            ("concept", "is-a", "404684003"),
            ("concept", "descendent-of", "64572001"),
            ("constraint", "=", "<< 64572001"),
        ] {
            let clause = serde_json::json!({"property":property,"op":op,"value":value});
            let clause = std::slice::from_ref(&clause);
            for active in [false, true] {
                let (total, all) = ed.page(clause, active, None, 0, usize::MAX).unwrap();
                assert!(total > 4096);
                assert_eq!(all.len(), total);
                assert_eq!(all.iter().collect::<HashSet<_>>().len(), total);
                let mut paged = Vec::with_capacity(total);
                for size in [50021, 7919] {
                    paged.clear();
                    let mut offset = 0;
                    loop {
                        let (again, page) = ed.page(clause, active, None, offset, size).unwrap();
                        assert_eq!(again, total);
                        assert_eq!(page.len(), size.min(total - offset));
                        offset += page.len();
                        paged.extend(page);
                        if offset == total {
                            break;
                        }
                    }
                    assert_eq!(paged, all, "{value} active={active} page={size}");
                }
                let root = value.trim_start_matches("<< ");
                let root_first = all.first().map(String::as_str) == Some(root);
                assert_eq!(root_first, op != "descendent-of");
                if fhirsmith_order {
                    let rest: Vec<u64> = all[usize::from(root_first)..]
                        .iter()
                        .map(|c| c.parse().unwrap())
                        .collect();
                    let bad = rest.windows(2).position(|w| w[0] > w[1]);
                    assert!(
                        bad.is_none(),
                        "{value} active={active}: {:?} at {bad:?} of {total}",
                        bad.map(|i| &rest[i.saturating_sub(1)..i + 3])
                    );
                }
            }
        }
    }

    /// A union page is the selections' own pages joined in order without repeats. A closure
    /// probed for another filter's concepts keeps the concepts both selections hold.
    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn union_pages_and_probed_closures_match_complete_selections() {
        let dir = crate::edition::test_fixtures_dir();
        let f = |property: &str, op: &str, value: &str| serde_json::json!({"property":property,"op":op,"value":value});
        let morphology = f("116676008", "=", "14799000");
        for fhirsmith_order in [false, true] {
            let mut ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
            ed.parity.expansion_order = fhirsmith_order;
            let selections = [
                vec![f("concept", "descendent-of", "64572001")],
                vec![f("concept", "is-a", "22253000")],
                vec![f("concept", "is-a", "404684003")],
                vec![morphology.clone()],
                vec![f("concept", "is-a", "22253000")],
            ];
            let clauses: Vec<&[Value]> = selections.iter().map(Vec::as_slice).collect();
            for active in [false, true] {
                let mut seen = HashSet::new();
                let mut expected = Vec::new();
                for clause in &clauses {
                    let (total, page) = ed.page(clause, active, None, 0, usize::MAX).unwrap();
                    assert!(total > 0);
                    expected.extend(page.into_iter().filter(|code| seen.insert(code.clone())));
                }
                let total = expected.len();
                for (offset, count) in [
                    (0, 17),
                    (total / 2, 23),
                    (total - 3, 10),
                    (total, 5),
                    (0, 0),
                    (0, usize::MAX),
                ] {
                    let (actual, page) = ed
                        .union_page(&clauses, active, offset, count)
                        .unwrap()
                        .unwrap();
                    assert_eq!(actual, total);
                    assert_eq!(
                        page,
                        expected[offset.min(total)..offset.saturating_add(count).min(total)]
                    );
                }
                for hierarchy in [
                    f("concept", "is-a", "404684003"),
                    f("concept", "descendent-of", "64572001"),
                    f("code", "is-a", "22253000"),
                ] {
                    let (_, inside) = ed
                        .page(
                            std::slice::from_ref(&hierarchy),
                            active,
                            None,
                            0,
                            usize::MAX,
                        )
                        .unwrap();
                    let inside: HashSet<_> = inside.into_iter().collect();
                    let (_, valued) = ed
                        .page(
                            std::slice::from_ref(&morphology),
                            active,
                            None,
                            0,
                            usize::MAX,
                        )
                        .unwrap();
                    let both: HashSet<_> =
                        valued.into_iter().filter(|c| inside.contains(c)).collect();
                    assert!(hierarchy["value"] == "22253000" || !both.is_empty());
                    let forward = [hierarchy.clone(), morphology.clone()];
                    let reverse = [morphology.clone(), hierarchy.clone()];
                    let (total, page) = ed.page(&forward, active, None, 0, usize::MAX).unwrap();
                    assert_eq!(total, both.len());
                    assert_eq!(page.iter().cloned().collect::<HashSet<_>>(), both);
                    assert_eq!(
                        ed.page(&reverse, active, None, 0, usize::MAX).unwrap().0,
                        total
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn broad_pages_cover_the_selection_once_in_stored_order() {
        broad_pages_cover_the_selection_once(false);
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn broad_pages_cover_the_selection_once_in_fhirsmith_order() {
        broad_pages_cover_the_selection_once(true);
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn closure_point_decisions_match_compiled_filters() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        for parent in ["404684003", "not-a-code"] {
            for op in ["is-a", "is-not-a", "descendent-of"] {
                let filter = serde_json::json!({"property":"concept","op":op,"value":parent});
                for code in ["404684003", "64572001", "138875005", "not-a-code"] {
                    let selected = ed.matches(code, std::slice::from_ref(&filter)).unwrap();
                    assert_eq!(
                        ed.matches_native(code, std::slice::from_ref(&filter), true)
                            .unwrap(),
                        selected,
                        "{code} {op} {parent}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn broad_exclusion_retains_one_membership_bitmap() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        let selection = serde_json::json!({"property":"code","op":"is-not-a","value":"31692006"});
        for _ in 0..3 {
            assert!(
                !ed.matches("31692006", std::slice::from_ref(&selection))
                    .unwrap()
            );
            assert!(
                ed.matches("138875005", std::slice::from_ref(&selection))
                    .unwrap()
            );
        }
        let bits = ed.probe_bits.borrow();
        assert_eq!(bits.len(), 1);
        assert!(
            bits.peek(&selection.to_string())
                .unwrap()
                .iter()
                .map(|v| v.count_ones() as usize)
                .sum::<usize>()
                > 500_000
        );
    }
}

/// Lists bound as typed arrays (`rarray`) select what the same lists sent as JSON text
/// (`json_each`) select: text codes that look like numbers stay text, numbers stay numbers,
/// repeats and order are kept, and an empty or very long list is read as it is.
#[cfg(test)]
mod typed_array_tests {
    use super::*;

    const CODES: [&str; 9] = [
        "001",
        "1",
        "1.0",
        "1e3",
        " 1",
        "quoted \" code",
        "Ünïcode",
        "a,b",
        "[1]",
    ];

    fn edition() -> (tempfile::TempDir, Edition) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("arrays.db");
        let db = format1::test_file::create(
            &path,
            SCT,
            CODES.len() as u32,
            CODES.len() as u32,
            |id| CODES[id as usize - 1].to_owned(),
            |_| None,
            &[],
        );
        // identifier values as the importer stores them: canonical integers as numbers
        db.execute_batch(
            "INSERT INTO identifier VALUES(1,12,1,1),(1,'012',2,1),(1,'12',3,1),(1,0,4,1),(1,'x',5,1);",
        )
        .unwrap();
        drop(db);
        (dir, Edition::open(&path).unwrap())
    }

    /// A file that requires `identifier-text` (identifier.value declared TEXT): integers bound
    /// by the writer are stored as text; the reader binds text, so integer-looking codes match
    /// through every list form (rarray, json_each) and through `aliases`.
    #[test]
    fn identifier_text_files_are_probed_with_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text-ids.db");
        let db = format1::test_file::create(
            &path,
            "http://example.org/ids",
            CODES.len() as u32,
            CODES.len() as u32,
            |id| CODES[id as usize - 1].to_owned(),
            |_| None,
            &[],
        );
        db.execute_batch(
            "DROP TABLE identifier;
             CREATE TABLE identifier(property_id INTEGER NOT NULL,value TEXT NOT NULL,subject_id INTEGER NOT NULL,
               resolves INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
             CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;
             INSERT INTO identifier VALUES(1,12,1,1),(1,'012',2,1),(1,0,4,1),(1,'x',5,1);",
        )
        .unwrap();
        let stored: Vec<String> = db
            .prepare("SELECT typeof(value) FROM identifier ORDER BY subject_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(stored, ["text"; 4]);
        drop(db);
        let ed = Edition::open(&path).unwrap();
        assert_eq!(
            ed.identifier_value("12"),
            rusqlite::types::Value::Text("12".into())
        );
        for (keys, want) in [
            (vec!["12"], vec![1]),
            (vec!["012", "0"], vec![2, 4]),
            (vec!["x", "12", "00"], vec![1, 5]),
            (vec![], vec![]),
        ] {
            let values = keys.iter().map(|k| ed.identifier_value(k)).collect();
            let (typed, json) = both(
                &ed,
                "SELECT subject_id FROM identifier WHERE resolves>0 AND value IN (SELECT value FROM LIST) ORDER BY subject_id",
                values,
            );
            assert_eq!(typed, want, "{keys:?}");
            assert_eq!(json, want, "{keys:?}");
        }
        // an integer through json_each would not match the text value
        let (_, json) = both(
            &ed,
            "SELECT subject_id FROM identifier WHERE resolves>0 AND value IN (SELECT value FROM LIST) ORDER BY subject_id",
            vec![rusqlite::types::Value::Integer(12)],
        );
        assert!(json.is_empty());
        let aliases = ed.aliases(&["12".into(), "0".into(), "13".into()]).unwrap();
        assert_eq!(aliases.get("12").map(String::as_str), Some(CODES[0]));
        assert_eq!(aliases.get("0").map(String::as_str), Some(CODES[3]));
        assert!(!aliases.contains_key("13"));
    }

    /// `sql` with LIST as the typed array and as the JSON list; ORDER_KEY the column that
    /// numbers the list's members (`rowid` of the array, `key` of the JSON list).
    fn both(ed: &Edition, sql: &str, values: Vec<rusqlite::types::Value>) -> (Vec<i64>, Vec<i64>) {
        let json = Value::Array(
            values
                .iter()
                .map(|v| match v {
                    rusqlite::types::Value::Integer(n) => Value::from(*n),
                    rusqlite::types::Value::Text(t) => Value::from(t.as_str()),
                    _ => unreachable!(),
                })
                .collect(),
        )
        .to_string();
        let read = |sql: &str, arg: &dyn ToSql| -> Vec<i64> {
            let mut stmt = ed.db.prepare(sql).unwrap();
            stmt.query_map([arg], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        (
            read(
                &sql.replace("LIST", "rarray(?1)")
                    .replace("ORDER_KEY", "rowid"),
                &sql_array(values),
            ),
            read(
                &sql.replace("LIST", "json_each(?1)")
                    .replace("ORDER_KEY", "key"),
                &json,
            ),
        )
    }

    #[test]
    fn typed_arrays_select_what_json_lists_selected() {
        let (_dir, ed) = edition();
        let text = |codes: &[&str]| codes.iter().map(|c| (*c).to_owned().into()).collect();
        let mut probes: Vec<Vec<&str>> = vec![
            CODES.to_vec(),
            vec![],
            vec!["1", "1", "missing", "001"],
            vec!["01", "1.00", "1E3", "quoted"],
        ];
        probes.push(CODES.iter().copied().cycle().take(5000).collect());
        for codes in &probes {
            let (typed, json) = both(
                &ed,
                "SELECT id FROM concept WHERE cs_id=1 AND code IN (SELECT value FROM LIST) ORDER BY id",
                text(codes),
            );
            assert_eq!(typed, json, "{codes:?}");
            // (the list in its own order, repeats kept: `typed::Provider::codes`)
            let (typed, json) = both(
                &ed,
                "SELECT c.id FROM LIST j CROSS JOIN concept c ON c.code=j.value AND c.cs_id=1 ORDER BY j.ORDER_KEY",
                text(codes),
            );
            assert_eq!(typed, json, "{codes:?}");
            assert_eq!(
                typed.len(),
                codes.iter().filter(|c| CODES.contains(c)).count()
            );
        }
        assert_eq!(
            both(
                &ed,
                "SELECT id FROM concept WHERE cs_id=1 AND code IN (SELECT value FROM LIST)",
                text(&CODES)
            )
            .0
            .len(),
            CODES.len()
        );
        // local IDs: numbers, as an ID set lists them; a long list needs no SQL variables
        for ids in [
            vec![],
            vec![3, 3, 99, 1],
            (0..200_000).collect::<Vec<i64>>(),
        ] {
            let values = ids.iter().map(|i| (*i).into()).collect();
            let (typed, json) = both(
                &ed,
                "SELECT id FROM concept WHERE id IN (SELECT value FROM LIST) ORDER BY id",
                values,
            );
            assert_eq!(typed, json);
        }
        let set: Set = [9, 2, 2, 5].into_iter().collect();
        let mut stmt = ed
            .db
            .prepare("SELECT group_concat(value) FROM rarray(?1)")
            .unwrap();
        let listed: String = stmt
            .query_row([sql_array(set.iter())], |r| r.get(0))
            .unwrap();
        assert_eq!(listed, "2,5,9");
    }

    #[test]
    fn probe_bits_evicts_beyond_256_probes_and_16_mib_word_budget() {
        let mut cache = ProbeBitsCache::default();
        // >256 distinct probes succeed via LRU eviction without exceeding entry or word caps.
        let small = std::sync::Arc::new(vec![1u64; 16]);
        for i in 0..400 {
            if i == 200 {
                // Touch k0 so it becomes MRU and survives the next 200 insertions while k1..k144 evict.
                assert!(cache.get("k0").is_some());
            }
            cache.insert(format!("k{i}"), small.clone());
            assert!(cache.len() <= PROBE_BITS_MAX_ENTRIES);
            assert!(cache.total_words() <= PROBE_BITS_MAX_WORDS);
        }
        assert_eq!(cache.len(), PROBE_BITS_MAX_ENTRIES);
        assert!(cache.peek("k0").is_some(), "recently touched key retained");
        assert!(cache.peek("k1").is_none(), "oldest untouched key evicted");
        assert!(cache.peek("k399").is_some(), "newest key retained");

        // Word-budget eviction: each 1 MiB bitmap is 131_072 u64 words; 20 of them exceed 16 MiB.
        cache.clear();
        let one_mib = std::sync::Arc::new(vec![0x55u64; 131_072]);
        for i in 0..20 {
            cache.insert(format!("big{i}"), one_mib.clone());
            assert!(cache.total_words() <= PROBE_BITS_MAX_WORDS);
        }
        assert_eq!(cache.len(), 16);
        assert_eq!(cache.total_words(), PROBE_BITS_MAX_WORDS);
        assert!(cache.peek("big0").is_none());
        assert!(cache.peek("big19").is_some());

        // Single bitmap exceeding 16 MiB is skipped cleanly without clearing existing entries.
        let huge = std::sync::Arc::new(vec![0u64; PROBE_BITS_MAX_WORDS + 1]);
        cache.insert("huge".into(), huge);
        assert!(cache.peek("huge").is_none());
        assert_eq!(cache.len(), 16);
    }

    #[test]
    fn language_names_build_slot_concurrency_cap_and_make_cap() {
        let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut guards = Vec::new();
        for _ in 0..MAX_CONCURRENT_LANGUAGE_BUILDS {
            guards.push(
                try_acquire_build_slot(&active)
                    .expect("slot available below MAX_CONCURRENT_LANGUAGE_BUILDS"),
            );
        }
        assert!(
            try_acquire_build_slot(&active).is_none(),
            "must reject concurrent build beyond cap"
        );
        guards.pop();
        let reacquired = try_acquire_build_slot(&active);
        assert!(reacquired.is_some(), "slot freed when drop guard drops");
        drop(reacquired);
        drop(guards);
        assert_eq!(active.load(std::sync::atomic::Ordering::Acquire), 0);

        // `make()` enforces MAX_LANGUAGE_NAME_CACHE consistently with `ready_or_make()`.
        let names = LanguageNamesOf::for_file(Some(std::path::PathBuf::from("nonexistent.db")));
        {
            let mut map = names.lists.lock().unwrap();
            for i in 0..MAX_LANGUAGE_NAME_CACHE {
                map.insert(format!("l{i}"), Default::default());
            }
        }
        // When cache is already at cap, make() returns Ok(false) without opening SQLite.
        assert!(!names.make("zz").unwrap());
        // Invalid language subtag also returns Ok(false).
        assert!(!names.make("en-US-123").unwrap());
    }

    #[test]
    fn language_names_removes_slot_on_failed_make_and_background_build() {
        let missing = std::env::temp_dir().join("fhirsmith-nonexistent-lang-names-test.db");
        let names = LanguageNamesOf::for_file(Some(missing));

        // Synchronous `make()` against a missing file returns Err and must NOT leak the slot.
        assert!(names.make("de").is_err());
        assert!(
            !names.lists.lock().unwrap().contains_key("de"),
            "failed make() must remove empty OnceLock slot"
        );

        // Background `ready_or_make()` against a missing file must clean up its slot so retry works.
        assert!(names.ready_or_make("fr").is_none());
        let deadline = crate::clock::Instant::now() + std::time::Duration::from_secs(5);
        while names.lists.lock().unwrap().contains_key("fr")
            && crate::clock::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !names.lists.lock().unwrap().contains_key("fr"),
            "failed background build must remove empty OnceLock slot"
        );
        assert_eq!(
            names
                .active_builds
                .load(std::sync::atomic::Ordering::Acquire),
            0,
            "build slot guard must be released after background failure"
        );
    }
}
