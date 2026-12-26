//! Lazy request-supplied resource layers (`tx-resource` / ValueSet placeholders).
use super::{Catalog, UnindexedCs, View, split_url};
use crate::field;
use crate::indexed::Indexed;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

/// A placeholder's resourceType: no client sends it (a random part of each process's).
static PLACEHOLDER: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("x-fhirsmith-upload-{}", crate::clock::uuid().simple()));

/// Whether a request's view indexes the resource of a parameter of this name
/// (`View::with_params`): that of a `tx-resource`, `valueSet`, or `codeSystem` (matching
/// `tx/workers/worker.js` `collectSuppliedResources`, which does not collect `conceptMap`),
/// unless it is a supplied example or concept-less code system, which is no provider (see
/// `Catalog::view_indexed`).
pub fn indexes_parameter(name: &str, resource: &Value) -> bool {
    matches!(name, "tx-resource" | "valueSet" | "codeSystem")
        && !(name == "tx-resource"
            && resource["resourceType"] == "CodeSystem"
            && matches!(
                resource["content"].as_str(),
                Some("example" | "not-present")
            ))
}

/// A resource of a request's parameters held as an index rather than as JSON: the parameter's
/// `resource` is `{"resourceType": <placeholder>, "n": n}`, the request's `n`-th supplied index
/// (`Catalog::view_supplied`). A large upload the server knows by its text is not parsed, and
/// one the request's session indexed, or the request itself (`index_read` in the server), is
/// not copied.
pub fn placeholder(n: usize) -> Value {
    json!({"resourceType": PLACEHOLDER.as_str(), "n": n})
}

/// Whether a cached upload index exceeds FHIR concept/contains nesting limits and must
/// stay in `Parameters.parameter` for `engine.rs` to refuse on sessionless/sealed requests.
pub fn needs_nesting_refusal(index: &Indexed) -> bool {
    crate::parameter_policy::nesting_refusal_at(&index.resource, index.packed_depth()).is_some()
}

/// The placeholder's number, when `resource` is one.
pub fn placeholder_number(resource: &Value) -> Option<usize> {
    (resource["resourceType"].as_str() == Some(PLACEHOLDER.as_str()))
        .then(|| resource["n"].as_u64())
        .flatten()
        .map(|n| n as usize)
}

/// One request-supplied resource that is parsed (when raw) and indexed on demand on first
/// resolution, rather than eagerly for every attached `tx-resource`.
pub struct LazyEntry {
    pub(crate) meta: crate::json_parse::ResourceMeta,
    range: Option<(usize, usize)>,
    indexed: std::cell::OnceCell<Arc<Indexed>>,
    value_source: RefCell<Option<Value>>,
}

impl LazyEntry {
    pub fn from_indexed(index: Arc<Indexed>) -> Self {
        let meta = crate::json_parse::ResourceMeta::from_value(&index.resource);
        let indexed = std::cell::OnceCell::new();
        let _ = indexed.set(index);
        Self {
            meta,
            range: None,
            indexed,
            value_source: RefCell::new(None),
        }
    }

    pub fn from_value(resource: Value) -> Self {
        let meta = crate::json_parse::ResourceMeta::from_value(&resource);
        Self {
            meta,
            range: None,
            indexed: std::cell::OnceCell::new(),
            value_source: RefCell::new(Some(resource)),
        }
    }

    pub fn from_raw(range: std::ops::Range<usize>, meta: crate::json_parse::ResourceMeta) -> Self {
        Self {
            meta,
            range: Some((range.start, range.end)),
            indexed: std::cell::OnceCell::new(),
            value_source: RefCell::new(None),
        }
    }

    pub(crate) fn get(&self, catalog: &Catalog, body: &[u8]) -> &Arc<Indexed> {
        self.indexed.get_or_init(|| {
            if let Some(val) = self.value_source.borrow_mut().take() {
                return catalog.index_owned(val);
            }
            if let Some((start, end)) = self.range {
                let slice = &body[start..end];
                let reuse = catalog.reuse().upload_index.enabled();
                if !self.meta.complex_concepts
                    && self.meta.kind_str(body) == Some("CodeSystem")
                    && let Some(flat) = crate::json_parse::FlatUpload::parse(slice, reuse)
                {
                    return catalog.index_flat(flat);
                }
                if reuse
                    && let Some((val, digest)) = crate::json_parse::parse_value_with_digest(slice)
                {
                    return catalog.index_stored(digest.0, digest.1, val);
                }
                let val = crate::json_parse::parse_value_fast(slice).unwrap_or_else(|| {
                    crate::json_deep::from_slice(slice).expect("validated deferred tx-resource")
                });
                return catalog.index_owned(val);
            }
            unreachable!("LazyEntry has neither source nor initialized index")
        })
    }

    /// The entry's text in the request's body, for one not read yet from a value or index.
    fn text<'a>(&self, body: &'a [u8]) -> Option<&'a [u8]> {
        self.range.map(|(start, end)| &body[start..end])
    }

    #[inline]
    pub(crate) fn ptr_eq(&self, target: &Arc<Indexed>) -> bool {
        self.indexed
            .get()
            .is_some_and(|idx| Arc::ptr_eq(idx, target))
    }

    #[inline]
    pub(crate) fn materialized(&self) -> Option<&Arc<Indexed>> {
        self.indexed.get()
    }
}

/// Demand-driven request-local resource store, indexed by `(kind, url)`, supplement target,
/// ValueSet id, ConceptMap list, and same-URL supplement list with O(1) lookup and minimal
/// heap allocations even for tens of thousands of attached `tx-resource` entries.
pub struct LazyExtra {
    pub(super) body: bytes::Bytes,
    /// (shared: the layer of an instance read holds the request's layer's entries too)
    pub(super) entries: Vec<Rc<LazyEntry>>,
    /// Singly-linked list of indices sharing the same `(kind, url)` in exact request order.
    next_canonical: Vec<u32>,
    /// `(first_idx, last_idx)` per unique `(kind, url)`.
    by_canonical: hashbrown::HashTable<(u32, u32)>,
    hasher: std::hash::RandomState,
    /// Indices of CodeSystem supplements (`meta.supplements.is_some()`), in request order.
    supplements: Vec<u32>,
    /// Supplement target base URL (before `|`) -> indices in `entries`, in request order.
    by_supplement_target: HashMap<Box<str>, Vec<u32>>,
    /// Resource IDs of ValueSets in `entries` (for O(1) `value_set_with_id`).
    pub(super) value_set_ids: HashSet<Box<str>>,
    /// Indices of ConceptMaps in `entries`, in request order.
    concept_maps: Vec<u32>,
    /// Indices of same-URL supplements in `entries`, in request order.
    pub(super) same_url_supplements: Vec<u32>,
    /// Skipped `example`/`not-present` `tx-resource` CodeSystems `(url, version, content)`:
    /// `View::listed_versions` lists them as known but unusable (worker.js listVersions).
    pub(super) unindexed_cs: Vec<UnindexedCs>,
}

const CANONICAL_END: u32 = u32::MAX;

/// Which of `entries` to drop so each index that is given again keeps its last place only
/// (None: none). With the upload
/// index on, the catalog indexes one content as one index (`Catalog::index`): entries of the
/// same text are one and none of them is read; those of the same resourceType, url and
/// version with different texts (other spacing, say) are indexed to tell. With it off each
/// index is its own, so none is one.
fn moved_to_end(catalog: &Catalog, body: &[u8], entries: &[Rc<LazyEntry>]) -> Option<Vec<bool>> {
    if !catalog.reuse().upload_index.enabled() {
        return None;
    }
    type Key<'a> = (Option<&'a [u8]>, Option<&'a [u8]>, Option<&'a [u8]>);
    let mut groups: HashMap<Key<'_>, Vec<usize>> = HashMap::new();
    for (n, entry) in entries.iter().enumerate() {
        let m = &entry.meta;
        groups
            .entry((
                m.kind_bytes(body),
                m.url_bytes(body),
                m.version.as_ref().map(|v| v.as_bytes(body)),
            ))
            .or_default()
            .push(n);
    }
    let mut dropped = vec![false; entries.len()];
    for group in groups.values().filter(|g| g.len() > 1) {
        let mut texts: HashSet<&[u8]> = HashSet::new();
        let mut left: Vec<usize> = Vec::new();
        for &n in group.iter().rev() {
            match entries[n].text(body) {
                Some(text) if !texts.insert(text) => dropped[n] = true,
                _ => left.push(n),
            }
        }
        if left.len() > 1 {
            let mut seen: HashSet<usize> = HashSet::new();
            for n in left {
                if !seen.insert(Arc::as_ptr(entries[n].get(catalog, body)) as usize) {
                    dropped[n] = true;
                }
            }
        }
    }
    dropped.contains(&true).then_some(dropped)
}

pub(super) struct CanonicalChain<'a> {
    layer: &'a LazyExtra,
    cur: u32,
}

impl<'a> Iterator for CanonicalChain<'a> {
    type Item = usize;
    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.cur == CANONICAL_END {
            return None;
        }
        let idx = self.cur as usize;
        self.cur = self.layer.next_canonical[idx];
        Some(idx)
    }
}

impl LazyExtra {
    /// The layer of already-indexed resources (such as a session's bound snapshot),
    /// filtering out `example`/`not-present` CodeSystems into `unindexed_cs` just as
    /// `Catalog::view_with_index_policy` does, so O(1) `View::clone()` and O(1) canonical /
    /// supplement lookups apply to session requests too.
    pub fn from_indexed(resources: Vec<Arc<Indexed>>) -> Self {
        let mut unindexed_cs = Vec::new();
        let mut entries = Vec::with_capacity(resources.len());
        for r in resources {
            let skip = r.resource["resourceType"] == "CodeSystem"
                && matches!(
                    r.resource["content"].as_str(),
                    Some("example" | "not-present")
                );
            if skip {
                if let Some(url) = r.resource["url"].as_str() {
                    let entry = (
                        url.to_owned(),
                        field(&r.resource, "version").to_owned(),
                        field(&r.resource, "content").to_owned(),
                    );
                    if !unindexed_cs.contains(&entry) {
                        unindexed_cs.push(entry);
                    }
                }
            } else {
                entries.push(Rc::new(LazyEntry::from_indexed(r)));
            }
        }
        Self::build(bytes::Bytes::new(), entries)
            .0
            .with_unindexed_cs(unindexed_cs)
    }

    /// The layer of `entries`, in request order, where a resource given again moves to the
    /// end (as `View::with_params` keeps `extra`): entries the catalog indexes as one
    /// (`Catalog::index`, by content) are one, at the last place. Only entries of the same
    /// resourceType, url and version can be one, and only those are indexed to tell.
    pub fn new(catalog: &Catalog, body: bytes::Bytes, entries: Vec<LazyEntry>) -> Self {
        Self::shared(catalog, body, entries.into_iter().map(Rc::new).collect())
    }

    /// `new` of entries another layer may hold too (each is read once for both).
    pub fn shared(catalog: &Catalog, body: bytes::Bytes, entries: Vec<Rc<LazyEntry>>) -> Self {
        let (layer, given_again) = Self::build(body, entries);
        // (only a layer where two entries share a resourceType and url, or lack one, can
        // hold a resource given again: `moved_to_end`; most hold none, and pay nothing)
        if !given_again {
            return layer;
        }
        let Some(dropped) = moved_to_end(catalog, &layer.body, &layer.entries) else {
            return layer;
        };
        let entries = layer
            .entries
            .into_iter()
            .zip(dropped)
            .filter_map(|(entry, dropped)| (!dropped).then_some(entry))
            .collect();
        Self::build(layer.body, entries).0
    }

    /// The layer of `entries` as they are, and whether two of them share a resourceType and
    /// url, or two lack one.
    fn build(body: bytes::Bytes, entries: Vec<Rc<LazyEntry>>) -> (Self, bool) {
        let mut given_again = false;
        let mut unnamed = 0usize;
        let n = entries.len();
        let mut next_canonical = vec![CANONICAL_END; n];
        let mut by_canonical: hashbrown::HashTable<(u32, u32)> =
            hashbrown::HashTable::with_capacity(n);
        let hasher = std::hash::RandomState::new();
        let mut supplements = Vec::new();
        let mut by_supplement_target: HashMap<Box<str>, Vec<u32>> = HashMap::new();
        let mut value_set_ids = HashSet::new();
        let mut concept_maps = Vec::new();
        let mut same_url_supplements = Vec::new();

        for (i, entry) in entries.iter().enumerate() {
            let idx = i as u32;
            let kind = entry.meta.kind_bytes(&body);
            let url = entry.meta.url_bytes(&body);
            if let (Some(k), Some(u)) = (kind, url) {
                let hash = std::hash::BuildHasher::hash_one(&hasher, (k, u));
                match by_canonical.entry(
                    hash,
                    |&(first, _)| {
                        let m = &entries[first as usize].meta;
                        m.kind_bytes(&body) == Some(k) && m.url_bytes(&body) == Some(u)
                    },
                    |&(first, _)| {
                        let m = &entries[first as usize].meta;
                        std::hash::BuildHasher::hash_one(
                            &hasher,
                            (
                                m.kind_bytes(&body).unwrap_or(b""),
                                m.url_bytes(&body).unwrap_or(b""),
                            ),
                        )
                    },
                ) {
                    hashbrown::hash_table::Entry::Occupied(mut occ) => {
                        let (_, last) = occ.get_mut();
                        next_canonical[*last as usize] = idx;
                        *last = idx;
                        given_again = true;
                    }
                    hashbrown::hash_table::Entry::Vacant(vac) => {
                        vac.insert((idx, idx));
                    }
                }
            } else {
                unnamed += 1;
                given_again |= unnamed > 1;
            }
            if kind == Some(b"ValueSet")
                && let Some(id) = entry.meta.id_str(&body).filter(|id| !id.is_empty())
            {
                value_set_ids.insert(id.into());
            }
            if kind == Some(b"ConceptMap") {
                concept_maps.push(idx);
            }
            if let Some(target) = entry.meta.supplements_str(&body) {
                supplements.push(idx);
                let base = split_url(target, None).0;
                by_supplement_target
                    .entry(base.into())
                    .or_default()
                    .push(idx);
            }
            if entry.meta.same_url_supplement {
                same_url_supplements.push(idx);
            }
        }

        (
            Self {
                body,
                entries,
                next_canonical,
                by_canonical,
                hasher,
                supplements,
                by_supplement_target,
                value_set_ids,
                concept_maps,
                same_url_supplements,
                unindexed_cs: Vec::new(),
            },
            given_again,
        )
    }

    pub fn with_unindexed_cs(mut self, unindexed_cs: Vec<UnindexedCs>) -> Self {
        self.unindexed_cs = unindexed_cs;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.unindexed_cs.is_empty()
    }

    /// How many entries the layer holds, and how many of them were read (for the tests).
    #[doc(hidden)]
    pub fn entries_read(&self) -> (usize, usize) {
        let read = self
            .entries
            .iter()
            .filter(|e| e.materialized().is_some())
            .count();
        (self.entries.len(), read)
    }

    #[inline]
    pub(super) fn canonical_chain(&self, kind: &str, url: &str) -> CanonicalChain<'_> {
        let kb = kind.as_bytes();
        let ub = url.as_bytes();
        let hash = std::hash::BuildHasher::hash_one(&self.hasher, (kb, ub));
        let cur = self
            .by_canonical
            .find(hash, |&(first, _)| {
                let m = &self.entries[first as usize].meta;
                m.kind_bytes(&self.body) == Some(kb) && m.url_bytes(&self.body) == Some(ub)
            })
            .map_or(CANONICAL_END, |&(first, _)| first);
        CanonicalChain { layer: self, cur }
    }
}

impl View {
    pub(crate) fn supplied_index(&self, resource: &Value) -> Option<Arc<Indexed>> {
        if let Some(n) = placeholder_number(resource) {
            return self.supplied.get(n).cloned();
        }
        let kind = resource["resourceType"].as_str();
        let url = resource["url"].as_str();
        let version = resource["version"].as_str();
        for layer in self.lazy_layers.iter().rev() {
            let body = &layer.body;
            if let (Some(k), Some(u)) = (kind, url) {
                let mut matched = None;
                for idx in layer.canonical_chain(k, u) {
                    let entry = &layer.entries[idx];
                    if entry.meta.version_str(body) == version {
                        let indexed = entry.get(&self.catalog, body);
                        if indexed.resource == *resource {
                            matched = Some(indexed.clone());
                        }
                    }
                }
                if matched.is_some() {
                    return matched;
                }
            } else {
                for entry in layer.entries.iter().rev() {
                    if entry.meta.kind_str(body) == kind
                        && entry.meta.url_str(body) == url
                        && entry.meta.version_str(body) == version
                    {
                        let indexed = entry.get(&self.catalog, body);
                        if indexed.resource == *resource {
                            return Some(indexed.clone());
                        }
                    }
                }
            }
        }
        self.extra
            .iter()
            .rev()
            .find(|x| {
                x.resource["resourceType"] == resource["resourceType"]
                    && x.resource["url"] == resource["url"]
                    && x.resource["version"] == resource["version"]
                    && x.resource == *resource
            })
            .cloned()
    }
    /// Materialize all lazy request-supplied layers into `self.extra` (needed before REST
    /// instance reads that inspect `self.extra` directly).
    pub fn materialize_lazy_into_extra(&mut self) {
        if self.lazy_layers.is_empty() {
            return;
        }
        let mut held: HashSet<usize> = self.extra.iter().map(|x| Arc::as_ptr(x) as usize).collect();
        let layers = std::mem::take(&mut self.lazy_layers);
        for layer in layers {
            for entry in &layer.entries {
                let idx = entry.get(&self.catalog, &layer.body).clone();
                if !held.insert(Arc::as_ptr(&idx) as usize) {
                    self.extra.retain(|x| !Arc::ptr_eq(x, &idx));
                }
                self.extra.push(idx);
            }
        }
    }
    /// Collect any lazy entries that were actually materialized during this request, so
    /// large request indexes can be freed off the request thread (`free_later`).
    pub fn materialized_lazy_indexes(&self) -> Vec<Arc<Indexed>> {
        let mut out = Vec::new();
        for layer in &self.lazy_layers {
            for entry in &layer.entries {
                if let Some(idx) = entry.materialized() {
                    out.push(idx.clone());
                }
            }
        }
        out
    }
    /// Raw byte ranges `(start..end, content_digest, owned_meta)` for deferred `tx-resource`
    /// slices that were materialized into the catalog's upload index during this request.
    pub fn materialized_lazy_raw_digests(
        &self,
    ) -> Vec<(std::ops::Range<usize>, [u8; 32], crate::json_parse::ResourceMeta)> {
        let mut out = Vec::new();
        for layer in &self.lazy_layers {
            if layer.body.is_empty() {
                continue;
            }
            for entry in &layer.entries {
                if let Some((start, end)) = entry.range
                    && let Some(idx) = entry.materialized()
                    && let Some(&digest) = idx.content_digest.get()
                {
                    out.push((start..end, digest, entry.meta.into_owned(&layer.body)));
                }
            }
        }
        out
    }
    /// Whether `target` is a request- or session-supplied resource (`self.extra`, `self.supplied`, or `lazy_layers`).
    pub(crate) fn is_extra(&self, target: &Arc<Indexed>) -> bool {
        if self.extra.iter().any(|x| Arc::ptr_eq(x, target))
            || self.supplied.iter().any(|x| Arc::ptr_eq(x, target))
        {
            return true;
        }
        if self.lazy_layers.is_empty() {
            return false;
        }
        let id = target.ident();
        for layer in &self.lazy_layers {
            if let (Some(k), Some(u)) = (id.kind.as_deref(), id.url.as_deref()) {
                for idx in layer.canonical_chain(k, u) {
                    if layer.entries[idx].ptr_eq(target) {
                        return true;
                    }
                }
            } else if id.kind.as_deref() == Some("ConceptMap") {
                for &idx in &layer.concept_maps {
                    if layer.entries[idx as usize].ptr_eq(target) {
                        return true;
                    }
                }
            } else if layer.entries.iter().any(|e| e.ptr_eq(target)) {
                return true;
            }
        }
        false
    }
    /// The less detailed version a version of `sys` belongs to, where an installed edition's
    /// versions have partial forms (`version.partial`: SNOMED CT, `<edition>/version/<date>`):
    /// a supplement of the partial version applies to each of its versions.
    pub(crate) fn version_family<'v>(&self, sys: &str, ver: &'v str) -> Option<&'v str> {
        self.catalog.editions.iter().find_map(|e| {
            let separator = e.config.reading.version.partial.as_deref()?;
            if field(&e.meta, "url") != sys {
                return None;
            }
            ver.split_once(separator).map(|(family, _)| family)
        })
    }
    /// Lazy supplements targeting `sys` (and for an edition URI version, its edition URI),
    /// materialized on demand only when their target and version match.
    pub(crate) fn lazy_supplements_for(&self, sys: &str, ver: &str) -> Vec<&Arc<Indexed>> {
        let mut out = Vec::new();
        let sct_edition = self.version_family(sys, ver);
        for layer in &self.lazy_layers {
            if layer.supplements.is_empty() {
                continue;
            }
            let body = &layer.body;
            let mut matched: Vec<u32> = Vec::new();
            if let Some(list) = layer.by_supplement_target.get(sys) {
                matched.extend_from_slice(list);
            }
            if let Some(edition) = sct_edition
                && edition != sys
                && let Some(list) = layer.by_supplement_target.get(edition)
            {
                matched.extend_from_slice(list);
                matched.sort_unstable();
            }
            for idx in matched {
                let entry = &layer.entries[idx as usize];
                let Some(target) = entry.meta.supplements_str(body) else {
                    continue;
                };
                let (_, v) = split_url(target, None);
                if v.is_some_and(|v| v != ver) {
                    continue;
                }
                out.push(entry.get(&self.catalog, body));
            }
        }
        out
    }
    /// Request- and session-supplied `ConceptMap` resources in reverse request order
    /// (later request resources first, then session resources in reverse).
    pub(crate) fn extra_concept_maps(&self) -> Vec<&Arc<Indexed>> {
        let mut out = Vec::new();
        for layer in self.lazy_layers.iter().rev() {
            for &idx in layer.concept_maps.iter().rev() {
                out.push(layer.entries[idx as usize].get(&self.catalog, &layer.body));
            }
        }
        for r in self.extra.iter().rev() {
            if r.resource["resourceType"] == "ConceptMap" {
                out.push(r);
            }
        }
        out
    }
    /// For a placeholder of a packed code system (`Indexed::upload`), how deeply its
    /// concepts nest.
    pub(crate) fn supplied_packed_depth(&self, resource: &Value) -> Option<usize> {
        placeholder_number(resource)
            .and_then(|n| self.supplied.get(n))
            .and_then(|index| index.packed_depth())
    }
    /// A resource of the request's parameters: the index's for a placeholder (`placeholder`).
    pub(crate) fn supplied_resource<'a>(&'a self, resource: &'a Value) -> &'a Value {
        match placeholder_number(resource).and_then(|n| self.supplied.get(n)) {
            Some(index) => &index.resource,
            None => resource,
        }
    }
}

#[cfg(test)]
mod lazy_tests {
    use super::super::remote::OclRequestCache;
    use super::*;

    /// The entries of `texts` laid out in one body, read lazily (`LazyEntry::from_raw`).
    fn layer(catalog: &Catalog, texts: &[&str]) -> LazyExtra {
        let mut body = Vec::new();
        let mut entries = Vec::new();
        for text in texts {
            let start = body.len();
            body.extend_from_slice(text.as_bytes());
            let value: Value = serde_json::from_str(text).unwrap();
            entries.push(LazyEntry::from_raw(
                start..body.len(),
                crate::json_parse::ResourceMeta::from_value(&value),
            ));
        }
        LazyExtra::new(catalog, bytes::Bytes::from(body), entries)
    }

    /// A tx-resource sent N times with the same text is one entry, at its last place, and
    /// none of them is read to tell; the same resource with other spacing is read to tell.
    #[test]
    fn a_resource_given_again_is_one_entry_without_reading_the_same_text() {
        let catalog = Catalog::load(vec![], vec![]).unwrap();
        let one = r#"{"resourceType":"CodeSystem","url":"urn:t","version":"1","content":"complete","concept":[{"code":"a"}]}"#;
        let two = r#"{"resourceType":"CodeSystem","url":"urn:t","version":"2","content":"complete","concept":[{"code":"a"}]}"#;
        let spaced = r#"{ "resourceType": "CodeSystem", "url": "urn:t", "version": "1", "content": "complete", "concept": [ {"code": "a"} ] }"#;
        let same = layer(&catalog, &[one; 50]);
        assert_eq!(same.entries_read(), (1, 0));
        let again = layer(&catalog, &[one, two, one]);
        assert_eq!(again.entries_read(), (2, 0));
        let versions: Vec<_> = again
            .entries
            .iter()
            .map(|e| e.meta.version_str(&again.body).map(str::to_owned))
            .collect();
        assert_eq!(versions, [Some("2".to_owned()), Some("1".to_owned())]);
        // (other spacing: two texts of one url and version, each read once to tell they are
        // one; the earlier copy of the same text is not read)
        let other = layer(&catalog, &[one, two, spaced, one]);
        assert_eq!(other.entries_read(), (2, 1));
        // with the upload index off each index is its own: none is one, none is read
        let off = Catalog::load(vec![], vec![]).unwrap();
        off.reuse().configure("upload_index=off").unwrap();
        assert_eq!(layer(&off, &[one, two, one]).entries_read(), (3, 0));
    }

    #[test]
    fn ocl_request_cache_exceeds_4096_items_without_silent_404() {
        let cache = OclRequestCache::default();
        let sample = Arc::new(Indexed::new(json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/cs",
            "version": "1",
            "content": "complete",
            "concept": [{"code": "a"}]
        })));
        for i in 0..5_000usize {
            cache.resources.borrow_mut().insert(
                (
                    "CodeSystem".to_owned(),
                    format!("http://example.org/cs/{i}"),
                    None,
                ),
                Some(sample.clone()),
            );
        }
        let map = cache.resources.borrow();
        assert_eq!(map.len(), 5_000);
        assert!(
            map.get(&(
                "CodeSystem".to_owned(),
                "http://example.org/cs/4999".to_owned(),
                None
            ))
            .and_then(|v| v.as_ref())
            .is_some()
        );
    }

    #[test]
    fn ocl_errors_propagate_explicitly_without_silent_drop() {
        // SSRF-blocked private IP fails synchronously with 502 `forbidden` before any I/O.
        let cfg = crate::ocl::Config {
            enabled: true,
            base_url: Some("http://127.0.0.1:1".into()),
            allow_private_addresses: false,
            api_mode: crate::ocl::ApiMode::Fhir,
            timeout_ms: 500,
            ..Default::default()
        };
        let cm = json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/cm/ocl-err",
            "status": "active",
            "group": [{
                "source": "http://example.org/cs/local-src",
                "target": "http://example.org/cs/ocl-remote",
                "element": [{
                    "code": "A",
                    "target": [{"code": "B", "equivalence": "equivalent"}]
                }]
            }]
        });
        let local_cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/cs/local-src",
            "version": "1",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "A", "display": "Alpha"}]
        });
        let catalog = Arc::new(
            Catalog::load(vec![], vec![cm, local_cs])
                .unwrap()
                .with_ocl(Some(&cfg))
                .unwrap(),
        );
        let view = catalog.view(vec![], &json!({}));

        // 1. CodeSystem/$lookup propagates 502 instead of fake 422 not-found.
        let lookup_p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": "http://example.org/cs/ocl-remote"},
                {"name": "code", "valueCode": "B"}
            ]
        });
        let err = crate::engine::execute(&view, "CodeSystem", "lookup", &lookup_p).unwrap_err();
        assert_eq!(err.status, 502, "lookup must propagate OCL error: {err:?}");
        assert_eq!(err.code, "forbidden");

        // 2. CodeSystem/$validate-code propagates 502 instead of swallowing via is_err().
        let val_p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/cs/ocl-remote"},
                {"name": "code", "valueCode": "B"}
            ]
        });
        let err = crate::engine::execute(&view, "CodeSystem", "validate-code", &val_p).unwrap_err();
        assert_eq!(
            err.status, 502,
            "validate-code must propagate OCL error: {err:?}"
        );

        // 3. ValueSet/$expand propagates 502 directly from value_set_handle without side-channel.
        let exp_p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/vs/ocl-remote"}
            ]
        });
        let err = crate::engine::execute(&view, "ValueSet", "expand", &exp_p).unwrap_err();
        assert_eq!(err.status, 502, "expand must propagate OCL error: {err:?}");

        // 4. CodeSystem/$subsumes propagates 502.
        let sub_p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": "http://example.org/cs/ocl-remote"},
                {"name": "codeA", "valueCode": "A"},
                {"name": "codeB", "valueCode": "B"}
            ]
        });
        let err = crate::engine::execute(&view, "CodeSystem", "subsumes", &sub_p).unwrap_err();
        assert_eq!(
            err.status, 502,
            "subsumes must propagate OCL error: {err:?}"
        );

        // 5. ConceptMap/$translate propagates 502 when resolving remote target CodeSystem.
        let tr_p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/cm/ocl-err"},
                {"name": "system", "valueUri": "http://example.org/cs/local-src"},
                {"name": "code", "valueCode": "A"}
            ]
        });
        let err = crate::engine::execute(&view, "ConceptMap", "translate", &tr_p).unwrap_err();
        assert_eq!(
            err.status, 502,
            "translate must propagate OCL error: {err:?}"
        );
    }
}
