//! The FHIR reading a file of the `fhir-reading` revision states in its meta keys
//! (docs/format-round4-spec.md sections 4 and 6): how concepts' status values read, the
//! orders, the text search, version matching, implicit value sets and maps, the grammar, and
//! the `compatibility` members that copy an upstream provider's answers.
//!
//! Every key is parsed whole: a member this server does not know, or a value it does not
//! implement, refuses the file (a reader obeys every key it accepts). Nothing here depends on
//! the file's system: the reader takes every per-system fact from these keys and the catalog.
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub type Result<T> = std::result::Result<T, String>;

/// The feature that marks a file of this revision (meta `requires`).
pub const FHIR_READING: &str = "fhir-reading";

/// The meta keys of this revision (section 4).
pub const KEYS: &[&str] = &[
    "conceptStatus",
    "expansionLimits",
    "order",
    "search",
    "version",
    "implicitValueSets",
    "implicitMaps",
    "grammar",
    "compatibility",
    "codeLink",
];

/// Keys of earlier revisions a file of this one must not have (besides `behaviour.*`): a
/// writer bug, refused.
pub const REMOVED_KEYS: &[&str] = &[
    "linkOrder",
    "searchTieBreak",
    "propertyUris",
    "ix.ix_word.names",
];

/// What a `conceptStatus` value means (4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Meaning {
    Inactive,
    Deprecated,
    NotSelectable,
    Unlisted,
}

/// One `conceptStatus` entry: the meanings of the values of a literal property.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusEntry {
    pub property: String,
    pub values: BTreeMap<String, Vec<Meaning>>,
}

fn status_list(v: &Value) -> Result<Vec<StatusEntry>> {
    let list: Vec<StatusEntry> = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    for (i, e) in list.iter().enumerate() {
        if list[..i].iter().any(|o| o.property == e.property) {
            return Err(format!("two entries for {}", e.property));
        }
        for (value, meanings) in &e.values {
            if meanings.is_empty()
                || meanings
                    .iter()
                    .enumerate()
                    .any(|(j, m)| meanings[..j].contains(m))
            {
                return Err(format!(
                    "{} {value}: not a non-empty list of distinct meanings",
                    e.property
                ));
            }
        }
    }
    Ok(list)
}

/// `expansionLimits.wholeSystem` (4.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WholeSystem {
    #[default]
    List,
    Refuse,
}

/// meta `expansionLimits` (4.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExpansionLimits {
    /// at most this many codes of the system are listed or walked by one expansion
    #[serde(default)]
    pub max_codes: Option<usize>,
    #[serde(default)]
    pub whole_system: WholeSystem,
}

/// A word of an order of concepts (`order.expansion`, `order.searchTies`; 4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConceptWord {
    Id,
    Stored,
    Code,
    CodeNumber,
    Display,
}

/// A word of `order.links` (4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkWord {
    PropertyId,
    Property,
    Group,
    Stored,
    Code,
    CodeNumber,
}

/// A word of `order.literals` (4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiteralWord {
    PropertyId,
    Property,
    Group,
    Stored,
    Value,
}

/// meta `order` (4.3): each member a list of words, compared left to right; the reader
/// appends the member's final tie.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Order {
    #[serde(default = "Order::default_expansion")]
    pub expansion: Vec<ConceptWord>,
    #[serde(default = "Order::default_search_ties")]
    pub search_ties: Vec<ConceptWord>,
    #[serde(default = "Order::default_links")]
    pub links: Vec<LinkWord>,
    #[serde(default = "Order::default_literals")]
    pub literals: Vec<LiteralWord>,
}
impl Default for Order {
    fn default() -> Self {
        Self {
            expansion: Self::default_expansion(),
            search_ties: Self::default_search_ties(),
            links: Self::default_links(),
            literals: Self::default_literals(),
        }
    }
}
impl Order {
    fn default_expansion() -> Vec<ConceptWord> {
        vec![ConceptWord::Id]
    }
    fn default_search_ties() -> Vec<ConceptWord> {
        vec![ConceptWord::Id]
    }
    fn default_links() -> Vec<LinkWord> {
        vec![LinkWord::PropertyId, LinkWord::Group, LinkWord::Code]
    }
    fn default_literals() -> Vec<LiteralWord> {
        vec![
            LiteralWord::PropertyId,
            LiteralWord::Group,
            LiteralWord::Value,
        ]
    }
    fn check(&self) -> Result<()> {
        if let Some(w) = self
            .expansion
            .iter()
            .find(|w| matches!(w, ConceptWord::CodeNumber | ConceptWord::Display))
        {
            return Err(format!("expansion: {w:?} is not an expansion order word"));
        }
        Ok(())
    }
    /// Whether an order of concepts reads the stored order (`ix_order` rank and ids).
    pub fn uses_stored(&self) -> bool {
        self.expansion.contains(&ConceptWord::Stored)
            || self.search_ties.contains(&ConceptWord::Stored)
    }
}

/// The names a text search reads (`search.names`; 4.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchNames {
    /// each concept's non-empty `concept.display`, under this language tag
    #[serde(default)]
    pub display: Option<String>,
    /// the served system's items
    #[serde(default)]
    pub items: Option<SearchItems>,
}
/// The items a text search reads as names (`search.names.items`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SearchItems {
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub designations: bool,
    #[serde(default)]
    pub include_uses: Option<Vec<Option<String>>>,
    #[serde(default)]
    pub exclude_uses: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
}
impl SearchNames {
    /// The selection as the word index states it (`file_facts::WordNames`), with the counts
    /// row when the search has a shortlist.
    pub fn word_names(&self, counts: bool) -> super::file_facts::WordNames {
        super::file_facts::WordNames {
            display: self.display.clone(),
            items: self.items.as_ref().map(|i| super::file_facts::ItemNames {
                active: i.active,
                designations: i.designations,
                exclude_uses: i.exclude_uses.clone(),
                include_uses: i.include_uses.clone(),
                language: i.language.clone(),
            }),
            counts,
        }
    }
}

/// `search.candidates.hasLiteral`: only concepts with a literal of `property` whose value is
/// not one of `except`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HasLiteral {
    pub property: String,
    #[serde(default)]
    pub except: Vec<String>,
}
/// `search.candidates` (4.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Candidates {
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub has_literal: Option<HasLiteral>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeMatch {
    #[default]
    TextPrefix,
    NumberPrefix,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeHits {
    #[default]
    Merged,
    First,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NameScore {
    #[default]
    DistinctWords,
    AsWritten,
}
fn yes() -> bool {
    true
}
/// meta `search` (4.4): the parameters of the one text search (`text-match/1` scoring).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Search {
    #[serde(default)]
    pub names: SearchNames,
    #[serde(default)]
    pub candidates: Candidates,
    #[serde(default)]
    pub code_match: CodeMatch,
    #[serde(default)]
    pub code_hits: CodeHits,
    #[serde(default)]
    pub name_score: NameScore,
    #[serde(default)]
    pub shortlist: Option<usize>,
    #[serde(default = "yes")]
    pub supplements_choose_language: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VersionMatch {
    #[default]
    Exact,
    Prefix,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Describe {
    ReleaseDate,
}
/// meta `version` (4.5).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionRule {
    #[serde(default, rename = "match")]
    pub match_: VersionMatch,
    #[serde(default)]
    pub partial: Option<String>,
    #[serde(default)]
    pub describe: Option<Describe>,
}

/// One `implicitValueSets` template (4.6).
#[derive(Clone, Debug, PartialEq)]
pub enum ValueSetTemplate {
    /// the grammar answers `?fhir_vs` URLs on the system or an edition URI
    Grammar,
    Url(Box<UrlTemplate>),
}
/// A URL template: `url` with `{v}` for the rest of the requested URL.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UrlTemplate {
    pub url: String,
    /// a regular expression (search) `{v}` must match
    #[serde(default, rename = "v", with = "regex_text")]
    pub v: Option<regex::Regex>,
    #[serde(default)]
    pub must_be_code: bool,
    /// the compose include (system and version are the file's), `{v}` substituted
    #[serde(default)]
    pub include: Option<Value>,
    /// instead of `include`: one filter whose selected concepts, in order, are listed
    #[serde(default)]
    pub enumerate: Option<TemplateFilter>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}
impl PartialEq for UrlTemplate {
    fn eq(&self, o: &Self) -> bool {
        self.url == o.url
            && self.v.as_ref().map(regex::Regex::as_str) == o.v.as_ref().map(regex::Regex::as_str)
            && self.must_be_code == o.must_be_code
            && self.include == o.include
            && self.enumerate == o.enumerate
            && (&self.name, &self.title, &self.description) == (&o.name, &o.title, &o.description)
    }
}
impl PartialEq for TemplateFilter {
    fn eq(&self, o: &Self) -> bool {
        self.property == o.property && self.op == o.op && self.value == o.value
    }
}
/// `enumerate`: one filter.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateFilter {
    pub property: String,
    pub op: String,
    pub value: String,
}
mod regex_text {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<regex::Regex>, D::Error> {
        let s: Option<String> = Option::deserialize(d)?;
        s.map(|s| regex::Regex::new(&s).map_err(serde::de::Error::custom))
            .transpose()
    }
}
impl UrlTemplate {
    /// The rest of `url` this template answers (`{v}`), when it does: the URL matches, `v`
    /// matches the rest. (`mustBeCode` is the caller's: it needs the file.)
    pub fn matches<'a>(&self, url: &'a str) -> Option<&'a str> {
        let rest = match self.url.split_once("{v}") {
            None => (url == self.url).then_some("")?,
            Some((head, tail)) => url.strip_prefix(head)?.strip_suffix(tail)?,
        };
        self.v
            .as_ref()
            .is_none_or(|re| re.is_match(rest))
            .then_some(rest)
    }
}
fn value_set_templates(v: &Value) -> Result<Vec<ValueSetTemplate>> {
    let list = v.as_array().ok_or("not a list")?;
    list.iter()
        .map(|t| {
            if let Some(g) = t.get("grammar") {
                if g != "fhir_vs" || t.as_object().is_some_and(|o| o.len() != 1) {
                    return Err(format!(
                        "{t}: a grammar template is {{\"grammar\":\"fhir_vs\"}}"
                    ));
                }
                return Ok(ValueSetTemplate::Grammar);
            }
            let u: UrlTemplate =
                serde_json::from_value(t.clone()).map_err(|e| format!("{t}: {e}"))?;
            if u.include.is_some() == u.enumerate.is_some() {
                return Err(format!("{t}: exactly one of include and enumerate"));
            }
            if u.include.as_ref().is_some_and(|i| !i.is_object()) {
                return Err(format!("{t}: include is not an object"));
            }
            Ok(ValueSetTemplate::Url(Box::new(u)))
        })
        .collect()
}

/// An `implicitMaps.associations` entry (4.7).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Association {
    pub relation: String,
    pub equivalence: String,
    pub relationship: String,
}
/// An `implicitMaps.within` or `implicitMaps.through` entry (`{key, property}`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyMap {
    pub key: String,
    pub property: String,
}
/// meta `implicitMaps` (4.7).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ImplicitMaps {
    #[serde(default)]
    pub base: Option<String>,
    /// system, key
    #[serde(default)]
    pub maps: Vec<(String, String)>,
    #[serde(default)]
    pub used: Option<String>,
    /// the maps translate this system's concepts only, never codes of the other system into
    /// this one
    #[serde(default)]
    pub forward_only: bool,
    #[serde(default)]
    pub associations: Vec<Association>,
    /// Maps from this system to itself over the mapping rows of one property (e.g. OMOP
    /// `maps-to`, `maps-to-value`).
    #[serde(default)]
    pub within: Vec<PropertyMap>,
    /// Cross-system maps between any two systems of `maps`, bridged through this system's
    /// concepts and the mapping rows of `property` (`{base}{from}-{key}-{to}`).
    #[serde(default)]
    pub through: Option<PropertyMap>,
}

/// meta `grammar` (4.8): the named procedures this server implements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grammar {
    Snomed,
    Icd11,
    Cpt,
}

/// `compatibility.displayDesignation` (5.2.1 step 3).
/// Retired in FHIRsmith PR #520 (`0ffbf659`): files without this member use `Universal`
/// (non-SNOMED systems always prepend the non-empty display as `preferredForLanguage` and
/// deduplicate active stored items with the same text, language, and `preferredForLanguage`;
/// SNOMED lists its own descriptions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayDesignation {
    #[default]
    #[serde(skip_deserializing)]
    Universal,
    None,
    Once,
    Always,
}
/// `compatibility.designationUse`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesignationUse {
    #[default]
    Source,
    None,
}
/// A `compatibility.lookupRankWhenConceptHas` entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RankWhen {
    pub property: String,
    pub rank: i64,
    pub when: String,
}
/// What fills a place of a message a file names (`compatibility.*MessageId` `params`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageParam {
    /// the code asked about
    Code,
    /// the code system's URI
    System,
    /// the file's version
    Version,
}
/// A message a file names (`compatibility.*MessageId`): a message id of the server's
/// translations (translations/Messages.properties), `params` filling `{0}`, `{1}`, ... in order.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageRef {
    pub id: String,
    #[serde(default)]
    pub params: Vec<MessageParam>,
}
impl MessageRef {
    /// The message in the request's HTTP languages (an Accept-Language value), its places
    /// filled from `code`, `system` and `version`.
    pub fn render(
        &self,
        http_languages: Option<&str>,
        code: &str,
        system: &str,
        version: &str,
    ) -> String {
        let params: Vec<&str> = self
            .params
            .iter()
            .map(|p| match p {
                MessageParam::Code => code,
                MessageParam::System => system,
                MessageParam::Version => version,
            })
            .collect();
        crate::engine::translate_message(http_languages, &self.id, &params)
            // (the reader refused a file naming a message the translations do not have)
            .unwrap_or_else(|| self.id.clone())
    }
}
/// The compatibility members of files written before messages were named by id: they carried
/// the message's text. A file with one is refused (re-import it, or `tx-import upgrade` it).
pub const REMOVED_COMPATIBILITY: [&str; 4] = [
    "unknownCodeMessage",
    "filterUnknownCodeMessage",
    "filterRejectMessage",
    "wholeSystemRefusalMessage",
];
/// The compatibility members that name a message.
pub const MESSAGE_MEMBERS: [&str; 3] = [
    "unknownCodeMessageId",
    "filterUnknownCodeMessageId",
    "filterRejectMessageId",
];
/// The messages this server's importers (tx-import) name in the files they write: UNII's
/// unknown code, LOINC's and OMOP's filter reasons. Named here so that the message table
/// (`engine/data/fhirsmith-messages.json`, the ids named in `src/`) keeps them.
pub const UNII_CODE_NOT_FOUND: &str = "UNII_CODE_NOT_FOUND";
pub const FILTER_CODE_NOT_VALID: &str = "FILTER_CODE_NOT_VALID";
pub const FILTER_CODE_NOT_IN_VALUE_SET: &str = "FILTER_CODE_NOT_IN_VALUE_SET";
/// Whether `id` is written as a message id may be (`[A-Za-z][A-Za-z0-9_.]*`).
pub fn is_message_id(id: &str) -> bool {
    let mut b = id.bytes();
    b.next().is_some_and(|c| c.is_ascii_alphabetic())
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
}
/// meta `compatibility` (section 6): upstream providers' answers, each member one habit.
/// An unknown member refuses the file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Compatibility {
    #[serde(default, deserialize_with = "status_entries")]
    pub status_readings_ignored: Vec<StatusEntry>,
    #[serde(default)]
    pub generalizes_leaves_out_focus: bool,
    #[serde(default)]
    pub whole_system_include_active_only: bool,
    #[serde(default = "yes")]
    pub is_a_lists_focus_first: bool,
    #[serde(default)]
    pub whole_system_include_empty: bool,
    #[serde(default)]
    pub lookup_omits_text_definitions: bool,
    #[serde(default)]
    pub display_designation: DisplayDesignation,
    #[serde(default)]
    pub designation_use: DesignationUse,
    #[serde(default)]
    pub typed_designations_in_lookup: bool,
    #[serde(default)]
    pub lookup_lists_copyright: bool,
    #[serde(default)]
    pub lookup_name_is_title: bool,
    #[serde(default = "yes")]
    pub expansion_declares_properties: bool,
    #[serde(default)]
    pub expansion_keeps_repeated_designations: bool,
    /// expansion rows are never nested under their parent, whatever the request
    #[serde(default)]
    pub expansion_never_nests: bool,
    /// the reason for a code the system does not have
    #[serde(default)]
    pub unknown_code_message_id: Option<MessageRef>,
    /// the reason for a code a value-set filter check cannot locate
    #[serde(default)]
    pub filter_unknown_code_message_id: Option<MessageRef>,
    /// the reason for a located code a filter does not select
    #[serde(default)]
    pub filter_reject_message_id: Option<MessageRef>,
    #[serde(default)]
    pub missing_value_filters_as: BTreeMap<String, String>,
    #[serde(default)]
    pub lookup_rank_when_concept_has: Vec<RankWhen>,
    /// a translation by `implicitMaps` gives the target the display of the concept translated
    #[serde(default)]
    pub translation_display_is_source_display: bool,
}
impl Default for Compatibility {
    fn default() -> Self {
        serde_json::from_value(serde_json::json!({})).expect("the defaults")
    }
}
fn status_entries<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<StatusEntry>, D::Error> {
    let v = Value::deserialize(d)?;
    status_list(&v).map_err(serde::de::Error::custom)
}

/// The FHIR reading of a file (its meta keys of section 4).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub concept_status: Vec<StatusEntry>,
    pub expansion_limits: ExpansionLimits,
    pub order: Order,
    /// None: the system has no text search
    pub search: Option<Search>,
    pub version: VersionRule,
    pub implicit_value_sets: Vec<ValueSetTemplate>,
    pub implicit_maps: ImplicitMaps,
    pub grammar: Option<Grammar>,
    pub compatibility: Compatibility,
    /// URL template for a concept's web page (`{code}` placeholder; PR #489 meta `codeLink`).
    pub code_link: Option<String>,
}

impl Reading {
    /// Read and check the keys of this revision from `meta` (every row but `provenance.*`).
    /// A key of an earlier revision refuses the file, as does a malformed value.
    pub fn read(meta: &HashMap<String, String>) -> Result<Self> {
        if let Some(k) = meta
            .keys()
            .find(|k| k.starts_with("behaviour.") || REMOVED_KEYS.contains(&k.as_str()))
        {
            return Err(format!(
                "meta {k}: a key of an earlier revision in a fhir-reading file (a writer bug)"
            ));
        }
        let json = |key: &str| -> Result<Option<Value>> {
            meta.get(key)
                .map(|raw| {
                    serde_json::from_str::<Value>(raw)
                        .map_err(|_| format!("meta {key} is not JSON: {raw}"))
                })
                .transpose()
        };
        fn parse<T: serde::de::DeserializeOwned>(key: &str, v: &Value) -> Result<T> {
            serde_json::from_value(v.clone()).map_err(|e| format!("meta {key} = {v}: {e}"))
        }
        let mut r = Reading::default();
        if let Some(v) = json("conceptStatus")? {
            r.concept_status =
                status_list(&v).map_err(|e| format!("meta conceptStatus = {v}: {e}"))?;
        }
        if let Some(v) = json("expansionLimits")? {
            r.expansion_limits = parse("expansionLimits", &v)?;
            if r.expansion_limits.max_codes == Some(0) {
                return Err(format!(
                    "meta expansionLimits = {v}: maxCodes must be at least 1"
                ));
            }
        }
        if let Some(v) = json("order")? {
            r.order = parse("order", &v)?;
            r.order
                .check()
                .map_err(|e| format!("meta order = {v}: {e}"))?;
        }
        if let Some(v) = json("search")? {
            let s: Search = parse("search", &v)?;
            if s.shortlist == Some(0) {
                return Err(format!("meta search = {v}: shortlist must be at least 1"));
            }
            r.search = Some(s);
        }
        if let Some(v) = json("version")? {
            r.version = parse("version", &v)?;
            if r.version.partial.as_deref() == Some("") {
                return Err(format!("meta version = {v}: an empty partial separator"));
            }
        }
        if let Some(v) = json("implicitValueSets")? {
            r.implicit_value_sets =
                value_set_templates(&v).map_err(|e| format!("meta implicitValueSets: {e}"))?;
        }
        if let Some(v) = json("implicitMaps")? {
            r.implicit_maps = parse("implicitMaps", &v)?;
            let m = &r.implicit_maps;
            if (!m.maps.is_empty() || !m.within.is_empty() || m.through.is_some())
                && m.base.is_none()
            {
                return Err(format!("meta implicitMaps = {v}: maps without a base"));
            }
        }
        if let Some(v) = json("grammar")? {
            r.grammar = Some(parse("grammar", &v).map_err(|_| {
                format!(
                    "meta grammar = {v}: a grammar this server does not implement (it implements snomed, icd11, cpt)"
                )
            })?);
        }
        if let Some(v) = json("compatibility")? {
            if !v.is_object() {
                return Err(format!("meta compatibility = {v}: not a JSON object"));
            }
            // a message's text where this revision names its id: written before it
            if let Some(m) = REMOVED_COMPATIBILITY.iter().find(|m| v.get(**m).is_some()) {
                return Err(format!(
                    "meta compatibility.{m}: a terminology file written before messages were named by id \
                     (the message's text, not its id); re-import it with the importers (tx-import), or upgrade it \
                     (tx-import upgrade)"
                ));
            }
            r.compatibility = parse("compatibility", &v)?;
            let c = &r.compatibility;
            for (name, m) in [
                ("unknownCodeMessageId", &c.unknown_code_message_id),
                (
                    "filterUnknownCodeMessageId",
                    &c.filter_unknown_code_message_id,
                ),
                ("filterRejectMessageId", &c.filter_reject_message_id),
            ] {
                let Some(m) = m else { continue };
                if !is_message_id(&m.id) {
                    return Err(format!(
                        "meta compatibility.{name} = {:?}: not a message id",
                        m.id
                    ));
                }
                // a message the file names is one of this server's translations
                if !crate::engine::message_known(&m.id) {
                    return Err(format!(
                        "meta compatibility.{name} names the message {}, which this server's translations do not have",
                        m.id
                    ));
                }
            }
        }
        if let Some(v) = json("codeLink")? {
            let link: String = parse("codeLink", &v)?;
            if !link.contains("{code}") {
                return Err(format!("meta codeLink = {v}: without {{code}}"));
            }
            r.code_link = Some(link);
        }
        if r.implicit_value_sets.contains(&ValueSetTemplate::Grammar) && r.grammar.is_none() {
            return Err("meta implicitValueSets: a grammar template without meta grammar".into());
        }
        Ok(r)
    }

    /// The meanings of `value` of the literal property `property` after
    /// `compatibility.statusReadingsIgnored` (5.1).
    pub fn meanings<'a>(
        &'a self,
        property: &'a str,
        value: &'a str,
    ) -> impl Iterator<Item = Meaning> + 'a {
        let ignored = self
            .compatibility
            .status_readings_ignored
            .iter()
            .find(|e| e.property == property)
            .and_then(|e| e.values.get(value));
        self.concept_status
            .iter()
            .filter(move |e| e.property == property)
            .filter_map(move |e| e.values.get(value))
            .flatten()
            .copied()
            .filter(move |m| ignored.is_none_or(|i| !i.contains(m)))
    }
    /// The (property, value) pairs whose reading has `meaning` (after the ignored readings).
    pub fn values_meaning(&self, meaning: Meaning) -> Vec<(&str, &str)> {
        let mut out = vec![];
        for e in &self.concept_status {
            for value in e.values.keys() {
                if self.meanings(&e.property, value).any(|m| m == meaning) {
                    out.push((e.property.as_str(), value.as_str()));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(rows: &[(&str, &str)]) -> HashMap<String, String> {
        rows.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn every_key_is_parsed_and_an_unknown_member_refuses() {
        let r = Reading::read(&meta(&[
            (
                "conceptStatus",
                r#"[{"property":"STATUS","values":{"DISCOURAGED":["inactive"],"DEPRECATED":["inactive","deprecated"]}}]"#,
            ),
            (
                "compatibility",
                r#"{"statusReadingsIgnored":[{"property":"STATUS","values":{"DEPRECATED":["inactive"]}}],"displayDesignation":"always"}"#,
            ),
            ("order", r#"{"expansion":["stored"],"links":["property","code"]}"#),
            ("version", r#"{"match":"prefix","partial":"/version/"}"#),
            ("grammar", r#""snomed""#),
            ("implicitValueSets", r#"[{"grammar":"fhir_vs"}]"#),
        ]))
        .unwrap();
        assert_eq!(
            r.meanings("STATUS", "DEPRECATED").collect::<Vec<_>>(),
            vec![Meaning::Deprecated]
        );
        assert_eq!(
            r.values_meaning(Meaning::Inactive),
            vec![("STATUS", "DISCOURAGED")]
        );
        assert_eq!(r.order.literals, Order::default().literals);
        assert_eq!(
            r.compatibility.display_designation,
            DisplayDesignation::Always
        );
        assert!(r.compatibility.expansion_declares_properties);
        // (an absent member has its default: rows nest)
        assert!(!r.compatibility.expansion_never_nests);
        let never = Reading::read(&meta(&[(
            "compatibility",
            r#"{"expansionNeverNests":true}"#,
        )]));
        assert!(never.unwrap().compatibility.expansion_never_nests);
        for (k, v) in [
            ("compatibility", r#"{"somethingNew":true}"#),
            ("order", r#"{"expansion":["display"]}"#),
            ("grammar", r#""hl7v2""#),
            ("version", r#"{"match":"natural"}"#),
            ("search", r#"{"codeMatch":"fuzzy"}"#),
            (
                "conceptStatus",
                r#"[{"property":"S","values":{"X":["retired"]}}]"#,
            ),
            ("implicitValueSets", r#"[{"grammar":"fhir_vs"}]"#),
            ("behaviour.grammar", r#""snomed""#),
            ("linkOrder", "seq"),
        ] {
            assert!(Reading::read(&meta(&[(k, v)])).is_err(), "{k} = {v}");
        }
    }

    #[test]
    fn messages_are_named_by_id_and_given_in_the_request_language() {
        let r = Reading::read(&meta(&[(
            "compatibility",
            r#"{"unknownCodeMessageId":{"id":"UNII_CODE_NOT_FOUND","params":["code"]},"filterRejectMessageId":{"id":"FILTER_CODE_NOT_IN_VALUE_SET","params":["code"]},"filterUnknownCodeMessageId":{"id":"FILTER_CODE_NOT_VALID"}}"#,
        )]))
        .unwrap();
        let c = &r.compatibility;
        let unknown = c.unknown_code_message_id.as_ref().unwrap();
        assert_eq!(
            unknown.render(None, "X1", "http://fdasis.nlm.nih.gov", "1"),
            "UNII Code 'X1' not found"
        );
        // (no language has another translation: English)
        assert_eq!(
            unknown.render(Some("de, nl;q=0.5"), "X1", "s", "1"),
            "UNII Code 'X1' not found"
        );
        assert_eq!(
            c.filter_reject_message_id
                .as_ref()
                .unwrap()
                .render(None, "9", "s", "1"),
            "Code '9' is not in the value set"
        );
        // (no params: the place is left as written)
        assert_eq!(
            c.filter_unknown_code_message_id
                .as_ref()
                .unwrap()
                .render(None, "9", "s", "1"),
            "Not a valid code: {0}"
        );
        // a message whose translation exists comes in the request's language
        let other = MessageRef {
            id: "Unknown_Code_in_Version".into(),
            params: vec![
                MessageParam::Code,
                MessageParam::System,
                MessageParam::Version,
            ],
        };
        assert_eq!(
            other.render(Some("de"), "nope", "http://x", "1"),
            crate::engine::translate_message(
                Some("de"),
                "Unknown_Code_in_Version",
                &["nope", "http://x", "1"]
            )
            .unwrap()
        );
        assert_ne!(
            other.render(Some("de"), "nope", "http://x", "1"),
            other.render(None, "nope", "http://x", "1")
        );
        for (v, says) in [
            // the members of files written before messages were named
            (
                r#"{"unknownCodeMessage":"UNII Code '{code}' not found"}"#,
                "re-import",
            ),
            (
                r#"{"filterUnknownCodeMessage":"Not a valid code: {code}"}"#,
                "re-import",
            ),
            (r#"{"filterRejectMessage":"Code '{code}' x"}"#, "re-import"),
            (r#"{"wholeSystemRefusalMessage":"too large"}"#, "re-import"),
            // an id the translations do not have, a malformed id or reference
            (
                r#"{"unknownCodeMessageId":{"id":"NO_SUCH_MESSAGE_ID"}}"#,
                "translations do not have",
            ),
            (
                r#"{"unknownCodeMessageId":{"id":"1BAD"}}"#,
                "not a message id",
            ),
            (
                r#"{"unknownCodeMessageId":{"id":"UNII_CODE_NOT_FOUND","params":["display"]}}"#,
                "unknown variant",
            ),
            (
                r#"{"unknownCodeMessageId":{"id":"UNII_CODE_NOT_FOUND","text":"x"}}"#,
                "unknown field",
            ),
            (
                r#"{"unknownCodeMessageId":"UNII_CODE_NOT_FOUND"}"#,
                "compatibility",
            ),
        ] {
            let err = Reading::read(&meta(&[("compatibility", v)])).unwrap_err();
            assert!(err.contains(says), "{v}: {err}");
        }
    }

    #[test]
    fn url_templates_match_the_rest_of_the_url() {
        let r = Reading::read(&meta(&[(
            "implicitValueSets",
            r#"[{"url":"http://loinc.org/vs","include":{}},{"url":"http://loinc.org/vs/{v}","v":"^LP","mustBeCode":true,"include":{"filter":[]}}]"#,
        )]))
        .unwrap();
        let ValueSetTemplate::Url(t) = &r.implicit_value_sets[1] else {
            panic!()
        };
        assert_eq!(t.matches("http://loinc.org/vs/LP1234-5"), Some("LP1234-5"));
        assert_eq!(t.matches("http://loinc.org/vs/LL1234-5"), None);
        let ValueSetTemplate::Url(t) = &r.implicit_value_sets[0] else {
            panic!()
        };
        assert_eq!(t.matches("http://loinc.org/vs"), Some(""));
        assert_eq!(t.matches("http://loinc.org/vs/"), None);
    }
}
