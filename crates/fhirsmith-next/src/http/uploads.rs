//! A large `tx-resource` or `valueSet` a client sends again (an IG publisher sends the same
//! code systems with each call of a session, hundreds of KB each time, and some value sets
//! inline with each validation) is recognised by its text, before it is parsed: the text's
//! digest names the resource's own digest (`json_digest`) once a session has bound it, and
//! that digest the resource's index the catalog keeps (`Catalog::cached_index`). Such an
//! upload is parsed as a placeholder (`fhirsmith_next::placeholder`), and the session is given
//! the indexed resource with its digest (`session::Upload::known`). A `valueSet` placeholder
//! names the index to the view (`Catalog::view_supplied`); a `tx-resource` of a request
//! without a session, or with a sealed one, is replaced by the resource before the request
//! reads it (`restore`).
use super::{Error, params::decode_parameters};
use axum::body::Bytes;
use axum::http::HeaderMap;
use fhirsmith_next::cache::LruCache;
use fhirsmith_next::outbound::lock_unpoison;
use fhirsmith_next::{Catalog, Indexed, indexes_parameter, placeholder, placeholder_number};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ops::Range,
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Clone)]
struct KnownEntry {
    /// Set when the resource is indexed in `Catalog`'s upload index (by compact `json_digest`).
    merged: Option<crate::session::Merged>,
    /// Detached `ResourceMeta` for validated deferred `tx-resource` slices (enables skipping
    /// repeat `scan_tx_resource()` even for unmaterialized sessionless `tx-resource`s).
    meta: Option<fhirsmith_next::json_parse::ResourceMeta>,
}

/// Minimum raw JSON slice size cached for sessionless `tx-resource` fast-skip (4 KB).
const RAW_TX_CACHE_MIN_BYTES: usize = 4 * 1024;

/// The texts recognised, O(1) LRU by SHA-256 text digest -> indexed digest and/or validated metadata.
static KNOWN: LazyLock<Mutex<LruCache<[u8; 32], KnownEntry>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(KNOWN_ENTRIES)));
/// Fast atomic count of entries in `KNOWN`, avoiding lock/SHA-256 when empty.
static KNOWN_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const KNOWN_ENTRIES: usize = 4096;

/// How many placeholders were made (for the tests).
#[cfg(test)]
pub(super) static PLACEHOLDERS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// An upload not parsed: the resource the catalog has indexed, its digest and length.
pub(super) struct Known {
    pub index: Arc<Indexed>,
    pub merged: crate::session::Merged,
}

/// What `decode` read of the request's large uploads.
#[derive(Default)]
pub(super) struct Uploads {
    /// those parsed as a placeholder (`placeholder(position here)`)
    pub known: Vec<Known>,
    /// those parsed in full: the digest of the text and the digest and length of the
    /// resource parsed from that text (`json_digest`, written as it was read)
    pub fresh: Vec<([u8; 32], crate::session::Merged)>,
    /// large uploads `prepare_fast` parsed in full: the text, hashed only when a session
    /// binds them (`resolve_fresh`), and the digest of the resource parsed from it
    pub pending_fresh: Vec<(Range<usize>, crate::session::Merged)>,
    /// those parsed in full by `prepare_fast`: the upload's structural ordinal among top-level
    /// `tx-resource`/`valueSet` parameters with a `resource` field, its digest and length
    /// (`json_digest`, written as it was read), and its text in `body`
    pub read: Vec<(usize, crate::session::Merged, Range<usize>)>,
    /// the request's body (for the texts of `read` and `deferred_tx`)
    pub body: Bytes,
    /// `tx-resource` objects validated in a single streaming pass without constructing `Value`
    pub deferred_tx: Vec<fhirsmith_next::json_parse::DeferredTx>,
    /// original `param_index` of each non-deferred resource parameter (`tx-resource`,
    /// `valueSet`, `codeSystem`, `conceptMap`) in `payload["parameter"]`, in emitted order
    pub resource_param_indices: Vec<usize>,
}

/// Whether a top-level `Parameters.parameter` entry is counted in the structural upload
/// ordinal space tracked by `Uploads::read`.
pub(super) fn is_upload_entry(entry: &Value) -> bool {
    matches!(
        fhirsmith_next::parameter_name(entry),
        Some("tx-resource" | "valueSet")
    ) && entry.get("resource").is_some()
}

impl Uploads {
    /// The digest and length and the text of the `upload_ord`-th top-level `tx-resource` or
    /// `valueSet` upload `prepare_fast` read in full, when its resource is still a JSON object
    /// (not replaced by a placeholder).
    pub(super) fn read_at(
        &self,
        upload_ord: usize,
        resource: &Value,
    ) -> Option<(crate::session::Merged, &str)> {
        if !resource.is_object() || placeholder_number(resource).is_some() {
            return None;
        }
        let idx = self
            .read
            .binary_search_by_key(&upload_ord, |(ord, _, _)| *ord)
            .ok()?;
        let (_, merged, range) = &self.read[idx];
        Some((
            *merged,
            std::str::from_utf8(&self.body[range.clone()]).ok()?,
        ))
    }

    /// Populate `self.fresh` from any `pending_fresh` large uploads (called only when a
    /// session will remember them).
    pub(super) fn resolve_fresh(&mut self) {
        for (range, merged) in self.pending_fresh.drain(..) {
            let digest: [u8; 32] = Sha256::digest(&self.body[range]).into();
            self.fresh.push((digest, merged));
        }
    }
}

/// Why `prepare_fast` did not produce a `Prepared` body.
pub(super) enum PrepareError {
    /// Exceeded `json_deep::MAX_DEPTH` at byte offset `usize`.
    TooDeep(usize),
    /// Syntax error, invalid UTF-8, duplicate property, or non-object body: caller falls
    /// back to `too_deep` + `duplicates::check` + `decode`.
    Fallback,
}

/// A JSON body read once, before the request is routed further (`prepare_fast`).
pub(super) struct Prepared {
    value: Option<Value>,
    known: Vec<Known>,
    pending_fresh: Vec<(Range<usize>, crate::session::Merged)>,
    read: Vec<(usize, crate::session::Merged, Range<usize>)>,
    body: Bytes,
    deferred_tx: Vec<fhirsmith_next::json_parse::DeferredTx>,
    resource_param_indices: Vec<usize>,
}

/// Single-pass decode of an operation JSON body: validates UTF-8, syntax, `MAX_DEPTH`, and
/// duplicate JSON properties in one pass; defers `tx-resource` objects as validated raw
/// slices when `!has_cache_header`; recognises large uploads previously bound by a session
/// (`KNOWN`) as placeholders; streams `json_digest` for fresh large uploads when needed.
pub(super) fn prepare_fast(
    catalog: &Catalog,
    body: &Bytes,
    has_cache_header: bool,
) -> Result<Prepared, PrepareError> {
    if body.is_empty() {
        return Ok(Prepared {
            value: None,
            known: Vec::new(),
            pending_fresh: Vec::new(),
            read: Vec::new(),
            body: body.clone(),
            deferred_tx: Vec::new(),
            resource_param_indices: Vec::new(),
        });
    }
    let upload_index_on = catalog.reuse().upload_index.enabled();
    let check_known_active =
        upload_index_on && KNOWN_LEN.load(std::sync::atomic::Ordering::Relaxed) > 0;
    let mut known: Vec<Known> = Vec::new();
    let mut lookup_known = |slice: &[u8]| -> Option<fhirsmith_next::json_parse::KnownMatch> {
        let digest: [u8; 32] = Sha256::digest(slice).into();
        let entry = {
            let mut memo = lock_unpoison(&KNOWN);
            memo.get(&digest).cloned()?
        };
        if let Some(merged) = entry.merged
            && let Some(index) = catalog.uncounted_index(merged.0)
        {
            let slot = known.len();
            let meta = entry
                .meta
                .unwrap_or_else(|| fhirsmith_next::json_parse::ResourceMeta::from_value(&index.resource));
            let needs_nesting_refusal = fhirsmith_next::needs_nesting_refusal(&index);
            known.push(Known { index, merged });
            return Some(fhirsmith_next::json_parse::KnownMatch {
                slot: Some(slot),
                meta,
                needs_nesting_refusal,
            });
        }
        if !has_cache_header
            && let Some(meta) = entry.meta
        {
            return Some(fhirsmith_next::json_parse::KnownMatch {
                slot: None,
                meta,
                needs_nesting_refusal: false,
            });
        }
        None
    };
    let parsed = fhirsmith_next::json_parse::parse_operation(
        body,
        fhirsmith_next::json_parse::ParseOpts {
            defer_tx: !has_cache_header,
            upload_bytes: super::duplicates::UPLOAD_BYTES,
            need_digest: has_cache_header || upload_index_on,
            check_known: check_known_active.then_some(&mut lookup_known),
        },
    )
    .map_err(|e| match e {
        fhirsmith_next::json_parse::ParseError::TooDeep(at) => PrepareError::TooDeep(at),
        fhirsmith_next::json_parse::ParseError::Fallback => PrepareError::Fallback,
    })?;

    // (each text is paired with the digest of the resource parsed from it by structural
    // upload ordinal among top-level `tx-resource`/`valueSet` parameters with a `resource`
    // field: non-upload parameter edits in `run` never remove or reorder these entries)
    let pending_fresh = parsed
        .digested
        .iter()
        .map(|(_, range, merged)| (range.clone(), *merged))
        .collect();
    let read = if parsed.digested.is_empty() {
        Vec::new()
    } else {
        let mut ord_by_emitted = Vec::new();
        if let Some(entries) = parsed.value.get("parameter").and_then(Value::as_array) {
            ord_by_emitted.resize(entries.len(), None);
            let mut upload_ord = 0usize;
            for (emitted, entry) in entries.iter().enumerate() {
                if is_upload_entry(entry) {
                    ord_by_emitted[emitted] = Some(upload_ord);
                    upload_ord += 1;
                }
            }
        }
        parsed
            .digested
            .into_iter()
            .filter_map(|(position, range, merged)| {
                let upload_ord = ord_by_emitted.get(position).copied().flatten()?;
                Some((upload_ord, merged, range))
            })
            .collect()
    };

    #[cfg(test)]
    PLACEHOLDERS.fetch_add(known.len(), std::sync::atomic::Ordering::Relaxed);
    catalog.count_index_hits(known.len());
    Ok(Prepared {
        value: Some(parsed.value),
        known,
        pending_fresh,
        read,
        body: body.clone(),
        deferred_tx: parsed.deferred_tx,
        resource_param_indices: parsed.resource_param_indices,
    })
}

/// `decode` of a body `prepare_fast` read.
pub(super) fn decode_prepared(
    prepared: Prepared,
    query: &[(String, String)],
    headers: &HeaderMap,
    operation: &str,
) -> Result<(Value, Uploads), Error> {
    let Prepared {
        value,
        known,
        pending_fresh,
        read,
        body,
        deferred_tx,
        resource_param_indices,
    } = prepared;
    let mut skipped: Vec<usize> = deferred_tx.iter().map(|d| d.param_index).collect();
    skipped.sort_unstable();
    let payload =
        super::params::parameters_of_with_skipped(query, headers, value, operation, &skipped)?;
    Ok((
        payload,
        Uploads {
            known,
            fresh: Vec::new(),
            pending_fresh,
            read,
            body,
            deferred_tx,
            resource_param_indices,
        },
    ))
}

/// The uploads of `texts` whose text is one a session bound and whose index the catalog has
/// (by their position in `texts`); each a hit of the upload index when `counted`.
fn recognised(catalog: &Catalog, texts: &[[u8; 32]], counted: bool) -> Vec<(usize, Known)> {
    let mut known: Vec<(usize, Known)> = Vec::new();
    let mut memo = lock_unpoison(&KNOWN);
    for (n, text) in texts.iter().enumerate() {
        if let Some(entry) = memo.get(text)
            && let Some(merged) = entry.merged
        {
            let index = if counted {
                catalog.cached_index(merged.0)
            } else {
                catalog.uncounted_index(merged.0)
            };
            if let Some(index) = index {
                known.push((n, Known { index, merged }));
            }
        }
    }
    known
}

/// The body with the text of each upload of `known` replaced by its placeholder.
fn shorten(body: &[u8], ranges: &[(usize, Range<usize>)], known: &[(usize, Known)]) -> Vec<u8> {
    let mut shortened = Vec::with_capacity(body.len());
    let mut at = 0;
    for (k, (n, _)) in known.iter().enumerate() {
        let range = &ranges[*n].1;
        shortened.extend_from_slice(&body[at..range.start]);
        shortened.extend_from_slice(placeholder(k).to_string().as_bytes());
        at = range.end;
    }
    shortened.extend_from_slice(&body[at..]);
    shortened
}

/// The parameters whose large resources are recognised by their text.
pub(super) fn uploaded(name: &Value) -> bool {
    name == "tx-resource" || name == "valueSet"
}

/// `decode_parameters`, with each upload of `ranges` (`duplicates::Scan::uploads`) whose text
/// is recognised read as a placeholder. Any doubt (the body does not parse with them, or they
/// are not where they were put) reads the body in full.
pub(super) fn decode(
    catalog: &Catalog,
    query: &[(String, String)],
    headers: &HeaderMap,
    body: Bytes,
    operation: &str,
    ranges: &[(usize, Range<usize>)],
) -> Result<(Value, Uploads), Error> {
    if ranges.is_empty() || ranges.iter().any(|(_, r)| r.end > body.len()) {
        return Ok((
            decode_parameters(query, headers, body, operation)?,
            Uploads::default(),
        ));
    }
    let texts: Vec<[u8; 32]> = ranges
        .iter()
        .map(|(_, range)| Sha256::digest(&body[range.clone()]).into())
        .collect();
    let known = recognised(catalog, &texts, true);
    if !known.is_empty() {
        let shortened = shorten(&body, ranges, &known);
        #[cfg(test)]
        PLACEHOLDERS.fetch_add(known.len(), std::sync::atomic::Ordering::Relaxed);
        if let Ok(payload) = decode_parameters(query, headers, Bytes::from(shortened), operation)
            && known.iter().enumerate().all(|(k, (n, _))| {
                let entry = &payload["parameter"][ranges[*n].0];
                uploaded(&entry["name"]) && placeholder_number(&entry["resource"]) == Some(k)
            })
        {
            return Ok((
                payload,
                Uploads {
                    known: known.into_iter().map(|(_, k)| k).collect(),
                    ..Uploads::default()
                },
            ));
        }
    }
    Ok((
        decode_parameters(query, headers, body, operation)?,
        Uploads::default(),
    ))
}

/// Replaces each placeholder with the resource (a request that reads its uploads itself).
pub(super) fn restore(payload: &mut Value, known: &[Known]) {
    if known.is_empty() {
        return;
    }
    if let Some(entries) = payload.get_mut("parameter").and_then(Value::as_array_mut) {
        for entry in entries.iter_mut().filter(|e| e["name"] == "tx-resource") {
            if let Some(n) = placeholder_number(&entry["resource"])
                && let Some(k) = known.get(n)
            {
                entry["resource"] = k.index.resource_with_concepts().into_owned();
            }
        }
    }
}

/// A request without a session: each resource its view indexes (`indexes_parameter`) of a
/// `tx-resource`, `valueSet` or `conceptMap` is indexed as it was read, taken from the
/// request (no copy), and the request reads it through a placeholder naming that index
/// (`supplied`, after those already there), as a session's uploads are read; `with_params`
/// would otherwise index a copy of it. A large upload `prepare` read in full, still as read,
/// is indexed with the digest written as it was read (no second serialisation).
/// (A `codeSystem` is left where it is: a code system's validation reads its url there.)
pub(super) fn index_read(
    catalog: &Catalog,
    payload: &mut Value,
    read: &Uploads,
    supplied: &mut Vec<Arc<Indexed>>,
) {
    let Some(entries) = payload.get_mut("parameter").and_then(Value::as_array_mut) else {
        return;
    };
    let mut upload_ord = 0usize;
    for entry in entries.iter_mut() {
        let name = match fhirsmith_next::parameter_name(entry) {
            Some("tx-resource") => "tx-resource",
            Some("valueSet") => "valueSet",
            _ => continue,
        };
        let Some(resource) = entry.get_mut("resource") else {
            continue;
        };
        let ord = upload_ord;
        upload_ord += 1;
        if let Some(((digest, bytes), _)) = read.read_at(ord, resource) {
            let resource = std::mem::replace(resource, placeholder(supplied.len()));
            supplied.push(catalog.index_stored(digest, bytes, resource));
        } else if resource.is_object()
            && placeholder_number(resource).is_none()
            && indexes_parameter(name, resource)
        {
            let resource = std::mem::replace(resource, placeholder(supplied.len()));
            supplied.push(catalog.index_owned(resource));
        }
    }
}

/// Builds a demand-driven `LazyExtra` layer for a sessionless request with deferred
/// `tx-resource` entries, merging `uploaded.deferred_tx` with any non-deferred resource
/// parameters (`tx-resource`, `valueSet`, `codeSystem`, `conceptMap`) in `payload["parameter"]`
/// in their exact original parameter order.
/// Large/inline `valueSet` and `conceptMap` entries are moved (no copy) into `supplied` and
/// replaced by `placeholder(n)` in `payload`, just as `index_read` does.
/// With `resolve` (an instance read) it also gives the layer of all four resource parameters,
/// `codeSystem` too, that finds the instance (`with_params` indexes them all), holding the
/// same entries (each read once for both).
pub(super) fn build_lazy_extra(
    catalog: &Catalog,
    payload: &mut Value,
    uploaded: &Uploads,
    supplied: &mut Vec<Arc<Indexed>>,
    include_code_system: bool,
    resolve: bool,
) -> Option<(fhirsmith_next::LazyExtra, Option<fhirsmith_next::LazyExtra>)> {
    if uploaded.deferred_tx.is_empty() {
        return None;
    }
    // (each with whether it is a `codeSystem` parameter)
    let mut payload_resources: Vec<(usize, (bool, fhirsmith_next::LazyEntry))> = Vec::new();
    if let Some(entries) = payload.get_mut("parameter").and_then(Value::as_array_mut) {
        let mut res_pos = 0usize;
        let mut upload_ord = 0usize;
        for entry in entries.iter_mut() {
            let name = match fhirsmith_next::parameter_name(entry) {
                Some("tx-resource") => "tx-resource",
                Some("valueSet") => "valueSet",
                Some("codeSystem") => "codeSystem",
                Some("conceptMap") => "conceptMap",
                _ => continue,
            };
            let Some(resource) = entry.get_mut("resource") else {
                continue;
            };
            let my_upload_ord = matches!(name, "tx-resource" | "valueSet").then(|| {
                let ord = upload_ord;
                upload_ord += 1;
                ord
            });
            let orig_idx = uploaded
                .resource_param_indices
                .get(res_pos)
                .copied()
                .unwrap_or(usize::MAX);
            res_pos += 1;

            let code_system = name == "codeSystem";
            if code_system && !include_code_system && !resolve {
                continue;
            }
            if let Some(slot) = placeholder_number(resource) {
                // PR `#492` (`3c62c2e5`, `tx/workers/worker.js`): sessionless `additionalResources`
                // includes primary inline resources (including `valueSet`) so import resolution
                // detects cycles cleanly as 400 `VALUESET_CIRCULAR_REFERENCE`.
                if let Some(idx) = supplied.get(slot)
                    && indexes_parameter(name, &idx.resource)
                {
                    payload_resources.push((
                        orig_idx,
                        (
                            code_system,
                            fhirsmith_next::LazyEntry::from_indexed(idx.clone()),
                        ),
                    ));
                }
                continue;
            }
            if !resource.is_object() || !indexes_parameter(name, resource) {
                continue;
            }
            if name == "codeSystem" {
                // Keep `codeSystem` in place (CodeSystem/$validate-code reads its url there).
                payload_resources.push((
                    orig_idx,
                    (
                        true,
                        fhirsmith_next::LazyEntry::from_value(resource.clone()),
                    ),
                ));
            } else {
                let idx = if let Some(((digest, bytes), _)) =
                    my_upload_ord.and_then(|ord| uploaded.read_at(ord, resource))
                {
                    let taken = std::mem::replace(resource, placeholder(supplied.len()));
                    catalog.index_stored(digest, bytes, taken)
                } else {
                    let taken = std::mem::replace(resource, placeholder(supplied.len()));
                    catalog.index_owned(taken)
                };
                supplied.push(idx.clone());
                payload_resources.push((
                    orig_idx,
                    (false, fhirsmith_next::LazyEntry::from_indexed(idx)),
                ));
            }
        }
    }

    // Merge `uploaded.deferred_tx` and `payload_resources` in exact original `param_index` order.
    // collect skipped `example`/`not-present` `tx-resource` CodeSystems `(url, version, content)`:
    // `View::listed_versions` lists them as known but unusable (worker.js listVersions)
    let mut unindexed_cs: Vec<fhirsmith_next::UnindexedCs> = Vec::new();
    let mut seen_unindexed: std::collections::HashSet<fhirsmith_next::UnindexedCs> =
        std::collections::HashSet::new();
    let mut record_unindexed = |d: &fhirsmith_next::json_parse::DeferredTx| {
        if d.meta.kind_str(&uploaded.body) == Some("CodeSystem")
            && let Some(url) = d.meta.url_str(&uploaded.body)
        {
            let ver = d.meta.version_str(&uploaded.body).unwrap_or("").to_owned();
            let content = d.meta.content_str(&uploaded.body).unwrap_or("").to_owned();
            let pair = (url.to_owned(), ver, content);
            if seen_unindexed.insert(pair.clone()) {
                unindexed_cs.push(pair);
            }
        }
    };
    let mut deferred = |d: &fhirsmith_next::json_parse::DeferredTx| {
        if !d.meta.is_indexable_tx_resource(&uploaded.body) {
            record_unindexed(d);
            return None;
        }
        match d.known_slot {
            Some(slot) => uploaded
                .known
                .get(slot)
                .map(|k| fhirsmith_next::LazyEntry::from_indexed(k.index.clone())),
            None => Some(fhirsmith_next::LazyEntry::from_raw(
                d.range.clone(),
                d.meta.clone(),
            )),
        }
    };
    let mut merged: Vec<(bool, std::rc::Rc<fhirsmith_next::LazyEntry>)> =
        Vec::with_capacity(uploaded.deferred_tx.len() + payload_resources.len());
    let mut def_iter = uploaded.deferred_tx.iter().peekable();
    let mut pay_iter = payload_resources.into_iter().peekable();
    loop {
        match (def_iter.peek(), pay_iter.peek()) {
            (Some(d), Some((p_idx, _))) if d.param_index <= *p_idx => {
                let d = def_iter.next().unwrap();
                if let Some(entry) = deferred(d) {
                    merged.push((false, std::rc::Rc::new(entry)));
                }
            }
            (_, Some(_)) => {
                let (_, (code_system, entry)) = pay_iter.next().unwrap();
                merged.push((code_system, std::rc::Rc::new(entry)));
            }
            (Some(_), None) => {
                let d = def_iter.next().unwrap();
                if let Some(entry) = deferred(d) {
                    merged.push((false, std::rc::Rc::new(entry)));
                }
            }
            (None, None) => break,
        }
    }
    let request = fhirsmith_next::LazyExtra::shared(
        catalog,
        uploaded.body.clone(),
        merged
            .iter()
            .filter(|(code_system, _)| include_code_system || !code_system)
            .map(|(_, entry)| entry.clone())
            .collect(),
    )
    .with_unindexed_cs(unindexed_cs.clone());
    let instance = (resolve && !include_code_system).then(|| {
        fhirsmith_next::LazyExtra::shared(
            catalog,
            uploaded.body.clone(),
            merged.into_iter().map(|(_, entry)| entry).collect(),
        )
        .with_unindexed_cs(unindexed_cs)
    });
    Some((request, instance))
}

/// Refuse any inline `CodeSystem` (`tx-resource`, `valueSet`, `codeSystem`, and in
/// `$batch-validate-code`, nested `validation` Parameters) that this server supports itself
/// (FHIRsmith `TerminologyWorker.refuseSpecialCodeSystem`, `05a916c9`). Checks deferred
/// `tx-resource` metadata without constructing `Value` and preserves original parameter order.
pub(super) fn refuse_special_code_systems(
    catalog: &Catalog,
    payload: &Value,
    uploaded: &Uploads,
    batch: bool,
) -> Result<(), Error> {
    let resolve = |raw: &Value| {
        placeholder_number(raw)
            .and_then(|slot| uploaded.known.get(slot))
            .map(|k| &k.index.resource)
    };
    if uploaded.deferred_tx.is_empty() {
        return catalog
            .refuse_special_in_params(payload, batch, resolve)
            .map_err(Error::from);
    }
    let check_value = |raw: &Value| -> Result<(), Error> {
        let res = resolve(raw).unwrap_or(raw);
        catalog
            .refuse_special_code_system(
                res["resourceType"].as_str().unwrap_or(""),
                res.get("url").and_then(Value::as_str),
                res.get("version").and_then(Value::as_str),
            )
            .map_err(Error::from)
    };
    let check_deferred = |d: &fhirsmith_next::json_parse::DeferredTx| -> Result<(), Error> {
        catalog
            .refuse_special_code_system(
                d.meta.kind_str(&uploaded.body).unwrap_or(""),
                d.meta.url_str(&uploaded.body),
                d.meta.version_str(&uploaded.body),
            )
            .map_err(Error::from)
    };

    let mut payload_entries: Vec<(usize, &Value)> = Vec::new();
    if let Some(entries) = payload.get("parameter").and_then(Value::as_array) {
        let mut res_pos = 0usize;
        for entry in entries {
            let name = match fhirsmith_next::parameter_name(entry) {
                Some("tx-resource") => "tx-resource",
                Some("valueSet") => "valueSet",
                Some("codeSystem") => "codeSystem",
                Some("conceptMap") => "conceptMap",
                _ => continue,
            };
            let Some(resource) = entry.get("resource") else {
                continue;
            };
            let orig_idx = uploaded
                .resource_param_indices
                .get(res_pos)
                .copied()
                .unwrap_or(usize::MAX);
            res_pos += 1;
            if name != "conceptMap" {
                payload_entries.push((orig_idx, resource));
            }
        }
    }

    let mut def_iter = uploaded.deferred_tx.iter().peekable();
    let mut pay_iter = payload_entries.into_iter().peekable();
    loop {
        match (def_iter.peek(), pay_iter.peek()) {
            (Some(d), Some((p_idx, _))) if d.param_index <= *p_idx => {
                check_deferred(def_iter.next().unwrap())?;
            }
            (_, Some(_)) => {
                let (_, res) = pay_iter.next().unwrap();
                check_value(res)?;
            }
            (Some(_), None) => {
                check_deferred(def_iter.next().unwrap())?;
            }
            (None, None) => break,
        }
    }

    if batch && let Some(entries) = payload.get("parameter").and_then(Value::as_array) {
        for entry in entries {
            if fhirsmith_next::parameter_name(entry) == Some("validation")
                && let Some(nested) = entry.get("resource")
            {
                catalog
                    .refuse_special_in_params(nested, false, resolve)
                    .map_err(Error::from)?;
            }
        }
    }
    Ok(())
}

/// Fast byte-level precheck: could a deferred JSON object slice contain an unsupported
/// `"contained"` array or exceed the 100-level nesting limit?
fn deferred_slice_may_violate_shape(slice: &[u8]) -> bool {
    if slice
        .windows(b"\"contained\"".len())
        .any(|w| w == b"\"contained\"")
    {
        return true;
    }
    // Count JSON container nesting depth (ignoring string contents) to detect > 100 levels.
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escape = false;
    for &b in slice {
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > 100 {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

/// Pass 1 (`frontLoadBatch`, `tx/workers/batch-validate.js:260`): validate nesting and
/// `contained` rules across all supplied resources in a `$batch-validate-code` request
/// before mutating an unsealed session cache.
pub(super) fn check_batch_frontload(payload: &Value, uploaded: &Uploads) -> Result<(), Error> {
    for d in &uploaded.deferred_tx {
        let slice = &uploaded.body[d.range.clone()];
        if deferred_slice_may_violate_shape(slice)
            && let Ok(val) = fhirsmith_next::json_deep::from_slice::<Value>(slice)
        {
            fhirsmith_next::engine::check_supplied_resource_shape(&val).map_err(Error::from)?;
        }
    }
    let resolve = |raw: &Value| {
        placeholder_number(raw)
            .and_then(|slot| uploaded.known.get(slot))
            .map(|k| &k.index.resource)
    };
    fhirsmith_next::engine::check_batch_frontload_resources(payload, resolve).map_err(Error::from)
}

/// For sessionless or sealed `$batch-validate-code` requests whose top-level `tx-resource`
/// entries were deferred by `prepare_fast`, re-attach any deferred `tx-resource` that would
/// fail per-entry validation (special CodeSystem, `contained`, or nesting > 100) so
/// `engine::batch` emits the exact per-entry embedded `OperationOutcome`.
pub(super) fn materialize_invalid_deferred_tx(
    catalog: &Catalog,
    payload: &mut Value,
    uploaded: &Uploads,
) {
    if uploaded.deferred_tx.is_empty() {
        return;
    }
    let mut extras: Vec<Value> = Vec::new();
    for d in &uploaded.deferred_tx {
        let is_special = catalog
            .refuse_special_code_system(
                d.meta.kind_str(&uploaded.body).unwrap_or(""),
                d.meta.url_str(&uploaded.body),
                d.meta.version_str(&uploaded.body),
            )
            .is_err();
        let slice = &uploaded.body[d.range.clone()];
        if is_special || deferred_slice_may_violate_shape(slice) {
            let parsed = d
                .known_slot
                .and_then(|slot| uploaded.known.get(slot))
                .map(|k| k.index.resource.clone())
                .or_else(|| fhirsmith_next::json_deep::from_slice::<Value>(slice).ok());
            if let Some(res) = parsed {
                extras.push(serde_json::json!({"name": "tx-resource", "resource": res}));
            }
        }
    }
    if !extras.is_empty()
        && let Some(entries) = payload.get_mut("parameter").and_then(Value::as_array_mut)
    {
        entries.extend(extras);
    }
}

/// Remembers the texts of the uploads parsed in full whose resource the session bound: each
/// text by the digest of the resource parsed from that same text (`fresh`), when the session
/// holds a resource of that digest (`merged`, the uploads as the session was given them).
pub(super) fn remember(
    fresh: &[([u8; 32], crate::session::Merged)],
    merged: &[Option<crate::session::Merged>],
) {
    if fresh.is_empty() {
        return;
    }
    let mut memo = lock_unpoison(&KNOWN);
    for (text, digest) in fresh {
        if !merged.contains(&Some(*digest)) {
            continue;
        }
        if let Some(existing) = memo.get(text) {
            if existing.merged == Some(*digest) {
                continue;
            }
            let mut updated = existing.clone();
            updated.merged = Some(*digest);
            memo.insert(*text, updated);
        } else {
            memo.insert(
                *text,
                KnownEntry {
                    merged: Some(*digest),
                    meta: None,
                },
            );
        }
    }
    KNOWN_LEN.store(memo.len(), std::sync::atomic::Ordering::Relaxed);
}

/// Record validated (and optionally materialized) deferred `tx-resource` slices from a
/// sessionless request in `KNOWN` so repeat calls skip `scan_tx_resource()` and re-indexing.
pub(super) fn remember_sessionless(
    catalog: &Catalog,
    view: &fhirsmith_next::View,
    uploaded: &Uploads,
) {
    if !catalog.reuse().upload_index.enabled() || uploaded.body.is_empty() {
        return;
    }
    let materialized = view.materialized_lazy_raw_digests();
    let mut to_insert: Vec<([u8; 32], KnownEntry)> = Vec::new();
    let mut seen_ranges: std::collections::HashSet<(usize, usize)> =
        std::collections::HashSet::new();
    for (range, content_digest, meta) in materialized {
        if range.end - range.start < RAW_TX_CACHE_MIN_BYTES {
            continue;
        }
        seen_ranges.insert((range.start, range.end));
        let slice = &uploaded.body[range.clone()];
        let text_digest: [u8; 32] = Sha256::digest(slice).into();
        to_insert.push((
            text_digest,
            KnownEntry {
                merged: Some((content_digest, slice.len())),
                meta: Some(meta),
            },
        ));
    }
    for d in &uploaded.deferred_tx {
        if d.known_slot.is_some()
            || d.range.end - d.range.start < RAW_TX_CACHE_MIN_BYTES
            || seen_ranges.contains(&(d.range.start, d.range.end))
        {
            continue;
        }
        let slice = &uploaded.body[d.range.clone()];
        let text_digest: [u8; 32] = Sha256::digest(slice).into();
        to_insert.push((
            text_digest,
            KnownEntry {
                merged: None,
                meta: Some(d.meta.into_owned(&uploaded.body)),
            },
        ));
    }
    if to_insert.is_empty() {
        return;
    }
    let mut memo = lock_unpoison(&KNOWN);
    for (text_digest, entry) in to_insert {
        if let Some(existing) = memo.get(&text_digest) {
            if entry.merged.is_some() && existing.merged.is_none() {
                memo.insert(text_digest, entry);
            }
        } else {
            memo.insert(text_digest, entry);
        }
    }
    KNOWN_LEN.store(memo.len(), std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decode_byte_splicing_replaces_known_uploads_and_matches_full_parse() {
        let catalog = Catalog::load(vec![], vec![]).unwrap();
        let cs1 = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/cs/splice-alpha",
            "version": "1.0.0",
            "status": "active",
            "content": "complete",
            "concept": [
                {"code": "α1", "display": "Café résumé — α"},
                {"code": "β2", "display": "日本語 💊"}
            ]
        });
        let cs2 = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/cs/splice-beta",
            "version": "2.0.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "g1", "display": "Gamma"}]
        });
        let cs1_raw = serde_json::to_string_pretty(&cs1).unwrap();
        let cs2_raw = serde_json::to_string(&cs2).unwrap();

        // Populate catalog's upload index and `KNOWN` memo (simulating an earlier session bind).
        let d1 = fhirsmith_next::json_digest(&cs1);
        let d2 = fhirsmith_next::json_digest(&cs2);
        let _idx1 = catalog.index_stored(d1.0, d1.1, cs1.clone());
        let _idx2 = catalog.index_stored(d2.0, d2.1, cs2.clone());

        let t1: [u8; 32] = Sha256::digest(cs1_raw.as_bytes()).into();
        let t2: [u8; 32] = Sha256::digest(cs2_raw.as_bytes()).into();
        remember(&[(t1, d1), (t2, d2)], &[Some(d1), Some(d2)]);

        // Build a Parameters JSON body with whitespace + Unicode + two uploads in one request.
        let prefix = "{\"resourceType\":\"Parameters\",\"parameter\":[{\"name\":\"url\",\"valueUri\":\"http://example.org/vs\"},{\"name\":\"tx-resource\",\"resource\":";
        let middle = "},  \n {\"name\":\"valueSet\",\"resource\":";
        let suffix = "}]}";
        let mut body_str = String::new();
        body_str.push_str(prefix);
        let r1_start = body_str.len();
        body_str.push_str(&cs1_raw);
        let r1_end = body_str.len();
        body_str.push_str(middle);
        let r2_start = body_str.len();
        body_str.push_str(&cs2_raw);
        let r2_end = body_str.len();
        body_str.push_str(suffix);

        let ranges = vec![(1usize, r1_start..r1_end), (2usize, r2_start..r2_end)];
        let headers = HeaderMap::new();
        let before_placeholders = PLACEHOLDERS.load(std::sync::atomic::Ordering::Relaxed);
        let Ok((mut payload, uploads)) = decode(
            &catalog,
            &[],
            &headers,
            Bytes::from(body_str.clone()),
            "validate-code",
            &ranges,
        ) else {
            panic!("spliced decode should succeed");
        };
        let after_placeholders = PLACEHOLDERS.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            after_placeholders >= before_placeholders + 2,
            "expected PLACEHOLDERS to increment by 2"
        );
        assert_eq!(uploads.known.len(), 2);
        assert_eq!(
            placeholder_number(&payload["parameter"][1]["resource"]),
            Some(0)
        );
        assert_eq!(
            placeholder_number(&payload["parameter"][2]["resource"]),
            Some(1)
        );

        // Restoring placeholders recovers the exact CodeSystem resource.
        restore(&mut payload, &uploads.known);
        assert_eq!(payload["parameter"][1]["resource"]["url"], cs1["url"]);
        assert_eq!(
            payload["parameter"][1]["resource"]["concept"][0]["display"],
            "Café résumé — α"
        );

        // Out-of-bounds range falls back cleanly to full parse with zero placeholders.
        let bad_ranges = vec![(1usize, 0..body_str.len() + 10)];
        let Ok((full_payload, full_uploads)) = decode(
            &catalog,
            &[],
            &headers,
            Bytes::from(body_str),
            "validate-code",
            &bad_ranges,
        ) else {
            panic!("fallback decode should succeed");
        };
        assert!(full_uploads.known.is_empty());
        assert_eq!(full_payload["parameter"][1]["resource"], cs1);
        assert_eq!(full_payload["parameter"][2]["resource"], cs2);
    }
}
