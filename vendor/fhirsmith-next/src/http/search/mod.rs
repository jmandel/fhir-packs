//! A search of one resource type, as FHIRsmith's search worker answers it
//! (tx/workers/search.js): the parameters it reads, the matching each provider does
//! (code systems in memory, value sets and concept maps in their SQLite databases:
//! tx/vs/vs-database.js and tx/cm/cm-database.js `_buildSearchQuery`), the sort, the
//! page and the Bundle with its links.
mod query;

use query::{
    ALLOWED, INDEXED, SORT_FIELDS, TAG_SYSTEM, code_system_criteria, code_system_matches, column,
    database_matches, js_number, js_slice, js_string, matches_content, summary_elements,
};
pub(in crate::http) use query::{
    Param, decode_uri_component, grouped, is_integer, like, parse_int, posted_search_parameters,
    version_search_matches,
};

use super::Error;
use axum::body::{Body, Bytes};
use fhirsmith_next::{Hit, View, id_order, release::Release};
use serde_json::{Value, json};
use std::collections::VecDeque;

/// Sort `hits` (stable) by `key` compared with `compare`. When every hit is an installed
/// row and there are more than a few, by the rows' positions in that order, made once per
/// catalog (`View::rest_order`, under `name`, which must name everything `key` and `compare`
/// depend on); otherwise each key is made once per hit, not once per comparison. (The two
/// give one order: rows that compare equal share a position.)
fn sort_hits<'a, K>(
    view: &View,
    kind: &str,
    name: &str,
    hits: &mut Vec<Hit<'a>>,
    key: impl Fn(&Hit<'_>) -> K,
    compare: impl Fn(&K, &K) -> std::cmp::Ordering,
) {
    // (a few hits are sorted as they are: the order of every row is made on first use)
    const FEW: usize = 64;
    if hits.len() > FEW && hits.iter().all(|hit| hit.row().is_some()) {
        let positions = view.rest_order(kind, name, |all| {
            let keys: Vec<K> = all.iter().map(&key).collect();
            let mut sorted: Vec<usize> = (0..keys.len()).collect();
            sorted.sort_by(|&a, &b| compare(&keys[a], &keys[b]));
            // rows that compare equal share a position, so the sort keeps their order
            let mut positions = vec![0; keys.len()];
            for (n, pair) in sorted.windows(2).enumerate() {
                let tied = compare(&keys[pair[0]], &keys[pair[1]]).is_eq();
                positions[pair[1]] = if tied {
                    positions[pair[0]]
                } else {
                    n as u32 + 1
                };
            }
            positions
        });
        hits.sort_by_key(|hit| positions[hit.row().expect("every hit is a row")]);
        return;
    }
    let mut keyed: Vec<_> = std::mem::take(hits)
        .into_iter()
        .map(|hit| {
            let k = key(&hit);
            (hit, k)
        })
        .collect();
    keyed.sort_by(|a, b| compare(&a.1, &b.1));
    *hits = keyed.into_iter().map(|(hit, _)| hit).collect();
}

const CHUNK_BYTES: usize = 64 * 1024;
const SUBSETTED_TAG_ENTRY: &[u8] =
    br#"{"system":"http://terminology.hl7.org/CodeSystem/v3-ObservationValue","code":"SUBSETTED"}"#;
const SUBSETTED_META: &[u8] = br#"{"tag":[{"system":"http://terminology.hl7.org/CodeSystem/v3-ObservationValue","code":"SUBSETTED"}]}"#;

/// Streamed searchset Bundle body: fixed-size chunks, reporting exact `Content-Length` via
/// `size_hint`.
pub(super) struct ChunkedBody {
    chunks: VecDeque<Bytes>,
    remaining: usize,
}

impl ChunkedBody {
    pub(super) fn into_body(mut self) -> Body {
        match self.chunks.len() {
            0 => Body::empty(),
            1 => Body::from(self.chunks.pop_front().expect("checked len == 1")),
            _ => Body::new(self),
        }
    }

    pub(super) fn into_vec(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.remaining);
        for chunk in self.chunks {
            out.extend_from_slice(&chunk);
        }
        out
    }
}

impl hyper::body::Body for ChunkedBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Ready(self.chunks.pop_front().map(|chunk| {
            self.remaining -= chunk.len();
            Ok(hyper::body::Frame::data(chunk))
        }))
    }

    fn is_end_stream(&self) -> bool {
        self.chunks.is_empty()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact(self.remaining as u64)
    }
}

struct ChunkedBuf {
    chunks: VecDeque<Bytes>,
    buf: Vec<u8>,
    total: usize,
}

impl ChunkedBuf {
    fn new(cap: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            buf: Vec::with_capacity(cap),
            total: 0,
        }
    }

    #[inline]
    fn maybe_flush(&mut self) {
        if self.buf.len() >= CHUNK_BYTES {
            let chunk = Bytes::from(std::mem::replace(
                &mut self.buf,
                Vec::with_capacity(CHUNK_BYTES),
            ));
            self.total += chunk.len();
            self.chunks.push_back(chunk);
        }
    }

    fn finish(mut self) -> ChunkedBody {
        if !self.buf.is_empty() {
            let chunk = Bytes::from(self.buf);
            self.total += chunk.len();
            self.chunks.push_back(chunk);
        }
        ChunkedBody {
            chunks: self.chunks,
            remaining: self.total,
        }
    }
}

/// Source of page entries to stream into a searchset Bundle: either installed row indices
/// (fast path when `rest_has_extra()` is false) or general `Hit`s (when request-local
/// resources are present).
enum PageSource<'a, 'v> {
    Installed(&'a [u32]),
    Hits(&'a [Hit<'v>]),
}

impl PageSource<'_, '_> {
    fn is_empty(&self) -> bool {
        match self {
            Self::Installed(rows) => rows.is_empty(),
            Self::Hits(hits) => hits.is_empty(),
        }
    }
}

struct BundleSpec<'a> {
    kind: &'a str,
    path: &'a str,
    params: &'a [(String, Param)],
    base_url: &'a str,
    release: Release,
    columns_only: bool,
    elements: Option<&'a [String]>,
    total_mode: Option<&'a str>,
    offset: f64,
    count: f64,
    total: usize,
}

#[inline]
fn finish_entry(out: &mut ChunkedBuf, resource_start: usize, kind: &str, release: Release) {
    if release == Release::R4 && kind == "ValueSet" {
        convert_r4_valueset_bytes(&mut out.buf, resource_start);
    } else if release == Release::R3 {
        convert_r3_resource_bytes(&mut out.buf, resource_start);
    }
    out.buf
        .extend_from_slice(b",\"search\":{\"mode\":\"match\"}}");
    out.maybe_flush();
}

/// Unified Bundle streaming writer shared by both the fast installed-only path and the
/// general `rest_has_extra` path.
fn stream_search_bundle(
    view: &View,
    spec: &BundleSpec<'_>,
    page: PageSource<'_, '_>,
) -> ChunkedBody {
    let mut out = ChunkedBuf::new(if spec.elements.is_none() && !page.is_empty() {
        CHUNK_BYTES
    } else {
        4096
    });
    write_bundle_header_and_links(
        &mut out.buf,
        spec.params,
        spec.base_url,
        spec.path,
        spec.offset,
        spec.count,
        spec.total,
    );
    if !page.is_empty() || !spec.release.is_legacy() {
        out.buf.extend_from_slice(b",\"entry\":[");
        let full_url_prefix = format!("{}/{}/", spec.base_url, spec.kind);
        let mut first = true;
        if let Some(elements) = spec.elements {
            let unique = deduplicate_elements(elements);
            let needs_whole = elements
                .iter()
                .any(|e| matches!(e.as_str(), "concept" | "compose" | "expansion"));
            match page {
                PageSource::Installed(page_rows) => {
                    view.rest_stream_installed_projected(
                        spec.kind,
                        page_rows,
                        spec.columns_only,
                        needs_whole,
                        |id, resource| {
                            write_entry_prefix(&mut out.buf, &mut first, &full_url_prefix, id);
                            let resource_start = out.buf.len();
                            write_filtered_elements(
                                &mut out.buf,
                                resource,
                                id,
                                &unique,
                                spec.columns_only,
                            );
                            finish_entry(&mut out, resource_start, spec.kind, spec.release);
                        },
                    );
                }
                PageSource::Hits(hits) => {
                    for hit in hits {
                        write_entry_prefix(&mut out.buf, &mut first, &full_url_prefix, &hit.id);
                        let resource_start = out.buf.len();
                        view.rest_with_hit_resource(hit, spec.columns_only, needs_whole, |res| {
                            write_filtered_elements(
                                &mut out.buf,
                                res,
                                &hit.id,
                                &unique,
                                spec.columns_only,
                            );
                        });
                        finish_entry(&mut out, resource_start, spec.kind, spec.release);
                    }
                }
            }
        } else {
            match page {
                PageSource::Installed(page_rows) => {
                    let mut ctx = (&mut out, 0usize);
                    view.rest_stream_installed_listed(
                        spec.kind,
                        page_rows,
                        &mut ctx,
                        |(out, _)| &mut out.buf,
                        |(out, resource_start), id| {
                            write_entry_prefix(&mut out.buf, &mut first, &full_url_prefix, id);
                            *resource_start = out.buf.len();
                        },
                        |(out, resource_start)| {
                            finish_entry(out, *resource_start, spec.kind, spec.release);
                        },
                    );
                }
                PageSource::Hits(hits) => {
                    for hit in hits {
                        write_entry_prefix(&mut out.buf, &mut first, &full_url_prefix, &hit.id);
                        let resource_start = out.buf.len();
                        view.rest_write_listed_hit(hit, &mut out.buf);
                        finish_entry(&mut out, resource_start, spec.kind, spec.release);
                    }
                }
            }
        }
        out.buf.push(b']');
    }
    write_bundle_footer(&mut out.buf, spec.total_mode, spec.total);
    out.finish()
}

/// A search's Bundle streamed directly into JSON chunks without building an intermediate
/// `Value` tree or double-buffering spliced stored resources.
pub(super) fn search_body(
    view: &View,
    kind: &str,
    path: &str,
    params: &[(String, Param)],
    base_url: &str,
    release: Release,
) -> Result<ChunkedBody, Error> {
    let get = |name: &str| params.iter().find(|(n, _)| n == name).map(|(_, p)| p);
    let offset = get("_offset")
        .and_then(Param::first_text)
        .and_then(parse_int)
        .filter(|n| *n != 0.0)
        .unwrap_or(0.0)
        .max(0.0);
    let summary = get("_summary")
        .and_then(Param::first_str)
        .unwrap_or("false");
    let total_mode = get("_total").and_then(Param::first_text);
    let elements: Option<Vec<String>> = match summary {
        "true" => Some(summary_elements(kind)),
        "text" => Some(
            ["resourceType", "id", "meta", "text"]
                .map(str::to_owned)
                .to_vec(),
        ),
        "data" => None,
        _ => match get("_elements").and_then(Param::joined_text) {
            Some(raw) => Some(
                decode_uri_component(&raw)?
                    .split(',')
                    .map(|e| e.trim().to_owned())
                    .collect(),
            ),
            None => None,
        },
    };
    let count_only = summary == "count";
    let count: f64 = if count_only {
        0.0
    } else {
        let asked = match get("_count").and_then(Param::first_text) {
            Some(v) if is_integer(v) => parse_int(v).unwrap_or(0.0),
            _ => 1000.0,
        };
        asked.min(if elements.is_some() { 2000.0 } else { 200.0 })
    };
    let sort = get("_sort")
        .and_then(Param::first)
        .filter(|item| !item.is_empty_string())
        .map_or(Some("id"), |item| item.as_str_exact())
        .filter(|field| SORT_FIELDS.contains(field));

    // PR `#492` (`9b9a3f94`): extract allowed non-`_` search parameters, expanding repeated
    // params / JSON arrays into separate AND-ed string criteria and rejecting non-primitive
    // values (objects / nested arrays) with 400 `TX_SEARCH_PARAM_NOT_PRIMITIVE`.
    let mut matched: Vec<(String, String)> = Vec::new();
    for (name, p) in params {
        if name.starts_with('_') || !ALLOWED.contains(&name.as_str()) {
            continue;
        }
        for item in p.iter_non_empty() {
            if !item.is_primitive() {
                return Err(Error::new(
                    400,
                    "invalid",
                    format!("Search parameter '{name}' must have a primitive value"),
                )
                .with_message_id("TX_SEARCH_PARAM_NOT_PRIMITIVE")
                .into_issue());
            }
            matched.push((name.clone(), item.text().to_owned()));
        }
    }
    let database = kind != "CodeSystem";
    // a value set or concept map search that asks only for database columns builds each
    // entry from them (vs-database.js search, canOptimize)
    let columns_only = database
        && elements
            .as_ref()
            .is_some_and(|e| !e.is_empty() && e.iter().all(|e| INDEXED.contains(&e.as_str())));
    // every provider matches `url` (and a code system search `system`) exactly: such a
    // search reads only the rows with that url
    let exact_url = matched
        .iter()
        .find(|(name, _)| name == "url" || (!database && name == "system"))
        .map(|(_, value)| value.clone());
    let id_lists: Vec<Vec<String>> = match get("_id") {
        Some(p) => p
            .iter_non_empty()
            .map(|item| item.text().split(',').map(str::to_owned).collect())
            .collect(),
        None => Vec::new(),
    };
    let source_param = database.then(|| get("source")).flatten();
    let impossible_source = matches!(source_param, Some(Param::Many(_)));
    let source_name = match source_param {
        Some(Param::One(item)) if !item.is_empty_string() => Some(item.text()),
        _ => None,
    };

    // Fast installed-only path (100% of HTTP search traffic: `self.extra.is_empty()`).
    if !view.rest_has_extra() {
        let (total, page_rows) = if impossible_source {
            (0usize, Vec::new())
        } else if matched.is_empty()
            && id_lists.is_empty()
            && source_name.is_none()
            && (count_only || (sort == Some("id") && view.rest_ids_strictly_ordered(kind)))
        {
            // O(1) total and direct range slice without scanning or sorting the table!
            let total = view.rest_unfiltered_installed_count(kind, false);
            let page_rows = if count_only {
                Vec::new()
            } else {
                let range = js_slice(total, offset, offset + count);
                view.rest_unfiltered_installed_slice(kind, false, range)
            };
            (total, page_rows)
        } else {
            let mut rows = if database {
                let narrowed: Vec<_> = if kind != "ConceptMap" {
                    matched
                        .iter()
                        .filter(|(name, value)| {
                            matches_content(name) && !value.contains(['%', '_'])
                        })
                        .filter_map(|(_, value)| view.rest_text_candidates(kind, value))
                        .collect()
                } else {
                    Vec::new()
                };
                let criteria_ref: Vec<(&str, &str)> = matched
                    .iter()
                    .map(|(n, v)| (n.as_str(), v.as_str()))
                    .collect();
                view.rest_match_database(
                    kind,
                    !matched.is_empty(),
                    exact_url.as_deref(),
                    &id_lists,
                    source_name,
                    &narrowed,
                    &criteria_ref,
                    version_search_matches,
                    like,
                )
            } else {
                let criteria = code_system_criteria(&matched);
                let criteria_ref: Vec<(&str, bool, &str)> = criteria
                    .iter()
                    .map(|(name, wanted)| (*name, true, wanted.as_str()))
                    .collect();
                view.rest_match_code_systems(
                    !matched.is_empty(),
                    exact_url.as_deref(),
                    &id_lists,
                    &criteria_ref,
                    version_search_matches,
                )
            };
            let total = rows.len();
            let page_rows = if count_only || rows.is_empty() {
                Vec::new()
            } else {
                view.rest_sort_installed(kind, sort, columns_only, elements.as_deref(), &mut rows);
                let range = js_slice(total, offset, offset + count);
                rows[range].to_vec()
            };
            (total, page_rows)
        };

        if count_only {
            return Ok(count_only_body(total));
        }

        let spec = BundleSpec {
            kind,
            path,
            params,
            base_url,
            release,
            columns_only,
            elements: elements.as_deref(),
            total_mode,
            offset,
            count,
            total,
        };
        return Ok(stream_search_bundle(
            view,
            &spec,
            PageSource::Installed(&page_rows),
        ));
    }

    // General path when `self.extra` carries request-local resources.
    // a value set search for a text: the installed rows the catalog's text index
    // leaves (it only narrows; each is still matched)
    let narrowed: Vec<_> = if database && kind != "ConceptMap" {
        matched
            .iter()
            .filter(|(name, value)| matches_content(name) && !value.contains(['%', '_']))
            .filter_map(|(_, value)| view.rest_text_candidates(kind, value))
            .collect()
    } else {
        Vec::new()
    };
    let criteria = code_system_criteria(&matched);
    let mut hits: Vec<Hit<'_>> = view
        // the VSAC provider lists nothing for a search without a criterion
        // (vs-vsac.js searchValueSets)
        .rest_hits(kind, !matched.is_empty(), exact_url.as_deref())
        .into_iter()
        .filter(|hit| {
            hit.row()
                .is_none_or(|row| narrowed.iter().all(|rows| rows.contains(row)))
        })
        .filter(|hit| {
            if database {
                database_matches(kind, hit, &matched)
            } else {
                code_system_matches(hit.resource, &criteria, hit.id.starts_with("x-"))
            }
        })
        .collect();
    if let Some(source) = source_param {
        hits.retain(|hit| {
            matches!(source, Param::One(item) if !item.is_empty_string()
                && view.rest_source_package(hit) == Some(item.text()))
        });
    }
    if !id_lists.is_empty() {
        hits.retain(|hit| id_lists.iter().all(|ids| ids.contains(&hit.id)));
    }
    // the order the providers list them in, then the sort (stable): a package's
    // resources come in the order of their files (`<type>-<id>.json`, as a package
    // index lists them: String.localeCompare), a database's rows by url (ORDER BY v.url)
    let order = id_order();
    let file = |hit: &Hit<'_>| {
        let authored = hit.resource["id"].as_str().unwrap_or(&hit.id);
        format!("{authored}.json")
    };
    sort_hits(
        view,
        kind,
        "listed",
        &mut hits,
        |hit| {
            let url = if database {
                hit.resource["url"].as_str().unwrap_or("").to_owned()
            } else {
                String::new()
            };
            (hit.listed.0, url, file(hit))
        },
        |a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| order(&a.2, &b.2))
        },
    );
    if let Some(field) = sort {
        let selected = |name: &str| {
            !columns_only
                || name == "id"
                || elements
                    .as_ref()
                    .is_some_and(|e| e.iter().any(|e| e == name))
        };
        let key = |hit: &Hit<'_>, name: &str| -> String {
            if name == "id" {
                hit.id.clone()
            } else if selected(name) {
                match &hit.resource[name] {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    Value::Bool(false) => String::new(),
                    other => js_string(other),
                }
            } else {
                String::new()
            }
        };
        let (first, second) = if field == "vurl" {
            ("url", "version")
        } else {
            (field, "")
        };
        // the order's name: the sort and which of its fields are selected
        let name = format!(
            "{field} {} {}",
            selected(first),
            !second.is_empty() && selected(second)
        );
        sort_hits(
            view,
            kind,
            &name,
            &mut hits,
            |hit| {
                let second = if second.is_empty() {
                    String::new()
                } else {
                    key(hit, second)
                };
                (key(hit, first), second)
            },
            |a, b| order(&a.0, &b.0).then_with(|| order(&a.1, &b.1)),
        );
    }
    let total = hits.len();
    if count_only {
        return Ok(count_only_body(total));
    }
    let range = js_slice(total, offset, offset + count);
    let page = &hits[range];
    let spec = BundleSpec {
        kind,
        path,
        params,
        base_url,
        release,
        columns_only,
        elements: elements.as_deref(),
        total_mode,
        offset,
        count,
        total,
    };
    Ok(stream_search_bundle(view, &spec, PageSource::Hits(page)))
}

fn convert_r4_valueset_bytes(buf: &mut Vec<u8>, start: usize) {
    if !fhirsmith_next::release::valueset_bytes_may_need_r4_conversion(&buf[start..]) {
        return;
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(&buf[start..]) else {
        return;
    };
    if fhirsmith_next::release::valueset_from_r5(&mut value) {
        buf.truncate(start);
        serde_json::to_writer(&mut *buf, &value).expect("JSON is serializable");
    }
}

fn convert_r3_resource_bytes(buf: &mut Vec<u8>, start: usize) {
    let Ok(mut value) = serde_json::from_slice::<Value>(&buf[start..]) else {
        return;
    };
    if fhirsmith_next::release::resource_from_r5(&mut value, Release::R3) {
        buf.truncate(start);
        serde_json::to_writer(&mut *buf, &value).expect("JSON is serializable");
    }
}

fn count_only_body(total: usize) -> ChunkedBody {
    let mut out = ChunkedBuf::new(64);
    out.buf
        .extend_from_slice(b"{\"resourceType\":\"Bundle\",\"type\":\"searchset\",\"total\":");
    use std::io::Write;
    write!(out.buf, "{total}").expect("writing to Vec cannot fail");
    out.buf.push(b'}');
    out.finish()
}

fn write_bundle_header_and_links(
    out: &mut Vec<u8>,
    params: &[(String, Param)],
    base_url: &str,
    path: &str,
    offset: f64,
    count: f64,
    total: usize,
) {
    out.extend_from_slice(b"{\"resourceType\":\"Bundle\",\"type\":\"searchset\",\"link\":[");
    // Pre-encode kept parameters once instead of re-encoding them for every link.
    // PR `#492` (`9b9a3f94`): preserve repeated parameters via `append_pair` without comma-joining.
    let mut kept_serializer = form_urlencoded::Serializer::new(String::new());
    for (name, p) in params {
        if name == "_offset" {
            continue;
        }
        for item in p.iter_non_empty() {
            kept_serializer.append_pair(name, item.text());
        }
    }
    let kept_query = kept_serializer.finish();
    let mut url_buf = String::with_capacity(base_url.len() + path.len() + kept_query.len() + 32);
    let mut first = true;
    let mut write_link = |relation: &str, link_offset: f64| {
        if !first {
            out.push(b',');
        }
        first = false;
        url_buf.clear();
        url_buf.push_str(base_url);
        url_buf.push_str(path);
        url_buf.push('?');
        if !kept_query.is_empty() {
            url_buf.push_str(&kept_query);
            url_buf.push('&');
        }
        url_buf.push_str("_offset=");
        url_buf.push_str(&js_number(link_offset));
        out.extend_from_slice(b"{\"relation\":\"");
        out.extend_from_slice(relation.as_bytes());
        out.extend_from_slice(b"\",\"url\":");
        serde_json::to_writer(&mut *out, &url_buf).expect("string is serializable");
        out.push(b'}');
    };
    let n = total as f64;
    write_link("self", offset);
    write_link("first", 0.0);
    if offset > 0.0 {
        write_link("previous", (offset - count).max(0.0));
    }
    if offset + count < n {
        write_link("next", offset + count);
    }
    let last = ((n - 1.0) / count).floor() * count;
    write_link(
        "last",
        if last.is_nan() {
            f64::NAN
        } else {
            last.max(0.0)
        },
    );
    out.push(b']');
}

fn write_bundle_footer(out: &mut Vec<u8>, total_mode: Option<&str>, total: usize) {
    if total_mode != Some("none") {
        out.extend_from_slice(b",\"total\":");
        use std::io::Write;
        write!(out, "{total}").expect("writing to Vec cannot fail");
    }
    out.push(b'}');
}

#[inline]
fn write_entry_prefix(out: &mut Vec<u8>, first: &mut bool, full_url_prefix: &str, id: &str) {
    if !*first {
        out.push(b',');
    }
    *first = false;
    out.extend_from_slice(b"{\"fullUrl\":");
    // Avoid allocating a String when prefix and id need no JSON escaping (standard URLs/IDs).
    if full_url_prefix
        .bytes()
        .chain(id.bytes())
        .all(|b| b >= 0x20 && b != b'"' && b != b'\\')
    {
        out.push(b'"');
        out.extend_from_slice(full_url_prefix.as_bytes());
        out.extend_from_slice(id.as_bytes());
        out.push(b'"');
    } else {
        let full_url = format!("{full_url_prefix}{id}");
        serde_json::to_writer(&mut *out, &full_url).expect("string is serializable");
    }
    out.extend_from_slice(b",\"resource\":");
}

/// Deduplicate `_elements` preserving first occurrence order and skipping `"resourceType"` /
/// `"id"` (which are always written first in fixed positions).
fn deduplicate_elements(elements: &[String]) -> Vec<&str> {
    let mut out = Vec::with_capacity(elements.len().min(64));
    if elements.len() <= 16 {
        for e in elements {
            let s = e.as_str();
            if s != "resourceType" && s != "id" && !out.contains(&s) {
                out.push(s);
            }
        }
    } else {
        let mut seen = std::collections::HashSet::with_capacity(elements.len());
        for e in elements {
            let s = e.as_str();
            if s != "resourceType" && s != "id" && seen.insert(s) {
                out.push(s);
            }
        }
    }
    out
}

/// tx/workers/search.js filterElements streamed directly into JSON bytes without allocating
/// an intermediate `Map` or cloning element `Value`s: `resourceType`, `id`, the elements
/// asked for, and `meta` with the SUBSETTED tag.
fn write_filtered_elements(
    out: &mut Vec<u8>,
    resource: &Value,
    id: &str,
    unique_elements: &[&str],
    columns_only: bool,
) {
    out.extend_from_slice(b"{\"resourceType\":");
    serde_json::to_writer(&mut *out, &resource["resourceType"]).expect("JSON is serializable");
    out.extend_from_slice(b",\"id\":");
    serde_json::to_writer(&mut *out, id).expect("string is serializable");
    let mut wrote_meta = false;
    for &element in unique_elements {
        if columns_only {
            if let Some(text) = column(resource, element) {
                out.push(b',');
                serde_json::to_writer(&mut *out, element).expect("string is serializable");
                out.push(b':');
                serde_json::to_writer(&mut *out, text).expect("string is serializable");
            }
        } else if let Some(value) = resource.get(element) {
            if element == "meta" {
                wrote_meta = true;
                out.extend_from_slice(b",\"meta\":");
                write_subsetted_meta(out, value);
            } else {
                out.push(b',');
                serde_json::to_writer(&mut *out, element).expect("string is serializable");
                out.push(b':');
                serde_json::to_writer(&mut *out, value).expect("JSON is serializable");
            }
        }
    }
    if !wrote_meta {
        out.extend_from_slice(b",\"meta\":");
        out.extend_from_slice(SUBSETTED_META);
    }
    out.push(b'}');
}

fn write_subsetted_meta(out: &mut Vec<u8>, value: &Value) {
    let Some(map) = value.as_object() else {
        out.extend_from_slice(SUBSETTED_META);
        return;
    };
    if !map.contains_key("tag") {
        out.push(b'{');
        let mut first = true;
        for (k, v) in map {
            if !first {
                out.push(b',');
            }
            first = false;
            serde_json::to_writer(&mut *out, k).expect("string is serializable");
            out.push(b':');
            serde_json::to_writer(&mut *out, v).expect("JSON is serializable");
        }
        if !first {
            out.push(b',');
        }
        out.extend_from_slice(b"\"tag\":[");
        out.extend_from_slice(SUBSETTED_TAG_ENTRY);
        out.extend_from_slice(b"]}");
        return;
    }
    let mut meta = map.clone();
    let mut tags = match meta.remove("tag") {
        Some(Value::Array(tags)) => tags,
        _ => Vec::new(),
    };
    tags.push(json!({"system": TAG_SYSTEM, "code": "SUBSETTED"}));
    meta.insert("tag".into(), tags.into());
    serde_json::to_writer(&mut *out, &meta).expect("JSON is serializable");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_matches_as_sqlite() {
        assert!(like("Administrative Gender", "%gender%"));
        assert!(like("abc", "a_c"));
        assert!(!like("abc", "%d%"));
        assert!(like("", "%%"));
    }

    #[test]
    fn a_substring_pattern_matches_as_the_general_one() {
        // the general matcher, without the substring path
        let general = |text: &str, pattern: &str| like(text, &format!("{pattern}%%"));
        let texts = [
            "Administrative Gender",
            "",
            "GENDER",
            "Gênder çà",
            "x\"Ab\"y",
            "naïve ÉTUDE",
            "a%b_c",
        ];
        let literals = [
            "gender", "Gender", "", "ê", "ÉTUDE", "étude", "\"ab\"", "b_c", ".*", "(", "%",
        ];
        for text in texts {
            for literal in literals {
                let pattern = format!("%{literal}%");
                assert_eq!(
                    like(text, &pattern),
                    general(text, &pattern),
                    "{text:?} {pattern:?}"
                );
            }
        }
    }

    #[test]
    fn numbers_as_javascript() {
        assert_eq!(parse_int("  12abc"), Some(12.0));
        assert_eq!(parse_int("0x10"), Some(16.0));
        assert_eq!(parse_int("abc"), None);
        assert!(is_integer("-1") && !is_integer("007") && !is_integer("1e3"));
        assert_eq!(js_number(f64::NAN), "NaN");
    }

    #[test]
    fn version_search_as_fhirsmith() {
        assert!(version_search_matches("4.0", Some("4.0"), None));
        assert!(!version_search_matches("4.0", Some("4.0.1"), None));
        assert!(version_search_matches("4.0.x", Some("4.0.1"), None));
        assert!(!version_search_matches("2019", Some("20190101"), None));
        assert!(version_search_matches("2.8", Some("2.83"), Some("alpha")));
    }

    #[test]
    fn write_filtered_elements_matches_map_projection_byte_for_byte() {
        fn reference(
            resource: &Value,
            id: &str,
            elements: &[String],
            columns_only: bool,
        ) -> String {
            let mut out = serde_json::Map::new();
            out.insert("resourceType".into(), resource["resourceType"].clone());
            out.insert("id".into(), resource["id"].clone());
            for element in elements {
                let value = &resource[element.as_str()];
                if columns_only {
                    if let Some(text) = column(resource, element) {
                        out.insert(element.clone(), text.into());
                    }
                } else if !value.is_null() || resource.get(element.as_str()).is_some() {
                    out.insert(element.clone(), value.clone());
                }
            }
            let mut meta = match out.get("meta") {
                Some(Value::Object(meta)) if !columns_only => meta.clone(),
                _ => serde_json::Map::new(),
            };
            let mut tags = match meta.remove("tag") {
                Some(Value::Array(tags)) => tags,
                _ => Vec::new(),
            };
            tags.push(json!({"system": TAG_SYSTEM, "code": "SUBSETTED"}));
            meta.insert("tag".into(), tags.into());
            out.insert("meta".into(), meta.into());
            let mut val = Value::Object(out);
            val["id"] = id.into();
            val.to_string()
        }

        let resources = [
            json!({"resourceType":"CodeSystem","id":"a","url":"http://ex/1","name":"One"}),
            json!({"resourceType":"CodeSystem","id":"b","meta":{"profile":["p1"]},"url":"http://ex/2","experimental":false,"title":null}),
            json!({"resourceType":"ValueSet","id":"c","meta":{"versionId":"1","tag":[{"code":"x"}],"lastUpdated":"2020-01-01"},"url":"http://ex/3","name":""}),
            json!({"resourceType":"ValueSet","id":"d","meta":"not-an-object","url":"http://ex/4"}),
        ];
        let element_sets = [
            vec!["meta", "url", "version", "name", "title", "experimental"],
            vec!["url", "name", "url", "id", "resourceType"],
            vec!["url", "name"],
            vec!["meta", "url", "meta"],
        ];
        for r in &resources {
            for elems in &element_sets {
                let elems: Vec<String> = elems.iter().map(|s| (*s).to_owned()).collect();
                let unique = deduplicate_elements(&elems);
                for columns_only in [false, true] {
                    if columns_only && !elems.iter().all(|e| INDEXED.contains(&e.as_str())) {
                        continue;
                    }
                    let mut buf = Vec::new();
                    write_filtered_elements(&mut buf, r, "spaced-id", &unique, columns_only);
                    assert_eq!(
                        String::from_utf8(buf).unwrap(),
                        reference(r, "spaced-id", &elems, columns_only),
                        "{r} {elems:?} {columns_only}"
                    );
                }
            }
        }
    }
}
