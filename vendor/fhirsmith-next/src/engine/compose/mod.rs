mod ext_filter;
mod implicit;
mod membership;
pub(crate) mod listed;
mod params;

pub(super) use ext_filter::filter_list::{Filter, FilterPlan, Filters};
pub(super) use ext_filter::{ExtFilter, ExtFilterKind, OfSource, ResolvedExt};
use ext_filter::{
    compile_nested_filter_vs, compile_nested_vs, is_prop_in_vs_filter, looks_like_vs_uri,
};
#[cfg(test)]
pub(super) use implicit::implicit_fhir_vs;
pub(super) use implicit::{IMPLICIT_DESCRIPTION, costly_implicit, implicit_description};
use implicit::{resolved_implicit, vcl_definition, vcl_invalid};
use membership::names_unknown_code;
pub(super) use membership::{AcceptsMemo, InvalidReason, Membership};
pub(super) use params::{
    merge_expansion_parameters, same_url_supplement_issues, value_set_display_language,
    value_set_version,
};

use super::*;
use std::cell::OnceCell;
use std::ops::Deref;
use std::sync::Arc;

/// The exact resource selected by the view, including its version and overlays.
/// Retain the complete annotation-bearing source until projection at the wire.
#[derive(Clone)]
pub(super) enum Definition {
    /// An installed or client-supplied indexed resource, with its definition when that is not
    /// its `resource` (an installed or large uploaded ValueSet holds its compose as text:
    /// `Indexed::resource_with_concepts`).
    Catalog(Arc<crate::Indexed>, Option<Arc<Value>>),
    Inline(Arc<Value>),
    /// A synthesized implicit ValueSet (`resolved_implicit`), which stamps a wall-clock `date`.
    Implicit(Arc<Value>),
}
impl Definition {
    fn owned(v: Value) -> Self {
        Self::Inline(Arc::new(v))
    }
    fn implicit(v: Value) -> Self {
        Self::Implicit(Arc::new(v))
    }
    fn catalog(row: Arc<crate::Indexed>) -> Tx<Self> {
        let parsed = match row.try_parsed_definition()? {
            Some(definition) => Some(definition),
            None => match row.resource_with_concepts() {
                std::borrow::Cow::Owned(definition) => Some(Arc::new(definition)),
                std::borrow::Cow::Borrowed(_) => None,
            },
        };
        Ok(Self::Catalog(row, parsed))
    }
}
impl Definition {
    /// The indexed resource, for a catalog or upload-indexed definition.
    pub(super) fn resource(&self) -> Option<&Arc<crate::Indexed>> {
        match self {
            Self::Catalog(resource, _) => Some(resource),
            Self::Inline(_) | Self::Implicit(_) => None,
        }
    }
}
impl Deref for Definition {
    type Target = Value;
    fn deref(&self) -> &Value {
        match self {
            Self::Catalog(_, Some(definition)) => definition,
            Self::Catalog(row, None) => &row.resource,
            Self::Inline(row) | Self::Implicit(row) => row.as_ref(),
        }
    }
}
pub(super) struct ConceptList {
    definition: Definition,
    kind: &'static str,
    clause: usize,
    /// The filter half of an include that lists codes and has filters (see `compile`):
    /// the include's codes belong to the other half.
    unlisted: bool,
    codes: OnceCell<HashSet<String>>,
    /// Lazily populated ASCII-lowercased code set for case-insensitive lookups.
    codes_folded: OnceCell<HashSet<String>>,
    /// how many codes were looked for in the list before `codes` was built (`lists`)
    scans: std::cell::Cell<u8>,
    canonical: OnceCell<HashSet<String>>,
}
impl Deref for ConceptList {
    type Target = [Value];
    fn deref(&self) -> &[Value] {
        if self.unlisted {
            return &[];
        }
        list(
            &self.definition["compose"][self.kind][self.clause],
            "concept",
        )
    }
}
impl ConceptList {
    fn new(definition: &Definition, kind: &'static str, clause: usize, unlisted: bool) -> Self {
        Self {
            definition: definition.clone(),
            kind,
            clause,
            unlisted,
            codes: OnceCell::new(),
            codes_folded: OnceCell::new(),
            scans: Default::default(),
            canonical: OnceCell::new(),
        }
    }
    pub fn resource(&self) -> Option<&Arc<crate::Indexed>> {
        self.definition.resource()
    }
    /// The compose list (`include` or `exclude`) and the position of this list's clause in it.
    pub fn clause(&self) -> (&'static str, usize) {
        (self.kind, self.clause)
    }

    /// Whether a listed code is an alias of `code` in the edition that serves the system.
    fn lists_alias_of(
        &self,
        view: &View,
        system: &str,
        version: Option<&str>,
        code: &str,
    ) -> Tx<bool> {
        if !view
            .edition_config(system, version.unwrap_or(""))
            .is_some_and(|e| e.has_aliases())
        {
            return Ok(false);
        }
        if self.canonical.get().is_none() {
            let listed: Vec<String> = self.listed().iter().cloned().collect();
            let found = view.probe_codes(system, version, &listed)?;
            let _ = self.canonical.set(found.into_values().collect());
        }
        Ok(self.canonical.get().unwrap().contains(code))
    }
    /// Whether the list names `code` (`listed`): the first few codes asked are looked for
    /// in the list itself, rather than building the set for a validation of one code.
    pub fn lists(&self, code: &str) -> bool {
        if let Some(codes) = self.codes.get() {
            return codes.contains(code);
        }
        if self.scans.get() < 4 {
            self.scans.set(self.scans.get() + 1);
            return self.iter().any(|v| field(v, "code") == Some(code));
        }
        self.listed().contains(code)
    }
    /// Case-insensitive (`eq_ignore_ascii_case`) counterpart to `lists`, backed by a lazy
    /// `OnceCell<HashSet<String>>` once `scans` crosses the single-code threshold.
    pub fn lists_ignore_ascii_case(&self, code: &str) -> bool {
        let lookup = |folded: &HashSet<String>| {
            if code.bytes().any(|b| b.is_ascii_uppercase()) {
                folded.contains(&code.to_ascii_lowercase())
            } else {
                folded.contains(code)
            }
        };
        if let Some(folded) = self.codes_folded.get() {
            return lookup(folded);
        }
        if self.scans.get() < 4 {
            self.scans.set(self.scans.get() + 1);
            return self
                .iter()
                .any(|v| field(v, "code").is_some_and(|s| s.eq_ignore_ascii_case(code)));
        }
        let folded = self.codes_folded.get_or_init(|| {
            self.iter()
                .filter_map(|v| field(v, "code").map(str::to_ascii_lowercase))
                .collect()
        });
        lookup(folded)
    }
    /// Whether the list names no code (`listed` is empty).
    pub fn lists_none(&self) -> bool {
        match self.codes.get() {
            Some(codes) => codes.is_empty(),
            None => self.iter().all(|v| field(v, "code").is_none()),
        }
    }
    pub fn listed(&self) -> &HashSet<String> {
        self.codes.get_or_init(|| {
            self.iter()
                .filter_map(|v| field(v, "code").map(str::to_owned))
                .collect()
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Key {
    pub system: String,
    pub version: String,
    pub code: String,
}
/// A key hashes by its code: the keys a map holds mostly share their system and version,
/// whose hashing was most of looking a key up (equal keys still compare whole).
impl std::hash::Hash for Key {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.code.hash(state);
    }
}
/// The codes an expansion has kept, by identity (`WordHasher`: SipHash was a fifth of
/// walking an expansion of imports).
pub(super) type KeySet =
    HashSet<Key, std::hash::BuildHasherDefault<crate::text_search::WordHasher>>;

/// Selections clone members as imports are combined and filtered. Keep the common
/// flat stored row in its original definition throughout those copies.
#[derive(Clone)]
pub(super) enum Annotation {
    Stored(Rc<Definition>, usize),
    Owned(Rc<Value>),
}

impl From<Value> for Annotation {
    fn from(value: Value) -> Self {
        Self::Owned(Rc::new(value))
    }
}

impl Deref for Annotation {
    type Target = Value;
    fn deref(&self) -> &Value {
        match self {
            Self::Stored(vs, index) => &vs["expansion"]["contains"][*index],
            Self::Owned(value) => value,
        }
    }
}

#[derive(Clone)]
pub(super) struct Member {
    pub key: Key,
    pub annotation: Option<Annotation>,
    pub stored_declarations: Option<Rc<HashMap<String, Value>>>,
    pub source: Option<Rc<View>>,
    /// Set when an enclosing ValueSet's compose names multiple versions of this system (`doing_version`).
    pub with_version: bool,
    /// `Some(index)` when this member came from a stored expansion's flattened `contains` tree.
    pub stored_index: Option<usize>,
}

impl Member {
    pub fn plain(key: Key) -> Self {
        Self {
            key,
            annotation: None,
            stored_declarations: None,
            source: None,
            with_version: false,
            stored_index: None,
        }
    }

    pub fn is_stored(&self) -> bool {
        self.stored_index.is_some()
    }
}

enum StoredSlot {
    One(usize),
    Many(Vec<usize>),
}

/// Stable index assigned to each `Node` created during `compose::compile`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(super) struct NodeId(pub u32);

/// Stable index assigned to each `Clause` created during `compose::compile`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(super) struct ClauseId(pub u32);

#[derive(Default)]
struct IdAlloc {
    next_node: std::cell::Cell<u32>,
    next_clause: std::cell::Cell<u32>,
}

impl IdAlloc {
    fn node(&self) -> NodeId {
        let id = self.next_node.get();
        self.next_node
            .set(id.checked_add(1).expect("NodeId overflow"));
        NodeId(id)
    }

    fn clause(&self) -> ClauseId {
        let id = self.next_clause.get();
        self.next_clause
            .set(id.checked_add(1).expect("ClauseId overflow"));
        ClauseId(id)
    }
}

#[derive(Default)]
struct CompileState {
    memo: HashMap<(String, Vec<String>), Rc<Node>>,
    ids: Rc<IdAlloc>,
}

impl CompileState {
    fn fresh_memo(&self) -> Self {
        Self {
            memo: HashMap::new(),
            ids: Rc::clone(&self.ids),
        }
    }
}

pub(super) struct Node {
    pub id: NodeId,
    pub view: View,
    pub definition: Definition,
    pub canonical: Option<String>,
    pub import_version_defaults: Vec<(&'static str, String)>,
    pub no_membership_definition: bool,
    /// Why a validation finds the value set invalid: each code its includes list, then each
    /// concept filter, that names a code the code system does not have, in compose order
    /// (FHIRsmith tx/workers/validate.js invalidContentMessages: the value set's own includes,
    /// not those of a value set it imports). The listed codes are looked up only when a
    /// validation reports them (`Node::invalid_messages`): only an answer whose code is not
    /// in the value set does.
    pub invalid_definition: Vec<InvalidReason>,
    /// Warnings of an expansion about codes an include names that its code system does
    /// not have, found while compiling (see `unknown_filter_codes`), in compose order.
    pub unknown_codes: Vec<UnknownNote>,
    pub includes: Vec<Clause>,
    pub excludes: Vec<Clause>,
    /// Includes and excludes left out because a filter names a code the code system does
    /// not have (`unknown_filter_codes`): `("include" | "exclude", position, clause)`, where
    /// `position` is the index in `includes` or `excludes` the clause would have had. They
    /// select nothing, but the expansion still reports their code system and value sets as
    /// used (see `reported_clauses`).
    pub dropped: Vec<(&'static str, usize, Clause)>,
    /// Includes of the value set being expanded whose code system (version) is not
    /// available, with the position in `includes` each would have had: FHIRsmith fails the
    /// expansion only when its walk reaches one (tx/workers/expand.js includeCodes, where
    /// checkSource allows a missing code system), and a paged walk stops once its page is full
    /// and it has seen as many codes as the response limit (#finishIfPageFilled).
    pub deferred: Vec<(usize, TxError)>,
    pub stored: Option<Vec<Member>>,
    stored_index: OnceCell<HashMap<String, StoredSlot>>,
    included_editions: OnceCell<Box<[(String, String)]>>,
    /// Keep the original hierarchy and parameters, even when all rows were nested.
    stored_source: Option<Rc<Definition>>,
    pub closed: bool,
    pub active: bool,
    pub versions_match: bool,
    /// Whether `versions_match` was asked for (the request or the compose's expansion
    /// parameter) rather than inferred from an include and exclude of two versions of one
    /// code system (tx/workers/expand.js checkForExclusionVersionSpecialCase); each is echoed
    /// in its own place.
    pub versions_match_asked: bool,
    /// Whether this ValueSet's own `compose.include`/`compose.exclude` names the same
    /// code system with two different declared versions (tx/workers/expand.js `doingVersion`).
    pub doing_version: bool,
    pub declarations: HashMap<String, Value>,
    pub language: Option<String>,
}

impl Node {
    pub(super) fn stored_expansion(&self) -> &Value {
        self.stored_source
            .as_ref()
            .map_or(&Value::Null, |source| &source["expansion"])
    }
}

pub(super) struct Clause {
    pub id: ClauseId,
    pub system: Option<String>,
    pub version: String,
    pub declared_version: Option<String>,
    pub applied_version_rule: Option<(&'static str, String)>,
    unresolved: Option<TxError>,
    /// Validation already checked ordinary filter operands and dropped unknown ones.
    pub filter_codes_checked: bool,
    pub filters: Filters,
    pub concepts: ConceptList,
    pub imports: Vec<Rc<Node>>,
}

/// A warning an expansion carries about a code its value set names that the code system
/// does not have (FHIRsmith tx/workers/expand.js `#unknownCode`): `key` identifies it, so
/// it is reported once; `clause` is the include it came from.
#[derive(Clone)]
pub(super) struct UnknownNote {
    pub clause: usize,
    pub key: String,
    pub id: &'static str,
    pub text: String,
}

impl UnknownNote {
    /// A code an include lists. `canonical` is `system` or `system|version`.
    pub fn listed(clause: usize, canonical: &str, code: &str) -> Self {
        Self {
            clause,
            key: format!("{canonical}#{code}"),
            id: "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE",
            text: format!(
                "The value set includes the code '{code}', which is not in the code system '{canonical}', so it is not in the expansion"
            ),
        }
    }
    /// The error `$expand` gives instead of this warning with `errors_for_invalid_codes`.
    pub fn error(&self) -> TxError {
        let text = self
            .text
            .replace(
                ", so it is not in the expansion",
                ", so the value set can't be expanded",
            )
            .replace(
                ", so the filter matches no codes",
                ", so the value set can't be expanded",
            );
        TxError::new(422, "code-invalid", text)
            .with_terminology("invalid-code", &format!("{}_ERROR", self.id))
    }
}

pub(super) fn code_system_canonical(system: &str, version: &str) -> String {
    if version.is_empty() {
        system.into()
    } else {
        format!("{system}|{version}")
    }
}

fn sctid(value: &str) -> bool {
    let value = value.trim();
    (6..=18).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// Validate before probing for unknown concepts. A malformed id is a filter
/// error even in warning mode. Concrete literals are read by the edition.
fn snomed_operand(view: &View, system: &str, version: Option<&str>, f: &Value) -> Tx<()> {
    let prop = field(f, "property").unwrap();
    let op = field(f, "op").unwrap();
    let value = field(f, "value").unwrap();
    if op == "=" && sctid(prop) && view.concrete_attribute(system, version, prop)? {
        return Ok(());
    }
    if (matches!(prop, "concept" | "code")
        && matches!(
            op,
            "=" | "is-a"
                | "is-not-a"
                | "child-of"
                | "descendent-of"
                | "descendent-leaf"
                | "generalizes"
        )
        || op == "=" && (prop == "moduleId" || sctid(prop)))
        && !sctid(value)
    {
        let id = "VALUESET_BAD_FILTER_VALUE_CODE";
        return Err(TxError::new(
            422,
            "invalid",
            crate::engine::translate_message(None, id, &[prop, value]).unwrap(),
        )
        .with_terminology("vs-invalid", id));
    }
    Ok(())
}

/// The codes a concept filter selects by, for the filters FHIRsmith checks
/// (tx/workers/expand.js `filterConceptCodes`). SNOMED also names module and attribute
/// concepts. A concrete value, even a six-digit number, never names a concept.
pub(super) fn filter_concept_codes(
    view: &View,
    sys: &str,
    version: Option<&str>,
    f: &Value,
) -> Tx<Vec<String>> {
    if field(f, "op") == Some("=")
        && view.snomed_grammar(sys)
        && view.uses_native_edition(sys, version.unwrap_or_default())
    {
        let prop = field(f, "property").unwrap_or("");
        let value = field(f, "value").unwrap_or("");
        if prop == "moduleId" {
            return Ok(vec![value.trim().into()]);
        }
        if sctid(prop) && sctid(value) {
            let mut codes = vec![prop.trim().into()];
            if !view.concrete_attribute(sys, version, prop)? {
                codes.push(value.trim().into());
            }
            return Ok(codes);
        }
    }
    if field(f, "property") == Some("code")
        && view
            .edition_config(sys, version.unwrap_or_default())
            .is_some_and(|c| c.cpt_grammar)
    {
        // CPT `code in` takes alphabetical ranges, not concept codes to pre-check.
        return Ok(Vec::new());
    }
    Ok(ordinary_concept_codes(f).unwrap_or_default())
}

fn ordinary_concept_codes(f: &Value) -> Option<Vec<String>> {
    let (Some("concept" | "code"), Some(op), Some(value)) =
        (field(f, "property"), field(f, "op"), field(f, "value"))
    else {
        return None;
    };
    match op {
        "in" => Some(
            crate::edition::snomed_list_codes(value)
                .map(str::to_owned)
                .collect(),
        ),
        "=" | "is-a" | "is-not-a" | "descendent-of" | "child-of" | "descendent-leaf"
        | "generalizes" => Some(vec![value.to_owned()]),
        _ => None,
    }
}

struct UnknownFilterScope<'a> {
    key: &'static str,
    index: usize,
    clause: &'a Value,
    system: &'a str,
    version: &'a str,
    filters: &'a Filters,
    policy: crate::catalog::UnknownCode,
}

/// An include's ordinary filters with their positions in the compose as written, for the
/// checks that concern ordinary filters only (an `of` or property-in-value-set filter is
/// checked as it is resolved).
fn ordinary(filters: &Filters) -> impl Iterator<Item = (usize, &Value)> {
    filters.iter().filter_map(|filter| match filter {
        Filter::Fhir(i, f) => Some((i, f)),
        Filter::Ext(_) => None,
    })
}

/// The filters of one include or exclude of an expansion that name a code the code system
/// does not have. Returns whether the clause selects nothing. With
/// `UnknownCode::Error` (manifest `errors_for_invalid_codes`) such a filter fails the
/// expansion; otherwise the clause adds no codes and, for an include, the expansion warns
/// (`notes`), after a warning for each code the include lists that is not there either,
/// as FHIRsmith looks at an include's codes before its filters. An exclude is not reported:
/// it excludes nothing.
fn unknown_filter_codes(
    view: &View,
    scope: UnknownFilterScope<'_>,
    notes: &mut Vec<UnknownNote>,
) -> Tx<bool> {
    use crate::catalog::UnknownCode;
    let UnknownFilterScope {
        key,
        index,
        clause,
        system: sys,
        version,
        filters,
        policy,
    } = scope;
    let bound = code_system_canonical(sys, version);

    let filter_note = |f: &Value| {
        let (p, op, value) = (
            f["property"].as_str().unwrap(),
            f["op"].as_str().unwrap(),
            f["value"].as_str().unwrap(),
        );
        UnknownNote {
            clause: index,
            key: format!("{bound}#{p} {op} {value}"),
            id: "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE",
            text: format!(
                "The value set {key} filter '{p} {op} {value}' refers to a code that is not in the code system '{bound}', so the filter matches no codes"
            ),
        }
    };
    let mut found_unknown = Vec::new();
    for (filter_index, f) in ordinary(filters) {
        if view.snomed_grammar(sys) && f["property"] == "constraint" && f["op"] == "=" {
            view.check_ecl(
                ver(version),
                field(f, "value").unwrap_or(""),
                format!("ValueSet.compose.{key}[{index}].filter[{filter_index}]"),
            )?;
        }
        let codes = filter_concept_codes(view, sys, ver(version), f)?;
        if !codes.is_empty() {
            let found = view.probe_codes(sys, ver(version), &codes)?;
            if codes.iter().any(|code| !found.contains_key(code)) {
                if policy == UnknownCode::Error && key == "exclude" {
                    return Err(filter_note(f).error());
                }
                found_unknown.push(filter_note(f));
            }
        }
    }
    if found_unknown.is_empty() {
        return Ok(false);
    }
    if key == "include" {
        // The include's own codes come first, and are not looked at again: the clause
        // is dropped.
        let codes: Vec<String> = list(clause, "concept")
            .iter()
            .filter_map(|v| field(v, "code").map(str::to_owned))
            .collect();
        for chunk in codes.chunks(512) {
            let found = view.probe_codes(sys, ver(version), chunk)?;
            for code in chunk.iter().filter(|c| !found.contains_key(*c)) {
                let note = UnknownNote::listed(index, &bound, code);
                if policy == UnknownCode::Error {
                    return Err(note.error());
                }
                notes.push(note);
            }
        }
        if policy == UnknownCode::Error {
            return Err(found_unknown.swap_remove(0).error());
        }
        notes.extend(found_unknown);
    }
    Ok(true)
}

pub(super) fn definition(
    view: &View,
    url: &str,
    version: Option<&str>,
    parent: &Value,
) -> Tx<Definition> {
    if let Some(id) = url.strip_prefix('#') {
        return list(parent, "contained")
            .iter()
            .find(|r| r["resourceType"] == "ValueSet" && r["id"] == id)
            .cloned()
            .map(Definition::owned)
            .ok_or_else(|| {
                TxError::new(
                    422,
                    "not-found",
                    format!("Unable to find included value set '{url}'"),
                )
                .with_terminology("unknown", "VS_EXP_IMPORT_UNK")
            });
    }
    if let Some(res) = crate::vcl::implicit_expression_strict(url) {
        let expression = res.map_err(|e| vcl_invalid(url, e))?;
        return vcl_definition(url, &expression);
    }
    if url.contains("?fhir_vs=") {
        let found = match view.value_set_handle(url, version)? {
            Some(handle) => Some(Definition::catalog(handle)?),
            None => match view.resolve_fallible("ValueSet", url, version)? {
                Some(r) => Some(Definition::owned(r)),
                None => resolved_implicit(view, url, version).map(Definition::implicit),
            },
        };
        if let Some(v) = found {
            return Ok(v);
        }
    }
    // A url with a version and a version beside it name one value set only when they agree:
    // FHIRsmith looks for the url as given (a resource's `url|version`) at the version given
    // (tx/workers/worker.js findInAdditionalResources), and names both in its message
    let (url, version) = match (url.split_once('|'), version) {
        (Some((u, piped)), Some(asked))
            if asked != piped
                && view
                    .resolve_fallible("ValueSet", u, Some(asked))?
                    .is_none_or(|r| field(&r, "version") != Some(piped)) =>
        {
            return Err(TxError::new(
                422,
                "not-found",
                format!("A definition for the value Set '{url}|{asked}' could not be found"),
            )
            .with_terminology("not-found", "Unable_to_resolve_value_Set_"));
        }
        (Some((u, piped)), _) => (u, Some(piped)),
        (None, version) => (url, version),
    };
    view.check_release_comparison("ValueSet", url, version)?;
    let found = match view.value_set_handle(url, version)? {
        Some(handle) => Some(Definition::catalog(handle)?),
        None => match view.resolve_fallible("ValueSet", url, version)? {
            Some(r) => Some(Definition::owned(r)),
            None => resolved_implicit(view, url, version).map(Definition::implicit),
        },
    };
    found.ok_or_else(|| {
        let target = version.map_or_else(|| url.to_owned(), |v| format!("{url}|{v}"));
        TxError::new(
            422,
            "not-found",
            format!("A definition for the value Set '{target}' could not be found"),
        )
        .with_terminology("not-found", "Unable_to_resolve_value_Set_")
    })
}

pub(super) fn unknown_expansion_system(
    view: &View,
    system: &str,
    version: Option<&str>,
) -> TxError {
    let (id, text) = if let Some(v) = version {
        let versions = view.presented_versions(system);
        let prefix = format!(
            "A definition for CodeSystem '{system}' version '{v}' could not be found, so the value set cannot be expanded."
        );
        if versions.is_empty() {
            (
                "UNKNOWN_CODESYSTEM_VERSION_EXP_NONE",
                format!("{prefix} No versions of this code system are known"),
            )
        } else {
            let mut listed = versions;
            let last = listed.pop().unwrap();
            let names = match listed.len() {
                0 => last,
                1 => format!("{} or {last}", listed[0]),
                _ => format!("{} and {last}", listed.join(", ")),
            };
            (
                "UNKNOWN_CODESYSTEM_VERSION_EXP",
                format!("{prefix} Valid versions: {names}"),
            )
        }
    } else {
        (
            "UNKNOWN_CODESYSTEM_EXP",
            format!(
                "A definition for CodeSystem '{system}' could not be found, so the value set cannot be expanded"
            ),
        )
    };
    TxError::new(422, "not-found", text).with_terminology("not-found", id)
}

fn canonical(v: &Value) -> Option<String> {
    field(v, "url")
        .map(|url| field(v, "version").map_or_else(|| url.to_owned(), |v| format!("{url}|{v}")))
}

pub(super) fn resolve_root(view: &View, p: &Value, validation: bool) -> Tx<Definition> {
    // (a valueSet parameter of another type is none: expand.js, validate.js resolveValueSet)
    Ok(match resource(p, "valueSet") {
        // (the index `View::with_params` made of it, rather than a copy)
        Some(v) => match view.supplied_index(v) {
            Some(index) => Definition::catalog(index)?,
            None => Definition::owned(v.clone()),
        },
        None => {
            let url = string(p, "url").ok_or_else(|| {
                invalid("Must provide either a ValueSet resource or a url parameter")
            })?;
            let stated = value_set_version(p);
            // FHIRsmith applies the version rules to the value set a validation names
            // (tx/workers/validate.js resolveValueSet) and none of them to the value set
            // an expansion names.
            let version = if validation {
                view.hint("force-system-version", url)
                    .or(stated)
                    .or_else(|| view.unversioned_rule(url).map(|(_, version)| version))
            } else {
                stated
            };
            match definition(view, url, version, &Value::Null) {
                // FHIRsmith's $expand reports the value set it was asked for in its own words,
                // with no message id and the message repeated as diagnostics
                // (tx/workers/expand.js handleTypeLevelExpand, operation-outcome.js buildIssue)
                Err(e) if !validation && e.status == 422 && e.code == "not-found" => {
                    return Err(TxError::new(
                        422,
                        "not-found",
                        match version {
                            Some(v) => format!("ValueSet not found: {url} version {v}"),
                            None => format!("ValueSet not found: {url}"),
                        },
                    )
                    .with_terminology("not-found", "")
                    .with_diagnostics());
                }
                other => other?,
            }
        }
    })
}

pub(super) fn root(view: &View, p: &Value, validation: bool) -> Tx<(Definition, Rc<Node>)> {
    let vs = resolve_root(view, p, validation)?;
    let node = compile_root(view, &vs, p, validation)?;
    Ok((vs, node))
}

pub(super) fn compile_root(
    view: &View,
    vs: &Definition,
    p: &Value,
    validation: bool,
) -> Tx<Rc<Node>> {
    let merged = merge_expansion_parameters(vs, p);
    let (p, with_embedded) = match &merged {
        Some((merged_p, delta_p)) => (merged_p, Some(view.with_params(delta_p))),
        None => (p, None),
    };
    let view = with_embedded.as_ref().unwrap_or(view);
    let localized =
        value_set_display_language(vs, p).map(|language| view.with_term_languages(language));
    let view = localized.as_ref().unwrap_or(view);
    // PR `#492` (`3c62c2e5`, `tx/workers/worker.js`): sessionless `additionalResources` includes
    // primary inline resources (such as `valueSet`), so an inline ValueSet cycle is detected
    // cleanly as 400 `VALUESET_CIRCULAR_REFERENCE` rather than 422 `VS_EXP_IMPORT_UNK`.
    let inline_only_root = None;
    let node = compile(
        view,
        vs,
        vs,
        &mut canonical(vs).into_iter().collect(),
        &[],
        &mut CompileState::default(),
        CompileOptions {
            validation,
            versions_match: arg(p, "versionsMatch").and_then(Value::as_bool),
            is_root: true,
            request: p,
            inline_only_root,
        },
    )?;
    // An expansion checks its required supplements after the walk (expand.rs).
    if validation {
        required_supplements(&node)?;
    }
    Ok(node)
}

/// Fails when a supplement the value set or request requires applies to none of the
/// code system versions the compose resolved to.
pub(super) fn required_supplements(node: &Node) -> Tx<()> {
    if !node.view.has_required_supplements() {
        return Ok(());
    }
    let mut editions = vec![];
    node.editions(&mut editions, true);
    node.view.check_required_for(&editions)
}

#[derive(Clone, Copy)]
struct CompileOptions<'a> {
    validation: bool,
    versions_match: Option<bool>,
    /// An include of the value set being expanded whose code system (version) is not
    /// available is noted in `Node::deferred` instead of failing the compile.
    is_root: bool,
    /// The request's parameters: whether a stored expansion can answer them
    /// (`stored_expansion::refusal`).
    request: &'a Value,
    /// When the root ValueSet came only from an inline `valueSet` parameter (and not from
    /// `tx-resource`), exclude it from import resolution to match FHIRsmith's `findValueSet`.
    inline_only_root: Option<&'a Arc<crate::Indexed>>,
}

/// Resolves an imported ValueSet URI.
fn definition_for_import(
    view: &View,
    url: &str,
    version: Option<&str>,
    parent: &Value,
    _inline_only_root: Option<&Arc<crate::Indexed>>,
) -> Tx<Definition> {
    definition(view, url, version, parent)
}

fn compile(
    view: &View,
    vs: &Definition,
    container: &Value,
    path: &mut Vec<String>,
    inherited_layers: &[String],
    state: &mut CompileState,
    options: CompileOptions<'_>,
) -> Tx<Rc<Node>> {
    let CompileOptions {
        validation,
        versions_match,
        is_root,
        request,
        inline_only_root,
    } = options;
    view.check()?;
    if path.len() > 100 {
        return Err(invalid("ValueSet imports exceed 100 levels"));
    }
    let mut required: Vec<_> = list(vs, "extension")
        .iter()
        .filter(|e| {
            field(e, "url").is_some_and(|u| {
                u.ends_with("valueset-supplement") || u.ends_with("valueset-supplement-required")
            })
        })
        .filter_map(|e| typed(e)?.1.as_str().map(String::from))
        .collect();
    // The root already merged its compose parameters. Imported ValueSets
    // contribute only their own supplements to this branch and its imports.
    if validation
        && !is_root
        && let Some((_, delta)) = merge_expansion_parameters(vs, &Value::Null)
    {
        required.extend(
            list(&delta, "parameter")
                .iter()
                .filter(|p| p["name"] == "useSupplement")
                .filter_map(|p| typed(p)?.1.as_str().map(str::to_owned)),
        );
    }
    if vs["resourceType"] != "ValueSet" {
        return Err(invalid("Expected a ValueSet resource"));
    }
    if !validation && vs["compose"].is_null() && vs["expansion"].is_null() {
        // tx/workers/expand.js: a 422 naming the value set
        let vurl = match (field(vs, "url"), field(vs, "version")) {
            (Some(url), Some(version)) => format!("{url}|{version}"),
            (url, _) => url.unwrap_or("").to_owned(),
        };
        let mut error = invalid(format!(
            "The value set {vurl} has no compose and no expansion, so it cannot be expanded"
        ))
        .with_terminology("vs-invalid", "VALUESET_NO_COMPOSE");
        error.status = 422;
        return Err(error);
    }
    // the whole value set: there is nowhere in it a modifier extension does not matter
    // (tx/workers/expand.js expand, validate.js prepare: checkNoModifiersAnywhere)
    let unknown_modifier = match vs {
        Definition::Catalog(row, _) => row.unknown_modifier().cloned(),
        Definition::Inline(value) | Definition::Implicit(value) => crate::modifiers::find(value, &[]),
    };
    // (implicit rules first: validate.js prepare, expand.js expand)
    if let Some(refusal) = crate::modifiers::implicit_rules_refusal(vs) {
        return Err(refusal);
    }
    if let Some(finding) = unknown_modifier {
        return Err(crate::modifiers::refusal(
            "ValueSet",
            &crate::modifiers::vurl(vs),
            &finding,
        ));
    }
    let compose = &vs["compose"];
    if compose.get("lockedDate").is_some() {
        if validation {
            return Err(unsupported(
                "Historical lockedDate resolution is unavailable",
            ));
        }
        // PR `#492` (`f1655243`, `tx/workers/worker.js` `checkNoLockedDate`, called from
        // `expand.js:2588` with `source.url`): 422 `business-rule` thrown `Issue` (no `diagnostics`).
        let url = field(vs, "url").unwrap_or("undefined");
        return Err(TxError::new(
            422,
            "business-rule",
            format!(
                "Cannot process ValueSet {url} due to the presence of a lockedDate on the compose"
            ),
        )
        .into_issue());
    }
    let exp = &vs["expansion"];
    // The compose is what is expanded; the stored expansion is the answer only when there is
    // no compose, or, for an expansion, when a code system the compose names is not available
    // (FHIRsmith tx/workers/expand.js useStoredExpansion), and then only when it was made the
    // way the request asks (`stored_expansion::refusal`).
    let uses_stored = !exp.is_null()
        && (compose.is_null()
            || (!validation && stored_expansion::compose_unavailable(view, compose)));
    // For a stored expansion on $expand, `stored_expansion::refusal` checks requested and
    // extension supplements against `stored.parameter` `used-supplement` BEFORE any server-side
    // supplement lookup (tx/workers/expand.js:2455-2463, `handleStored`:2295-2300).
    let view = if uses_stored && !validation {
        view.clone()
    } else {
        view.with_required(&required)?
    };
    let mut layers = inherited_layers.to_vec();
    for layer in &required {
        if !layers.contains(layer) {
            layers.push(layer.clone())
        }
    }
    // tx/workers/expand.js:1162-1169 `checkSource`: `doingVersion` is true iff this ValueSet's
    // own `compose.include`/`compose.exclude` clauses name the same system with different
    // declared versions (not across distinct imported ValueSets).
    let mut declared_versions = HashMap::new();
    let mut doing_version = false;
    for clause in list(compose, "include")
        .iter()
        .chain(list(compose, "exclude"))
    {
        if let Some(sys) = field(clause, "system")
            && let Some(previous) = declared_versions.insert(sys, field(clause, "version"))
            && previous != field(clause, "version")
        {
            doing_version = true;
        }
    }
    let mut node = Node {
        id: state.ids.node(),
        view: view.clone(),
        definition: vs.clone(),
        canonical: canonical(vs),
        import_version_defaults: vec![],
        invalid_definition: vec![],
        unknown_codes: vec![],
        no_membership_definition: compose.is_null() && exp.is_null(),
        includes: vec![],
        excludes: vec![],
        dropped: vec![],
        deferred: vec![],
        stored: None,
        stored_index: OnceCell::new(),
        included_editions: OnceCell::new(),
        stored_source: None,
        closed: true,
        declarations: HashMap::new(),
        language: field(vs, "language").map(str::to_owned),
        active: compose.get("inactive") == Some(&Value::Bool(false)),
        versions_match: false,
        versions_match_asked: false,
        doing_version,
    };
    for property in list(exp, "property").iter().cloned().chain(
        list(exp, "extension")
            .iter()
            .filter(|e| e["url"] == PROPERTY_DECL)
            .map(crate::release::decode_extension),
    ) {
        if let Some(code) = field(&property, "code") {
            node.declarations.insert(code.into(), property);
        }
    }
    if uses_stored {
        // Flat annotations refer back to their source array. Retain the restored rows
        // without copying the catalog's compose or changing its shared definition.
        let source = Rc::new(
            if let Some(row) = vs.resource()
                && let Some(restored) = row.detached_expansion(exp)?
            {
                let mut source = Value::Null;
                source["expansion"] = restored;
                Definition::owned(source)
            } else {
                vs.clone()
            },
        );
        let exp = &source["expansion"];
        let purpose = if validation {
            stored_expansion::Purpose::Validate
        } else {
            stored_expansion::Purpose::Expand
        };
        if let Some(refused) =
            stored_expansion::refusal(&view, vs, exp, request, &node.declarations, purpose)
        {
            return Err(refused);
        }
        let mut rows = vec![];
        let declarations = Rc::new(node.declarations.clone());
        flatten(&source, exp, "", "", &declarations, 0, &mut rows)?;
        node.closed = !list(exp, "extension").iter().any(|e| {
            field(e, "url").is_some_and(|v| v.ends_with("valueset-unclosed"))
                && e["valueBoolean"] == true
        });
        node.stored = Some(rows);
        node.stored_source = Some(source);
    } else {
        for (key, target) in [
            ("include", &mut node.includes),
            ("exclude", &mut node.excludes),
        ] {
            if compose
                .get(key)
                .is_some_and(|v| !v.is_array() && !v.is_null())
            {
                return Err(invalid(format!("ValueSet.compose.{key} must be an array")));
            }
            for (index, c) in list(compose, key).iter().enumerate() {
                view.check()?;
                if !c["concept"].is_null() && c["system"].is_null() {
                    return Err(invalid(format!("{key}[{index}].concept requires a system")));
                }
                if !c["filter"].is_null() && c["system"].is_null() {
                    return Err(invalid(format!("{key}[{index}].filter requires a system")));
                }
                let system = field(c, "system").map(str::to_owned);
                let declared_version = field(c, "version").map(str::to_owned);
                if let Some(s) = &system {
                    view.version_rule_conflict(s, declared_version.as_deref())?;
                }
                let applied_version_rule = if validation {
                    None
                } else {
                    system.as_deref().and_then(|s| {
                        if declared_version.is_some() {
                            view.named_hint("force-system-version", s)
                        } else {
                            view.unversioned_rule(s)
                        }
                        .map(|(name, hint)| (name, hint.to_owned()))
                    })
                };
                let (version, unresolved) = if let Some(s) = &system {
                    let requested = applied_version_rule
                        .as_ref()
                        .map(|(_, v)| v.as_str())
                        .or(declared_version.as_deref());
                    // FHIRsmith refuses to expand a system that carries its own |version
                    // unless the include states the same version beside it
                    // (tx/provider.js getCodeSystemProvider, reached with version ''
                    // from tx/workers/worker.js findCodeSystem).
                    if !validation
                        && let Some((_, embedded)) = s.split_once('|')
                        && requested != Some(embedded)
                    {
                        return Err(TxError::new(
                            422,
                            "processing",
                            format!(
                                "Version inconsistent in {s}: {embedded} vs {}",
                                requested.unwrap_or_default()
                            ),
                        )
                        .with_terminology("invalid-data", "")
                        .with_diagnostics());
                    }
                    let resolved = if validation {
                        view.version(s, requested)
                    } else {
                        view.unhinted_version(s, requested)
                    };
                    match resolved {
                        Ok(v) => {
                            if !validation
                                && let Some(err) =
                                    view.virtual_not_supported(s, ver(&v), "specialEnumeration")
                            {
                                return Err(err);
                            }
                            if !validation
                                && let Some(requirement) = view.system_check(s)
                                && !view.version_matches(s, requirement, &v)
                            {
                                return Err(TxError::new(400, "exception", format!(
                                    "The version '{v}' is not allowed for system '{s}': required to be '{requirement}' by a version-check parameter"
                                )).with_terminology("version-error", "VALUESET_VERSION_CHECK"));
                            }
                            (v, None)
                        }
                        Err(e) if validation && e.status == 404 => {
                            (declared_version.clone().unwrap_or_default(), Some(e))
                        }
                        // An expansion leaves out an exclude whose code system (version)
                        // is not available: it excludes nothing (tx/workers/expand.js
                        // excludeCodes); an include is refused.
                        Err(e) if !validation && e.status == 404 && key == "exclude" => {
                            continue;
                        }
                        Err(e) if !validation && e.status == 404 => {
                            let error = unknown_expansion_system(&view, s, requested);
                            if is_root && !validation {
                                node.deferred.push((target.len(), error));
                                continue;
                            }
                            return Err(error);
                        }
                        Err(e) => return Err(e),
                    }
                } else {
                    (String::new(), None)
                };
                let mut imports = vec![];
                for reference in list(c, "valueSet") {
                    let uri = reference
                        .as_str()
                        .ok_or_else(|| invalid("ValueSet import must be canonical"))?;
                    // An import that states no version takes it from any version rule
                    // naming the value set; a pinned import is left alone
                    // (tx/workers/worker.js pinValueSet).
                    if !uri.contains('|') && !uri.starts_with('#') {
                        view.version_rule_conflict(uri, None)?;
                    }
                    let rule = (!uri.contains('|') && !uri.starts_with('#'))
                        .then(|| view.unversioned_rule(uri))
                        .flatten();
                    let default_version = rule.map(|(_, version)| version);
                    if let Some((name, version)) = rule {
                        let binding = (name, format!("{uri}|{version}"));
                        if !node.import_version_defaults.contains(&binding) {
                            node.import_version_defaults.push(binding);
                        }
                    }
                    let r = definition_for_import(
                        &view,
                        uri,
                        default_version,
                        container,
                        inline_only_root,
                    )
                    .map_err(|e| {
                        if !validation
                            && e.code == "not-found"
                            && let Some(version) = default_version
                        {
                            return TxError::new(
                                422,
                                "not-found",
                                format!(
                                    "Unable to find included value set '{uri}' version '{version}'"
                                ),
                            )
                            .with_terminology("not-found", "VS_EXP_IMPORT_UNK_PINNED");
                        }
                        if !validation && e.code == "not-found" && !uri.starts_with('#') {
                            // FHIRsmith's checkCanExpandValueSet (tx/workers/expand.js).
                            return match uri.split_once('|') {
                                Some((url, version)) => TxError::new(
                                    422,
                                    "not-found",
                                    format!(
                                        "Unable to find included value set '{url}' version '{version}'"
                                    ),
                                )
                                .with_terminology("not-found", "VS_EXP_IMPORT_UNK_PINNED"),
                                None => TxError::new(
                                    422,
                                    "not-found",
                                    format!("Unable to find included value set '{uri}'"),
                                )
                                .with_terminology("unknown", "VS_EXP_IMPORT_UNK"),
                            };
                        }
                        let expression = format!("ValueSet.compose.{key}[{index}].valueSet");
                        if validation && e.code == "not-found" {
                            return e.with_expression(expression);
                        }
                        if !validation && e.code == "not-found" && uri.starts_with('#') {
                            return e;
                        }
                        TxError::new(
                            e.status,
                            &e.code,
                            format!("{key}[{index}].valueSet {uri}: {}", e.message),
                        )
                    })?;
                    let ident = if uri.starts_with('#') {
                        format!("{}{uri}", canonical(container).unwrap_or_default())
                    } else {
                        canonical(&r).unwrap_or_else(|| uri.to_owned())
                    };
                    if path.contains(&ident) {
                        let message = format!(
                            "Found a circularity pointing to {ident} processing ValueSet with pathway [{}]",
                            path.join(", ")
                        );
                        return Err(TxError::new(400, "processing", message)
                            .with_terminology("vs-invalid", "VALUESET_CIRCULAR_REFERENCE"));
                    }
                    let cachekey = (ident.clone(), layers.clone());
                    // FHIRsmith `excludeValueSet` (expand.js:1138) expands excluded imports in
                    // isolation and does not copy their `used-supplement` parameters into the
                    // outer expansion. Detach `selection_sources` when compiling an exclude import.
                    let is_exclude = key == "exclude";
                    let child = if !is_exclude && let Some(n) = state.memo.get(&cachekey) {
                        Rc::clone(n)
                    } else {
                        path.push(ident);
                        let child_view = if is_exclude {
                            Some(view.without_selection_sources())
                        } else {
                            None
                        };
                        let mut exclude_state = state.fresh_memo();
                        let child_state = if is_exclude {
                            &mut exclude_state
                        } else {
                            &mut *state
                        };
                        let mut n = compile(
                            child_view.as_ref().unwrap_or(&view),
                            &r,
                            if uri.starts_with('#') { container } else { &r },
                            path,
                            &layers,
                            child_state,
                            CompileOptions {
                                is_root: false,
                                ..options
                            },
                        )?;
                        if uri.starts_with('#')
                            && let Some(node) = Rc::get_mut(&mut n)
                        {
                            node.canonical = None;
                        }
                        path.pop();
                        if !is_exclude {
                            state.memo.insert(cachekey, n.clone());
                        }
                        n
                    };
                    imports.push(child);
                }
                if system.is_none() && imports.is_empty() {
                    return Err(invalid(format!(
                        "{key}[{index}] requires system or valueSet"
                    )));
                }
                // `=` carrying the R6 `of` operator extension is `of` in any compose (FHIRsmith
                // ignores the extension and reads `=`; this server's `/VCL` writes `of` that
                // way, so its output expands as its url does). Only the compose of a VCL
                // expression reads a bare `of` op. A property `in` / `not-in` an absolute url
                // is that property's value in the value set the url names, in any compose, as
                // R6 reads an `in` value ("either a comma-separated list of code values, or an
                // absolute uri, which is a canonical reference to a ValueSet", valueset.html
                // "Using Filter Values"); FHIRsmith reads it as a list of codes.
                let from_vcl = field(vs, "url").is_some_and(|url| {
                    crate::vcl::implicit_expression(url).is_some() || url.starts_with("cid:")
                });
                let mut raw_filters = list(c, "filter").to_vec();
                let mut filters = Filters::default();
                for (filter_index, f) in raw_filters.iter_mut().enumerate() {
                    let expression =
                        format!("ValueSet.compose.{key}[{index}].filter[{filter_index}]");
                    let mut unwrapped_of_ext = false;
                    if f["op"].is_null()
                        && let Some((ext_url, op)) =
                            list(&f["_op"], "extension").iter().find_map(|e| {
                                let u = field(e, "url")?;
                                u.ends_with("ValueSet.compose.include.filter.op")
                                    .then(|| typed(e).map(|(_, v)| (u, v.clone())))
                                    .flatten()
                            })
                    {
                        const R5_FILTER_OP_EXT: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.filter.op";
                        if !view.release.is_legacy() && ext_url == R5_FILTER_OP_EXT {
                            // tx/xversion/xv-valueset.js `valueSetToR5` is a no-op on R5/R6, so the
                            // R4/R3 backport extension is not unwrapped and `filter.op` stays
                            // undefined -> 422 FILTER_NOT_UNDERSTOOD.
                            return Err(TxError::unsupported(format!(
                                "The filter \"{} undefined {}\" is not understood or supported",
                                field(f, "property").unwrap_or(""),
                                field(f, "value").unwrap_or("")
                            ))
                            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD"));
                        }
                        if ext_url == crate::vcl::OF_EXTENSION {
                            unwrapped_of_ext = true;
                        }
                        f["op"] = op
                    }
                    let has_sub_filters = match f.get("filter") {
                        None | Some(Value::Null) => false,
                        Some(Value::Array(arr)) => !arr.is_empty(),
                        Some(_) => {
                            return Err(invalid(format!(
                                "Malformed {key}[{index}] filter: nested filter must be an array"
                            ))
                            .with_expression(expression));
                        }
                    };
                    let value_present = f.get("value").is_some_and(|v| !v.is_null());
                    if value_present && !f["value"].is_string() {
                        if has_sub_filters {
                            // R6 vsd-13: value.exists() xor filter.exists()
                            return Err(TxError::new(
                                400,
                                "invalid",
                                format!(
                                    "Filter at {expression} cannot specify both value and nested filter (vsd-13)"
                                ),
                            )
                            .with_terminology("vs-invalid", "VS_FILTER_VALUE_AND_NESTED")
                            .with_expression(expression));
                        }
                        return Err(invalid(format!(
                            "Malformed {key}[{index}] filter: value must be a string"
                        ))
                        .with_expression(expression));
                    }
                    let has_value = field(f, "value").is_some_and(|v| !v.is_empty());
                    if has_sub_filters && value_present {
                        // R6 vsd-13: value.exists() xor filter.exists()
                        return Err(TxError::new(
                            400,
                            "invalid",
                            format!(
                                "Filter at {expression} cannot specify both value and nested filter (vsd-13)"
                            ),
                        )
                        .with_terminology("vs-invalid", "VS_FILTER_VALUE_AND_NESTED")
                        .with_expression(expression));
                    }
                    if !has_sub_filters
                        && !has_value
                        && let (Some(system), Some(property), Some(op)) =
                            (system.as_deref(), field(f, "property"), field(f, "op"))
                    {
                        return Err(TxError::new(400,"invalid",format!(
                            "The system {system} filter with property = {property}, op = {op} has no value"
                        )).with_terminology("vs-invalid","UNABLE_TO_HANDLE_SYSTEM_FILTER_WITH_NO_VALUE").with_expression(expression));
                    }
                    if field(f, "op").is_none()
                        || field(f, "property").is_none()
                        || (!has_sub_filters && field(f, "value").is_none())
                    {
                        return Err(invalid(format!("Malformed {key}[{index}] filter")));
                    }
                    let prop = field(f, "property").unwrap().to_owned();
                    let op = field(f, "op").unwrap().to_owned();
                    let is_of =
                        (from_vcl || op == "=" || op == "property-value-of" || unwrapped_of_ext)
                            && crate::vcl::is_of_filter(f);
                    let of_raw_op = if op == "property-value-of" {
                        op.clone()
                    } else {
                        "of".to_owned()
                    };
                    if has_sub_filters {
                        if !is_of && !matches!(op.as_str(), "in" | "not-in") {
                            return Err(TxError::unsupported(format!(
                                "The filter \"{prop} {op} (nested filter)\" is not understood or supported"
                            ))
                            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
                            .with_expression(expression));
                        }
                        let Some(sys) = system.as_deref() else {
                            return Err(invalid(format!(
                                "{key}[{index}].filter requires a system"
                            )));
                        };
                        let sub_filters = f["filter"].as_array().unwrap();
                        let child = compile_nested_filter_vs(
                            &view,
                            sys,
                            declared_version.as_deref(),
                            sub_filters,
                            container,
                            path,
                            &layers,
                            state,
                            options,
                            &expression,
                        )?;
                        if is_of {
                            filters.push_ext(ExtFilter::new(
                                prop,
                                ExtFilterKind::Of(OfSource::ValueSet(child)),
                                filter_index,
                                of_raw_op,
                                "(nested filter)".to_owned(),
                            ));
                        } else {
                            filters.push_ext(ExtFilter::new(
                                prop,
                                ExtFilterKind::PropIn {
                                    target: child,
                                    negated: op == "not-in",
                                },
                                filter_index,
                                op,
                                "(nested filter)".to_owned(),
                            ));
                        }
                        continue;
                    }
                    let val = field(f, "value").unwrap().to_owned();
                    if is_of {
                        let looks_like_contained_ref = val.starts_with('#')
                            && val.len() > 1
                            && !val.contains(',')
                            && !val.chars().any(char::is_whitespace);
                        let source = if val == "*" {
                            OfSource::All
                        } else if (looks_like_vs_uri(&val, container) || looks_like_contained_ref)
                            && (crate::vcl::implicit_expression(&val).is_some()
                                || definition(&view, &val, None, container).is_ok()
                                || !system.as_deref().is_some_and(|s| {
                                    view.probe_codes(s, ver(&version), std::slice::from_ref(&val))
                                        .ok()
                                        .is_some_and(|m| m.contains_key(&val))
                                }))
                        {
                            let child = compile_nested_vs(
                                &view,
                                &val,
                                container,
                                path,
                                &layers,
                                state,
                                options,
                                &expression,
                                validation,
                            )?;
                            OfSource::ValueSet(child)
                        } else if val.contains(',')
                            && !system.as_deref().is_some_and(|s| {
                                view.probe_codes(s, ver(&version), std::slice::from_ref(&val))
                                    .ok()
                                    .is_some_and(|m| m.contains_key(&val))
                            })
                        {
                            OfSource::Codes(
                                val.split(',')
                                    .map(str::trim)
                                    .filter(|c| !c.is_empty())
                                    .map(str::to_owned)
                                    .collect(),
                            )
                        } else {
                            OfSource::Codes(vec![val.clone()])
                        };
                        filters.push_ext(ExtFilter::new(
                            prop,
                            ExtFilterKind::Of(source),
                            filter_index,
                            of_raw_op,
                            val,
                        ));
                    } else if is_prop_in_vs_filter(
                        &view,
                        system.as_deref(),
                        ver(&version),
                        f,
                        container,
                        from_vcl,
                    ) {
                        let child = compile_nested_vs(
                            &view,
                            &val,
                            container,
                            path,
                            &layers,
                            state,
                            options,
                            &expression,
                            validation,
                        )?;
                        filters.push_ext(ExtFilter::new(
                            prop,
                            ExtFilterKind::PropIn {
                                target: child,
                                negated: op == "not-in",
                            },
                            filter_index,
                            op,
                            val,
                        ));
                    } else {
                        if let Some(sys) = system.as_deref()
                            && unresolved.is_none()
                            && view.snomed_grammar(sys)
                            && view.uses_native_edition(sys, &version)
                        {
                            snomed_operand(&view, sys, ver(&version), f)?;
                        }
                        filters.push_fhir(filter_index, f.clone());
                    }
                }
                // A projected provider can lack a predicate understood by the
                // source edition. Carry that uncertainty on its own clause.
                let mut unresolved = unresolved;
                if validation && unresolved.is_none()
                    && let Some(sys) = &system
                    && let Some(provider) = view.point(sys, ver(&version))
                {
                    for (_, f) in ordinary(&filters) {
                        if let Err(e) = provider.matches(sys, ver(&version), None, std::slice::from_ref(f)) {
                            if e.code != "not-supported" { return Err(e); }
                            unresolved = Some(e);
                            break;
                        }
                    }
                }
                // A validation refuses a value set with a filter the code system does not
                // understand before it looks at any code (validate.js `prepareConceptSet`:
                // FILTER_NOT_UNDERSTOOD at the filter, for every include and exclude whose
                // code system is found). `concept is-a` and `descendent-of` are left to the
                // evaluation, as FHIRsmith leaves them, and so is a filter on `concept` or
                // `code` naming a code the code system does not have (filterNamesUnknownCode).
                if validation
                    && let Some(sys) = &system
                    && unresolved.is_none()
                {
                    // (in compose order, each at its position in the compose)
                    for filter in filters.iter() {
                        let (filter_index, e) = match filter {
                            Filter::Fhir(_, f)
                                if field(f, "property") == Some("concept")
                                    && matches!(field(f, "op"), Some("is-a" | "descendent-of")) =>
                            {
                                continue;
                            }
                            Filter::Fhir(filter_index, f) => (
                                filter_index,
                                view.filter_not_understood(sys, ver(&version), f)?
                                    .filter(|_| {
                                        !(matches!(field(f, "property"), Some("concept" | "code"))
                                            && names_unknown_code(&view, sys, ver(&version), f))
                                    }),
                            ),
                            Filter::Ext(ef) => (
                                ef.filter_index,
                                view.ext_filter_not_understood(
                                    sys,
                                    ver(&version),
                                    &ef.property,
                                    &ef.raw_op,
                                    &ef.raw_value,
                                    matches!(ef.kind, ExtFilterKind::Of(_)),
                                ),
                            ),
                        };
                        if let Some(e) = e {
                            return Err(e.with_expression(format!(
                                "ValueSet.compose.{key}[{index}].filter[{filter_index}]"
                            )));
                        }
                    }
                }
                // Set when a list filter names a concept the edition does not have: the
                // clause then selects nothing, not even the operands that are known.
                let mut selects_nothing = false;
                let mut filter_codes_checked = false;
                if !validation
                    && let Some(sys) = &system
                    && unresolved.is_none()
                    && let Some(policy) = view.unknown_code(sys, ver(&version))
                {
                    selects_nothing = unknown_filter_codes(
                        &view,
                        UnknownFilterScope {
                            key,
                            index,
                            clause: c,
                            system: sys,
                            version: &version,
                            filters: &filters,
                            policy,
                        },
                        &mut node.unknown_codes,
                    )?;
                } else if let Some(sys) = &system
                    && validation
                    && unresolved.is_none()
                    && view.can_decide_code_absence(sys, ver(&version))
                {
                    let bound = if version.is_empty() {
                        sys.clone()
                    } else {
                        format!("{sys}|{version}")
                    };
                    // A validation says why the value set is not valid (see `invalid_definition`):
                    // the listed codes first, then the filters.
                    let url = node
                        .canonical
                        .clone()
                        .unwrap_or_else(|| "(unidentified)".into());
                    filter_codes_checked = true;
                    let mut filter_reasons: Vec<InvalidReason> = vec![];
                    let diagnosis = |reason: String| {
                        InvalidReason::Message(format!(
                            "The value set '{url}' is not valid: {reason}"
                        ))
                    };
                    for (filter_index, f) in ordinary(&filters) {
                        if view.snomed_grammar(sys)
                            && view.uses_native_edition(sys, &version)
                            && f["property"] == "constraint"
                            && f["op"] == "="
                        {
                            // Both classic cs-snomed.js (doesFilter returns op === '=') and
                            // sqlite-v2/snomed.js accept `constraint =` in doesFilter and report
                            // syntax / unknown-concept / unsupported ECL errors as 400 INVALID_ECL
                            // / UNSUPPORTED_ECL.
                            let path =
                                format!("ValueSet.compose.{key}[{index}].filter[{filter_index}]");
                            let value = field(f, "value").unwrap_or("");
                            view.check_ecl(ver(&version), value, path)?;
                        }
                        let codes = filter_concept_codes(&view, sys, ver(&version), f)?;
                        if !codes.is_empty() {
                            let found = view.probe_codes(sys, ver(&version), &codes)?;
                            if codes.iter().any(|code| !found.contains_key(code)) {
                                let value = field(f, "value").unwrap_or("");
                                filter_reasons.push(diagnosis(format!(
                                    "The value set {key} filter '{} {} {value}' refers to a code that is not in the code system '{bound}'",
                                    f["property"].as_str().unwrap(), f["op"].as_str().unwrap()
                                )));
                                selects_nothing = true;
                            }
                        }
                    }
                    // A value set's list in a native edition: the codes the edition lacks
                    // are found when a validation reports them, once, and kept
                    // (`View::listed_ordinals`: by the resource, or by the list's codes for
                    // an inline value set)
                    if !list(c, "concept").is_empty() {
                        node.invalid_definition.push(InvalidReason::Listed {
                            definition: vs.clone(),
                            key,
                            index,
                            system: sys.clone(),
                            resolved: view.version(sys, ver(&version))?,
                            version: version.clone(),
                            url,
                            bound,
                        });
                    }
                    // (each filter's message once: `Node::invalid_messages`)
                    node.invalid_definition.extend(filter_reasons);
                }
                // An include that lists codes and has filters (which invariant vsd-3
                // forbids) selects the listed codes and the codes the filters select, each
                // limited by the include's imports: two clauses, the listed codes first.
                // FHIRsmith reads it this way in all three places: tx/workers/expand.js
                // includeCodes and excludeCodes, tx/workers/validate.js checkConceptSet.
                // A filter on an unknown code then drops only the filter half.
                // a list of no codes, with no filter, selects nothing: FHIRsmith reads the
                // list, not whether it is empty (expand.js includeCodes, validate.js
                // checkConceptSet)
                if c["concept"].as_array().is_some_and(Vec::is_empty) && filters.is_empty() {
                    selects_nothing = true;
                }
                let listed = !list(c, "concept").is_empty();
                // compatibility.wholeSystemIncludeEmpty: a whole include selects nothing (UNII,
                // cs-unii.js `iterator`); `refuse` is checked in expand.rs after
                // TEXT_SEARCH_NOT_SUPPORTED.
                if !validation
                    && key == "include"
                    && !listed
                    && filters.is_empty()
                    && let Some(sys) = &system
                    && unresolved.is_none()
                    && view.uses_native_edition(sys, &version)
                {
                    selects_nothing |= view
                        .edition_config(sys, &version)
                        .is_some_and(|c| c.reading.compatibility.whole_system_include_empty);
                }
                let clause = |filters: Filters, unlisted: bool, imports: Vec<Rc<Node>>| Clause {
                    id: state.ids.clause(),
                    system: system.clone(),
                    version: version.clone(),
                    declared_version: declared_version.clone(),
                    applied_version_rule: applied_version_rule.clone(),
                    unresolved: unresolved.clone(),
                    filter_codes_checked,
                    filters,
                    concepts: ConceptList::new(vs, key, index, unlisted),
                    imports,
                };
                if !from_vcl && listed && !filters.is_empty() {
                    target.push(clause(Filters::default(), false, imports.clone()));
                    if !selects_nothing {
                        target.push(clause(filters, true, imports));
                    }
                } else if !selects_nothing {
                    target.push(clause(filters, false, imports));
                } else {
                    // FHIRsmith reports the code system (and the include's value sets) as
                    // used before it looks at the filters (tx/workers/expand.js includeCodes,
                    // excludeCodes), so the dropped clause is kept for that report.
                    node.dropped
                        .push((key, target.len(), clause(filters, false, imports)));
                }
            }
        }
    }
    let embedded_versions_match = list(compose, "extension").iter().find_map(|ext| {
        if !field(ext, "url").is_some_and(|url| url.ends_with("/valueset-expansion-parameter")) {
            return None;
        }
        let parts = list(ext, "extension");
        let name = parts
            .iter()
            .find(|part| part["url"] == "name")
            .and_then(typed)?
            .1
            .as_str()?;
        if name != "versionsMatch" {
            return None;
        }
        let value = parts
            .iter()
            .find(|part| part["url"] == "value")
            .and_then(typed)?
            .1;
        value.as_bool().or_else(|| value.as_str()?.parse().ok())
    });
    node.versions_match_asked = versions_match.or(embedded_versions_match).is_some();
    node.versions_match = versions_match
        .or(embedded_versions_match)
        .unwrap_or_else(|| {
            let Some(system) = node
                .includes
                .first()
                .and_then(|clause| clause.system.as_deref())
            else {
                return false;
            };
            !node.excludes.is_empty()
                && node.includes.iter().chain(&node.excludes).all(|clause| {
                    clause.system.as_deref() == Some(system) && clause.declared_version.is_some()
                })
                && node.includes.iter().all(|include| {
                    node.excludes
                        .iter()
                        .all(|exclude| exclude.version != include.version)
                })
        });
    if validation && !is_root && !required.is_empty() {
        let mut systems = vec![];
        node.editions(&mut systems, true);
        systems.retain(|(sys, version)| node.view.version(sys, ver(version)).is_ok());
        node.view.check_supplements_for(&systems, &required)?;
    }
    Ok(Rc::new(node))
}
const MAX_STORED_CONTAINS_DEPTH: usize = 128;

fn flatten(
    definition: &Rc<Definition>,
    parent: &Value,
    parent_system: &str,
    parent_version: &str,
    declarations: &Rc<HashMap<String, Value>>,
    depth: usize,
    out: &mut Vec<Member>,
) -> Tx<()> {
    if depth > MAX_STORED_CONTAINS_DEPTH {
        return Err(invalid("Stored expansion exceeds maximum nesting depth"));
    }
    for (index, c) in list(parent, "contains").iter().enumerate() {
        let system = field(c, "system").unwrap_or(parent_system);
        let version = field(c, "version").unwrap_or(if system == parent_system {
            parent_version
        } else {
            ""
        });
        if let Some(code) = field(c, "code") {
            if system.is_empty() {
                return Err(invalid("Stored expansion code has no system"));
            }
            // This is the source array index, distinct from the flattened occurrence
            // used to restore hierarchy (groups may have no code of their own).
            let annotation = if depth == 0 && c.get("contains").is_none() {
                Annotation::Stored(Rc::clone(definition), index)
            } else {
                let row: Value = c
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(k, _)| k.as_str() != "contains")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                row.into()
            };
            let stored_index = Some(out.len());
            out.push(Member {
                key: Key {
                    system: system.into(),
                    version: version.into(),
                    code: code.into(),
                },
                annotation: Some(annotation),
                stored_declarations: Some(declarations.clone()),
                source: None,
                with_version: false,
                stored_index,
            });
        }
        flatten(definition, c, system, version, declarations, depth + 1, out)?;
    }
    Ok(())
}

pub(super) fn ver(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

#[test]
fn stored_annotations_survive_selection_without_copying_flat_rows() {
    let definition = Rc::new(Definition::owned(serde_json::json!({
        "expansion": {"contains": [
            {"system":"urn:s", "code":"parent", "contains":[
                {"code":"child", "display":"Child"},
                {"code":"other", "display":"Other"}
            ]},
            {"system":"urn:s", "code":"last", "display":"Last", "_display":{"id":"metadata"}}
        ]}
    })));
    let mut rows = vec![];
    flatten(
        &definition,
        &definition["expansion"],
        "",
        "",
        &Rc::default(),
        0,
        &mut rows,
    )
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert!(
        rows[0]
            .annotation
            .as_deref()
            .unwrap()
            .get("contains")
            .is_none()
    );
    assert_eq!(rows[1].annotation.as_deref().unwrap()["display"], "Child");
    let last = rows[3].clone();
    drop(rows);
    assert_eq!(last.stored_index, Some(3));
    assert!(std::ptr::eq(
        last.annotation.as_deref().unwrap(),
        &definition["expansion"]["contains"][1],
    ));
}
