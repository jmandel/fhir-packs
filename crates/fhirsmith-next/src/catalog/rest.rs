//! Logical IDs address a single canonical release inside its resource type.
//! Keep the installed mapping immutable and resolve request-local shadows separately.
use super::rest_text::{RowSet, TextIndex};
use super::*;

fn shared_collator() -> Option<&'static icu_collator::CollatorBorrowed<'static>> {
    static COLLATOR: std::sync::LazyLock<Option<icu_collator::CollatorBorrowed<'static>>> =
        std::sync::LazyLock::new(|| {
            icu_collator::Collator::try_new(Default::default(), Default::default()).ok()
        });
    COLLATOR.as_ref()
}

/// The order a search lists resources in: by id, as FHIRsmith's default `_sort=id`
/// compares them (tx/workers/search.js sortResults, String.localeCompare - the
/// default collation, so `1-v3-...` sorts before `core-...` and case is a tie-break).
pub fn id_order() -> impl Fn(&str, &str) -> std::cmp::Ordering {
    let collator = shared_collator();
    move |a, b| match collator {
        Some(collator) => collator.compare(a, b),
        None => a.cmp(b),
    }
}

/// A key per id whose byte order is `id_order` (the collator's sort key; the id's bytes
/// without a collator), to sort many ids by keys made once each.
pub fn id_sort_key() -> impl Fn(&str) -> Vec<u8> {
    let collator = shared_collator();
    move |id| match collator {
        Some(collator) => {
            let mut key = Vec::new();
            let Ok(()) = collator.write_sort_key_to(id, &mut key);
            key
        }
        None => id.as_bytes().to_vec(),
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

fn claim_id(r: &Value, used: impl Fn(&str) -> bool, reserved: impl Fn(&str) -> bool) -> String {
    let authored = field(r, "id");
    if valid_id(authored) && !used(authored) {
        return authored.to_owned();
    }
    let version = field(r, "version");
    if !version.is_empty() && valid_id(authored) {
        let scoped = format!("{authored}-{version}");
        if valid_id(&scoped) && !reserved(&scoped) && !used(&scoped) {
            return scoped;
        }
    }
    let seed = (field(r, "resourceType"), Indexed::binding_key(r), version);
    for nonce in 0u64.. {
        let digest = Sha256::digest(serde_json::to_vec(&(&seed, nonce)).unwrap());
        let id = format!("x-resource-{:.32}", format!("{digest:x}"));
        if !reserved(&id) && !used(&id) {
            return id;
        }
    }
    unreachable!()
}

enum Body {
    Installed(Arc<Indexed>),
    Provider(Value),
    /// A bundled table's placeholder, listed beside a loaded resource for its system,
    /// and the body a read of it returns.
    Factory {
        listed: Value,
        read: Value,
    },
}
impl Body {
    fn resource(&self) -> &Value {
        match self {
            Self::Installed(index) => &index.resource,
            Self::Provider(meta) | Self::Factory { listed: meta, .. } => meta,
        }
    }
    /// The body a client reads (`reading`) or a search lists: the projection of
    /// `resource()`, or of a factory's read body, with any expansion rows held as
    /// text put back.
    fn projected(&self, project: &mut impl FnMut(&Value) -> Value, reading: bool) -> Value {
        let mut value = match self {
            Self::Factory { read, .. } if reading => project(read),
            // A supplement held in a store keeps only its metadata in memory, an installed
            // value set its compose as text.
            Self::Installed(index) => project(&rest_body(index).resource_with_concepts()),
            _ => project(self.resource()),
        };
        if let Self::Installed(index) = self {
            index.restore_stored_contains(&mut value);
        }
        value
    }
    /// `projected` with no projection: the body as a search lists it, taken without a
    /// copy where it is read back from a store.
    fn listed(&self) -> Value {
        let mut value = match self {
            Self::Installed(index) => rest_body(index).resource_with_concepts().into_owned(),
            _ => self.resource().clone(),
        };
        if let Self::Installed(index) = self {
            index.restore_stored_contains(&mut value);
        }
        value
    }
    /// The JSON text a search matches text in (`Hit::text`).
    fn text(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Installed(index) => index.definition_text(),
            _ => serde_json::to_string(self.resource())
                .unwrap_or_default()
                .into(),
        }
    }
}

/// A slice inside `SearchColumns::arena`, or `Span::NONE` when absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    start: u32,
    len: u32,
}

impl Span {
    const NONE: Self = Self {
        start: u32::MAX,
        len: 0,
    };

    #[inline]
    fn new(start: u32, len: u32) -> Self {
        Self { start, len }
    }

    #[inline]
    fn is_none(self) -> bool {
        self.start == u32::MAX
    }
}

/// Columnar (structure-of-arrays) searchable metadata for a `RestTable`, built lazily once
/// per table in `OnceLock` into a single contiguous string arena so searches never walk
/// `serde_json::Value` trees or allocate per candidate row.
struct SearchColumns {
    arena: Box<str>,
    url: Box<[Span]>,
    /// Unicode lowercase for CodeSystem, ASCII lowercase for ValueSet/ConceptMap.
    url_lower: Box<[Span]>,
    version: Box<[Span]>,
    version_algorithm: Box<[Span]>,
    name_lower: Box<[Span]>,
    title_lower: Box<[Span]>,
    description_lower: Box<[Span]>,
    status_lower: Box<[Span]>,
    publisher_lower: Box<[Span]>,
    date_lower: Box<[Span]>,
    // CodeSystem-only columns (empty slices for ValueSet/ConceptMap):
    content_lower: Box<[Span]>,
    supplements_lower: Box<[Span]>,
    /// Pre-lowercased JS `title + description` (`"nan"` when both are absent/null).
    text_combined_lower: Box<[Span]>,
    jurisdiction_ranges: Box<[(u32, u32)]>,
    jurisdiction_spans: Box<[Span]>,
    placeholder: Box<[bool]>,
}

impl SearchColumns {
    #[inline]
    fn get(&self, span: Span) -> Option<&str> {
        if span.is_none() {
            None
        } else {
            let start = span.start as usize;
            let end = start + span.len as usize;
            Some(&self.arena[start..end])
        }
    }

    #[inline]
    fn jurisdictions(&self, row: usize) -> impl Iterator<Item = &str> + '_ {
        let (start, end) = self.jurisdiction_ranges[row];
        self.jurisdiction_spans[start as usize..end as usize]
            .iter()
            .filter_map(|&span| self.get(span))
    }

    fn build(rows: &[Row], is_code_system: bool) -> Self {
        let n = rows.len();
        let mut arena = String::with_capacity(n * 96);
        let mut intern: hashbrown::HashTable<Span> = hashbrown::HashTable::new();
        let hasher = std::hash::RandomState::new();

        let mut url = Vec::with_capacity(n);
        let mut url_lower = Vec::with_capacity(n);
        let mut version = Vec::with_capacity(n);
        let mut version_algorithm = Vec::with_capacity(n);
        let mut name_lower = Vec::with_capacity(n);
        let mut title_lower = Vec::with_capacity(n);
        let mut description_lower = Vec::with_capacity(n);
        let mut status_lower = Vec::with_capacity(n);
        let mut publisher_lower = Vec::with_capacity(n);
        let mut date_lower = Vec::with_capacity(n);

        let mut content_lower = Vec::with_capacity(if is_code_system { n } else { 0 });
        let mut supplements_lower = Vec::with_capacity(if is_code_system { n } else { 0 });
        let mut text_combined_lower = Vec::with_capacity(if is_code_system { n } else { 0 });
        let mut jurisdiction_ranges = Vec::with_capacity(if is_code_system { n } else { 0 });
        let mut jurisdiction_spans = Vec::new();
        let mut placeholder = Vec::with_capacity(if is_code_system { n } else { 0 });
        let mut scratch = String::new();

        for row in rows {
            let r = row.body.resource();
            // `url` and `url_lower`: preserve `None` vs `Some("")`; reuse `url`'s span when
            // already lowercase.
            if let Some(u) = r["url"].as_str() {
                let u_span = push_raw(&mut arena, u);
                url.push(u_span);
                let l_span = if is_code_system {
                    if u.bytes().all(|b| !b.is_ascii_uppercase()) && u.is_ascii() {
                        u_span
                    } else {
                        push_unicode_lower(&mut arena, u)
                    }
                } else if u.bytes().all(|b| !b.is_ascii_uppercase()) {
                    u_span
                } else {
                    push_ascii_lower(&mut arena, u)
                };
                url_lower.push(l_span);
            } else {
                url.push(Span::NONE);
                url_lower.push(Span::NONE);
            }

            // `version` and `version_algorithm` (interned — repeated across releases).
            version.push(match r["version"].as_str().filter(|s| !s.is_empty()) {
                Some(v) => push_interned(&mut arena, &mut intern, &hasher, v),
                None => Span::NONE,
            });
            version_algorithm.push(match version_algorithm_of(r) {
                Some(alg) => push_interned(&mut arena, &mut intern, &hasher, alg),
                None => Span::NONE,
            });

            if is_code_system {
                name_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["name"],
                    false,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                title_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["title"],
                    false,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                description_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["description"],
                    false,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                status_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["status"],
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                publisher_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["publisher"],
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                date_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["date"],
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                content_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["content"],
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                supplements_lower.push(push_cs_field_lower(
                    &mut arena,
                    &r["supplements"],
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));

                // `json.title + json.description`: undefined + undefined is NaN
                let title = match &r["title"] {
                    Value::Null => None,
                    v => Some(js_string_cow(v)),
                };
                let desc = match &r["description"] {
                    Value::Null => None,
                    v => Some(js_string_cow(v)),
                };
                let text_span = match (title, desc) {
                    (None, None) => push_interned(&mut arena, &mut intern, &hasher, "nan"),
                    (t, d) => {
                        scratch.clear();
                        scratch.push_str(t.as_deref().unwrap_or("undefined"));
                        scratch.push_str(d.as_deref().unwrap_or("undefined"));
                        push_unicode_lower(&mut arena, &scratch)
                    }
                };
                text_combined_lower.push(text_span);

                let j_start = jurisdiction_spans.len() as u32;
                if let Some(arr) = r["jurisdiction"].as_array() {
                    for cc in arr {
                        if let Some(codings) = cc["coding"].as_array() {
                            for coding in codings {
                                for key in ["code", "display"] {
                                    if let Some(text) =
                                        coding[key].as_str().filter(|t| !t.is_empty())
                                    {
                                        jurisdiction_spans.push(push_interned_unicode_lower(
                                            &mut arena,
                                            &mut intern,
                                            &hasher,
                                            text,
                                            &mut scratch,
                                        ));
                                    }
                                }
                            }
                        }
                        if let Some(text) = cc["text"].as_str().filter(|t| !t.is_empty()) {
                            jurisdiction_spans.push(push_interned_unicode_lower(
                                &mut arena,
                                &mut intern,
                                &hasher,
                                text,
                                &mut scratch,
                            ));
                        }
                    }
                }
                let j_end = jurisdiction_spans.len() as u32;
                jurisdiction_ranges.push((j_start, j_end));
                placeholder.push(row.id.starts_with("x-"));
            } else {
                name_lower.push(push_db_col_lower(
                    &mut arena,
                    r,
                    "name",
                    false,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                title_lower.push(push_db_col_lower(
                    &mut arena,
                    r,
                    "title",
                    false,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                description_lower.push(push_db_col_lower(
                    &mut arena,
                    r,
                    "description",
                    false,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                status_lower.push(push_db_col_lower(
                    &mut arena,
                    r,
                    "status",
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                publisher_lower.push(push_db_col_lower(
                    &mut arena,
                    r,
                    "publisher",
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
                date_lower.push(push_db_col_lower(
                    &mut arena,
                    r,
                    "date",
                    true,
                    &mut intern,
                    &hasher,
                    &mut scratch,
                ));
            }
        }

        Self {
            arena: arena.into_boxed_str(),
            url: url.into_boxed_slice(),
            url_lower: url_lower.into_boxed_slice(),
            version: version.into_boxed_slice(),
            version_algorithm: version_algorithm.into_boxed_slice(),
            name_lower: name_lower.into_boxed_slice(),
            title_lower: title_lower.into_boxed_slice(),
            description_lower: description_lower.into_boxed_slice(),
            status_lower: status_lower.into_boxed_slice(),
            publisher_lower: publisher_lower.into_boxed_slice(),
            date_lower: date_lower.into_boxed_slice(),
            content_lower: content_lower.into_boxed_slice(),
            supplements_lower: supplements_lower.into_boxed_slice(),
            text_combined_lower: text_combined_lower.into_boxed_slice(),
            jurisdiction_ranges: jurisdiction_ranges.into_boxed_slice(),
            jurisdiction_spans: jurisdiction_spans.into_boxed_slice(),
            placeholder: placeholder.into_boxed_slice(),
        }
    }
}

fn version_algorithm_of(json: &Value) -> Option<&str> {
    json["versionAlgorithmCoding"]["code"]
        .as_str()
        .filter(|code| !code.is_empty())
        .or_else(|| {
            json["versionAlgorithmString"]
                .as_str()
                .filter(|s| !s.is_empty())
        })
}

fn js_string_cow(value: &Value) -> std::borrow::Cow<'_, str> {
    match value {
        Value::String(text) => std::borrow::Cow::Borrowed(text.as_str()),
        _ => std::borrow::Cow::Owned(js_string_value(value)),
    }
}

/// JavaScript's `String(value)` of a JSON value (mirrors `search.rs::js_string`).
fn js_string_value(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string_value(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
    }
}

fn push_raw(arena: &mut String, s: &str) -> Span {
    let start = arena.len() as u32;
    arena.push_str(s);
    Span::new(start, s.len() as u32)
}

fn push_ascii_lower(arena: &mut String, s: &str) -> Span {
    let start = arena.len() as u32;
    arena.reserve(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_uppercase() {
            arena.push((bytes[i] + 32) as char);
            i += 1;
        } else {
            let run = i;
            i += 1;
            while i < bytes.len() && !bytes[i].is_ascii_uppercase() {
                i += 1;
            }
            arena.push_str(&s[run..i]);
        }
    }
    Span::new(start, (arena.len() as u32) - start)
}

fn push_unicode_lower(arena: &mut String, s: &str) -> Span {
    if s.is_ascii() {
        push_ascii_lower(arena, s)
    } else {
        let lower = s.to_lowercase();
        push_raw(arena, &lower)
    }
}

fn push_interned(
    arena: &mut String,
    intern: &mut hashbrown::HashTable<Span>,
    hasher: &std::hash::RandomState,
    s: &str,
) -> Span {
    let hash = std::hash::BuildHasher::hash_one(hasher, s);
    if let Some(&span) = intern.find(hash, |&sp| {
        &arena[sp.start as usize..sp.start as usize + sp.len as usize] == s
    }) {
        return span;
    }
    let span = push_raw(arena, s);
    intern.insert_unique(hash, span, |&sp| {
        std::hash::BuildHasher::hash_one(
            hasher,
            &arena[sp.start as usize..sp.start as usize + sp.len as usize],
        )
    });
    span
}

fn push_interned_unicode_lower(
    arena: &mut String,
    intern: &mut hashbrown::HashTable<Span>,
    hasher: &std::hash::RandomState,
    s: &str,
    scratch: &mut String,
) -> Span {
    scratch.clear();
    if s.is_ascii() {
        push_ascii_lower(scratch, s);
    } else {
        scratch.push_str(&s.to_lowercase());
    }
    push_interned(arena, intern, hasher, scratch)
}

fn push_cs_field_lower(
    arena: &mut String,
    val: &Value,
    should_intern: bool,
    intern: &mut hashbrown::HashTable<Span>,
    hasher: &std::hash::RandomState,
    scratch: &mut String,
) -> Span {
    if val.is_null() {
        return Span::NONE;
    }
    let text = js_string_cow(val);
    if should_intern {
        push_interned_unicode_lower(arena, intern, hasher, &text, scratch)
    } else {
        push_unicode_lower(arena, &text)
    }
}

fn push_db_col_lower(
    arena: &mut String,
    r: &Value,
    name: &str,
    should_intern: bool,
    intern: &mut hashbrown::HashTable<Span>,
    hasher: &std::hash::RandomState,
    scratch: &mut String,
) -> Span {
    let Some(text) = r[name].as_str().filter(|t| !t.is_empty()) else {
        return Span::NONE;
    };
    if should_intern {
        scratch.clear();
        push_ascii_lower(scratch, text);
        push_interned(arena, intern, hasher, scratch)
    } else {
        push_ascii_lower(arena, text)
    }
}

/// Write `value` as compact JSON directly into `out`, setting its top-level `"id"` to `id`
/// in place (or last if absent), without cloning `value`.
fn write_value_with_id(out: &mut Vec<u8>, value: &Value, id: &str) {
    let Some(map) = value.as_object() else {
        serde_json::to_writer(&mut *out, value).expect("JSON is serializable");
        return;
    };
    out.push(b'{');
    let mut first = true;
    let mut saw_id = false;
    for (k, v) in map {
        if !first {
            out.push(b',');
        }
        first = false;
        serde_json::to_writer(&mut *out, k).expect("string is serializable");
        out.push(b':');
        if k == "id" {
            saw_id = true;
            serde_json::to_writer(&mut *out, id).expect("string is serializable");
        } else {
            serde_json::to_writer(&mut *out, v).expect("JSON is serializable");
        }
    }
    if !saw_id {
        if !first {
            out.push(b',');
        }
        out.extend_from_slice(b"\"id\":");
        serde_json::to_writer(&mut *out, id).expect("string is serializable");
    }
    out.push(b'}');
}

/// Compact `text` directly into `out` with top-level `"id"` set to `id` (matching
/// `crate::json_text::compact_with_id` byte-for-byte), using a single reusable key stack
/// across nested objects. False when the text cannot be read this way (`out` is then left
/// at its initial length).
fn compact_with_id_into(text: &str, id: &str, out: &mut Vec<u8>) -> bool {
    let start_out = out.len();
    let bytes = text.as_bytes();
    let at = skip_json_space(bytes, 0);
    if bytes.get(at) != Some(&b'{') {
        return false;
    }
    let mut writer = CompactWriter {
        text,
        bytes,
        out,
        id,
        names: Vec::with_capacity(16),
    };
    let Some(end) = writer.object(at, true) else {
        writer.out.truncate(start_out);
        return false;
    };
    if skip_json_space(bytes, end) != bytes.len() {
        writer.out.truncate(start_out);
        return false;
    }
    true
}

#[inline]
fn skip_json_space(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n' | b'\r') {
        at += 1;
    }
    at
}

struct CompactWriter<'a, 'b> {
    text: &'a str,
    bytes: &'a [u8],
    out: &'b mut Vec<u8>,
    id: &'a str,
    names: Vec<std::borrow::Cow<'a, str>>,
}

impl<'a> CompactWriter<'a, '_> {
    #[inline]
    fn skip_ws(&mut self, at: usize) -> usize {
        skip_json_space(self.bytes, at)
    }

    fn value(&mut self, at: usize) -> Option<usize> {
        let at = self.skip_ws(at);
        match *self.bytes.get(at)? {
            b'{' => self.object(at, false),
            b'[' => self.array(at),
            b'"' => self.string(at).map(|(end, _)| end),
            b't' => self.literal(at, b"true"),
            b'f' => self.literal(at, b"false"),
            b'n' => self.literal(at, b"null"),
            b'-' | b'0'..=b'9' => self.number(at),
            _ => None,
        }
    }

    fn literal(&mut self, at: usize, word: &[u8]) -> Option<usize> {
        self.bytes[at..].starts_with(word).then(|| {
            self.out.extend_from_slice(word);
            at + word.len()
        })
    }

    fn number(&mut self, at: usize) -> Option<usize> {
        let mut end = at;
        while end < self.bytes.len()
            && matches!(
                self.bytes[end],
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
            )
        {
            end += 1;
        }
        let token = &self.text[at..end];
        let digits = token.strip_prefix('-').unwrap_or(token);
        let plain = !digits.is_empty()
            && digits.len() <= 18
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits == "0" || !digits.starts_with('0'))
            && token != "-0";
        if plain {
            self.out.extend_from_slice(token.as_bytes());
        } else {
            let number: serde_json::Number = serde_json::from_str(token).ok()?;
            use std::io::Write;
            write!(self.out, "{number}").expect("writing to Vec cannot fail");
        }
        Some(end)
    }

    fn string(&mut self, at: usize) -> Option<(usize, std::borrow::Cow<'a, str>)> {
        let mut end = at + 1;
        let mut escaped = false;
        loop {
            match *self.bytes.get(end)? {
                b'"' => break,
                b'\\' => {
                    escaped = true;
                    end += 2;
                }
                0..=0x1f => return None,
                _ => end += 1,
            }
        }
        if escaped {
            let raw = &self.text[at..=end];
            let read: String = serde_json::from_str(raw).ok()?;
            serde_json::to_writer(&mut *self.out, &read).expect("string is serializable");
            Some((end + 1, read.into()))
        } else {
            self.out.extend_from_slice(&self.bytes[at..=end]);
            Some((end + 1, self.text[at + 1..end].into()))
        }
    }

    fn array(&mut self, at: usize) -> Option<usize> {
        self.out.push(b'[');
        let mut at = self.skip_ws(at + 1);
        if self.bytes.get(at) == Some(&b']') {
            self.out.push(b']');
            return Some(at + 1);
        }
        loop {
            let next = self.value(at)?;
            at = self.skip_ws(next);
            match *self.bytes.get(at)? {
                b',' => {
                    self.out.push(b',');
                    at += 1;
                }
                b']' => {
                    self.out.push(b']');
                    return Some(at + 1);
                }
                _ => return None,
            }
        }
    }

    fn object(&mut self, at: usize, top: bool) -> Option<usize> {
        let base = self.names.len();
        let res = self.object_inner(at, top, base);
        self.names.truncate(base);
        res
    }

    fn object_inner(&mut self, at: usize, top: bool, base: usize) -> Option<usize> {
        let mut many: Option<HashSet<std::borrow::Cow<'a, str>>> = None;
        let mut has_id = false;
        self.out.push(b'{');
        let mut at = self.skip_ws(at + 1);
        let mut first = true;
        if self.bytes.get(at) != Some(&b'}') {
            loop {
                if self.bytes.get(at) != Some(&b'"') {
                    return None;
                }
                if !first {
                    self.out.push(b',');
                }
                first = false;
                let (end, name) = self.string(at)?;
                let is_id = top && name == "id";
                if let Some(set) = &mut many {
                    if !set.insert(name) {
                        return None;
                    }
                } else {
                    if self.names[base..].contains(&name) {
                        return None;
                    }
                    self.names.push(name);
                    if self.names.len() - base > 12 {
                        many = Some(self.names.drain(base..).collect());
                    }
                }
                at = self.skip_ws(end);
                if self.bytes.get(at) != Some(&b':') {
                    return None;
                }
                self.out.push(b':');
                if is_id {
                    has_id = true;
                    let mark = self.out.len();
                    at = self.value(at + 1)?;
                    self.out.truncate(mark);
                    serde_json::to_writer(&mut *self.out, self.id).expect("string is serializable");
                } else {
                    at = self.value(at + 1)?;
                }
                at = self.skip_ws(at);
                match *self.bytes.get(at)? {
                    b',' => at = self.skip_ws(at + 1),
                    b'}' => break,
                    _ => return None,
                }
            }
        }
        if top && !has_id {
            if !first {
                self.out.push(b',');
            }
            self.out.extend_from_slice(b"\"id\":");
            serde_json::to_writer(&mut *self.out, self.id).expect("string is serializable");
        }
        self.out.push(b'}');
        Some(at + 1)
    }
}

/// Bounded LRU cache budget for pre-compacted listed JSON bytes of installed REST rows
/// (per `RestTable`). Unread resources consume 0 bytes; tiny resources below
/// `REST_JSON_CACHE_MIN_BYTES` skip the cache so search listings of small resources cannot
/// evict large CodeSystems/ValueSets.
const REST_JSON_CACHE_MAX_ENTRIES: usize = 64;
const REST_JSON_CACHE_MAX_BYTES: usize = 64 << 20;
const REST_JSON_CACHE_MAX_ENTRY_BYTES: usize = 32 << 20;
const REST_JSON_CACHE_MIN_BYTES: usize = 4 << 10;

struct Row {
    id: String,
    body: Body,
    /// See `IdSpace::vsac`.
    searched_only: bool,
    /// Where FHIRsmith's providers list the row before a search sorts it: the position
    /// of its source among the sources (the first row it loaded), then its own position.
    listed: (usize, usize),
}
pub(super) struct RestTable {
    rows: Vec<Row>,
    is_code_system: bool,
    /// True when every consecutive pair of installed rows has strictly increasing `id_order`
    /// sort keys (so `_sort=id` on installed rows needs no sorting at all).
    ids_strictly_ordered: bool,
    /// Columnar searchable metadata, built lazily on first filtered search.
    columns: std::sync::OnceLock<SearchColumns>,
    /// Each row's position in an order a search sorts by, by the order's name
    /// (`View::rest_order`), and the rows' text index (`View::rest_text_candidates`):
    /// made on the first search that needs them.
    orders: Mutex<HashMap<String, Arc<[u32]>>>,
    text: std::sync::OnceLock<TextIndex>,
    /// Pre-compacted listed JSON bytes for large installed rows, keyed by row index.
    listed_json_cache: Mutex<crate::cache::ByteBoundedLru<usize, Arc<[u8]>>>,
    /// How many rows are `searched_only`.
    searched_only: usize,
    by_id: HashMap<String, usize>,
    by_url: HashMap<String, Vec<usize>>,
    by_identity: HashMap<(String, String), Vec<usize>>,
}

impl Default for RestTable {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            is_code_system: false,
            ids_strictly_ordered: false,
            columns: std::sync::OnceLock::new(),
            orders: Mutex::new(HashMap::new()),
            text: std::sync::OnceLock::new(),
            listed_json_cache: Mutex::new(
                crate::cache::ByteBoundedLru::new(
                    REST_JSON_CACHE_MAX_ENTRIES,
                    REST_JSON_CACHE_MAX_BYTES,
                )
                .with_max_entry_bytes(REST_JSON_CACHE_MAX_ENTRY_BYTES),
            ),
            searched_only: 0,
            by_id: HashMap::new(),
            by_url: HashMap::new(),
            by_identity: HashMap::new(),
        }
    }
}

impl RestTable {
    fn search_columns(&self) -> &SearchColumns {
        self.columns
            .get_or_init(|| SearchColumns::build(&self.rows, self.is_code_system))
    }
}

/// The id FHIRsmith serves a loaded resource under: the id space of its source, a '-',
/// and the id it has in the source (tx/library/resource-ids.js applyIdPrefix).
fn spaced_id(space: &IdSpace, r: &Value) -> Option<String> {
    let authored = field(r, "id");
    if !authored.is_empty() {
        Some(format!("{}-{authored}", space.space))
    } else if r["resourceType"] == "CodeSystem" {
        Some(format!("{}-{}", space.space, space.position))
    } else {
        None
    }
}

pub(super) fn tables(
    installed: &[Arc<Indexed>],
    editions: &[Source],
    yields_to_tho: &HashSet<usize>,
    id_spaces: &HashMap<usize, IdSpace>,
) -> HashMap<String, RestTable> {
    let mut by_kind: HashMap<String, Vec<Body>> = HashMap::new();
    for body in installed
        .iter()
        .filter(|index| index.resource["resourceType"] != "ValueSet")
        // The bundled tables are FHIRsmith's code system factories: they are listed
        // and read as CodeSystem/x-<factory id> (see `factory_metadata`), not as a
        // loaded resource.
        .filter(|index| !is_builtin(index))
        // FHIRsmith does not read by id, find by search or list a FHIR core package
        // value set or concept map whose URL hl7.terminology also provides
        // (tx/vs/vs-package.js keepPinnedOnly, tx/cm/cm-package.js). The core copy of a
        // code system stays listed under its own version (tx/workers/search.js
        // searchCodeSystemResources walks every url|version entry); one with no
        // version has no such entry and is not listed.
        .filter(|index| {
            (index.resource["resourceType"] == "CodeSystem"
                && index.resource["version"].is_string())
                || !yields_to_tho.contains(&(Arc::as_ptr(index) as usize))
        })
        .cloned()
        .map(Body::Installed)
        .chain({
            let mut providers: Vec<Body> = factory_metadata()
                .into_iter()
                .map(|(listed, read)| Body::Factory { listed, read })
                .chain(
                    [UCUM, MIME, LANG, URI, HGVS].map(|system| Body::Provider(proc_meta(system))),
                )
                .chain(
                    editions
                        .iter()
                        .map(|edition| Body::Provider(edition.meta.clone())),
                )
                .collect();
            // Match FHIRsmith's `tx.fhir.org.yml` internal provider registration order so ties
            // in `_sort=version` (e.g. versionless providers) list in the same order as JS.
            providers.sort_by_key(|body| match field(body.resource(), "id") {
                "x-languages" => 0,
                "x-countries" => 1,
                "x-currencies" => 2,
                "x-areas" => 3,
                "x-mimetypes" => 4,
                "x-us-states" => 5,
                "x-urls" => 6,
                "x-hgvs" => 7,
                "x-ucum" => 8,
                _ => 9,
            });
            providers
        })
    {
        by_kind
            .entry(field(body.resource(), "resourceType").to_owned())
            .or_default()
            .push(body);
    }
    by_kind
        .into_iter()
        .map(|(kind, bodies)| {
            let index = table(&kind, bodies, id_spaces);
            (kind, index)
        })
        .collect()
}

/// Necessary condition for a `ValueSet` with `authored` id to receive logical id `target`
/// (assuming `!target.starts_with("x-resource-")`): either `authored == target` (`claim_id`
/// step 1), `target` starts with `{authored}-` (`claim_id` step 2), or `target` ends with
/// `-{authored}` (`spaced_id`). Empty `authored` can only emit `x-resource-...`.
#[inline]
fn can_emit_id(authored: &str, target: &str) -> bool {
    let a = authored.as_bytes();
    let t = target.as_bytes();
    if a.is_empty() || a.len() > t.len() {
        return false;
    }
    if a.len() == t.len() {
        return a == t;
    }
    if t.len() > a.len() + 1 && t[a.len()] == b'-' && &t[..a.len()] == a {
        return true;
    }
    t[t.len() - a.len() - 1] == b'-' && &t[t.len() - a.len()..] == a
}

/// Whether `claim_id` steps 1 or 2 (`authored` or `{authored}-{version}`) could emit a
/// non-`x-resource-` `target` for resource `r` (mirrors `claim_id`'s `valid_id` checks).
#[inline]
fn could_claim_non_x_id(r: &Value, authored: &str, target: &str) -> bool {
    if !valid_id(authored) {
        return false;
    }
    if authored == target {
        return true;
    }
    if target.len() > authored.len() + 1
        && target.as_bytes()[authored.len()] == b'-'
        && target.as_bytes()[..authored.len()] == *authored.as_bytes()
    {
        let version = field(r, "version");
        return !version.is_empty() && &target[authored.len() + 1..] == version && valid_id(target);
    }
    false
}

/// Fast O(#hyphens) check against an already-populated `Catalog::value_set_ids` set: a
/// non-`x-resource-` ValueSet logical id can only exist if `target` itself or a
/// hyphen-delimited prefix/suffix of `target` is some installed ValueSet's authored `id`.
fn may_exist_in_authored_ids(ids: &HashSet<String>, target: &str) -> bool {
    if ids.contains(target) {
        return true;
    }
    for (pos, _) in target.match_indices('-') {
        if (pos > 0 && ids.contains(&target[..pos]))
            || (pos + 1 < target.len() && ids.contains(&target[pos + 1..]))
        {
            return true;
        }
    }
    false
}

impl Catalog {
    /// The REST table of `kind`. The ValueSet one (each value set's id depends on every
    /// source's precedence) is made on first use: on a thread of its own after start
    /// (`warm_package_stores`), or by a request that comes first.
    pub(super) fn rest_table(&self, kind: &str) -> Option<&RestTable> {
        if kind != "ValueSet" {
            return self.rest.get(kind);
        }
        let indexes = self.by_type.get(kind)?;
        Some(self.rest_value_sets.get_or_init(|| {
            let bodies = indexes
                .iter()
                .map(|&i| &self.installed[i])
                .filter(|index| {
                    !is_builtin(index)
                        && !self.yields_to_tho.contains(&(Arc::as_ptr(index) as usize))
                })
                .map(|index| Body::Installed(Arc::clone(index)))
                .collect();
            table(kind, bodies, &self.rest_id_spaces)
        }))
    }

    fn is_shadowed_value_set(
        &self,
        i: usize,
        scope: &str,
        url: &str,
        version: &str,
        has_builtin_vs: bool,
        has_yields_to_tho: bool,
    ) -> bool {
        self.by_canonical
            .get(&CanonicalKey("ValueSet", url))
            .is_some_and(|candidates| {
                candidates.iter().any(|&j| {
                    if j <= i {
                        return false;
                    }
                    let other = &self.installed[j];
                    let other_ptr = Arc::as_ptr(other) as usize;
                    !(has_builtin_vs && is_builtin(other))
                        && !(has_yields_to_tho && self.yields_to_tho.contains(&other_ptr))
                        && self
                            .rest_id_spaces
                            .get(&other_ptr)
                            .map_or("", |s| &*s.space)
                            == scope
                        && field(&other.resource, "version") == version
                })
            })
    }

    fn row_may_emit_id(
        &self,
        index: &Arc<Indexed>,
        target: &str,
        has_builtin_vs: bool,
        has_yields_to_tho: bool,
    ) -> bool {
        let r = &index.resource;
        let authored = field(r, "id");
        if !can_emit_id(authored, target) {
            return false;
        }
        let ptr = Arc::as_ptr(index) as usize;
        if (has_builtin_vs && is_builtin(index))
            || (has_yields_to_tho && self.yields_to_tho.contains(&ptr))
        {
            return false;
        }
        if let Some(space) = self.rest_id_spaces.get(&ptr)
            && target
                .strip_prefix(&*space.space)
                .and_then(|rest| rest.strip_prefix('-'))
                == Some(authored)
        {
            return true;
        }
        could_claim_non_x_id(r, authored, target)
    }

    /// Exact unsorted ID resolution matching `table("ValueSet", ...)` lines 1152-1200
    /// without computing ICU sort keys, sorting rows, or initializing `rest_value_sets`.
    fn resolve_value_set_id_unsorted(
        &self,
        indexes: &[usize],
        wanted: &str,
        criteria: bool,
    ) -> Option<&Arc<Indexed>> {
        let has_builtin_vs = BUILTINS
            .iter()
            .any(|b| b.resource["resourceType"] == "ValueSet");
        let has_yields_to_tho = !self.yields_to_tho.is_empty();
        let mut reserved: Option<HashSet<&str>> = None;
        let mut identities: HashSet<(&str, &str, &str)> = HashSet::with_capacity(indexes.len());
        let mut scratch = String::with_capacity(64);
        let mut id_arena = String::with_capacity(indexes.len() * 32);
        let mut id_spans: Vec<(usize, usize)> = Vec::with_capacity(indexes.len());
        let mut taken: hashbrown::HashTable<usize> =
            hashbrown::HashTable::with_capacity(indexes.len());
        let hasher = std::hash::RandomState::new();
        let hash_str = |s: &str| std::hash::BuildHasher::hash_one(&hasher, s);
        for &i in indexes.iter().rev() {
            let index = &self.installed[i];
            let ptr = Arc::as_ptr(index) as usize;
            if (has_builtin_vs && is_builtin(index))
                || (has_yields_to_tho && self.yields_to_tho.contains(&ptr))
            {
                continue;
            }
            let r = &index.resource;
            let space = self.rest_id_spaces.get(&ptr);
            let scope = space.map_or("", |s| &*s.space);
            debug_assert_eq!(Indexed::binding_key(r), field(r, "url"));
            if !identities.insert((scope, field(r, "url"), field(r, "version"))) {
                continue;
            }
            let is_taken = |id: &str| {
                let h = hash_str(id);
                taken
                    .find(h, |&pos| {
                        let (start, end) = id_spans[pos];
                        &id_arena[start..end] == id
                    })
                    .is_some()
            };
            let authored = field(r, "id");
            let use_spaced = if let Some(space) = space
                && !authored.is_empty()
            {
                scratch.clear();
                scratch.push_str(&space.space);
                scratch.push('-');
                scratch.push_str(authored);
                !is_taken(&scratch)
            } else {
                false
            };
            if !use_spaced {
                let res = reserved.get_or_insert_with(|| {
                    indexes
                        .iter()
                        .map(|&j| &self.installed[j])
                        .filter(|idx| {
                            !(has_builtin_vs && is_builtin(idx))
                                && !(has_yields_to_tho
                                    && self.yields_to_tho.contains(&(Arc::as_ptr(idx) as usize)))
                        })
                        .map(|idx| field(&idx.resource, "id"))
                        .collect()
                });
                let claimed = claim_id(r, is_taken, |id| res.contains(id));
                scratch.clear();
                scratch.push_str(&claimed);
            }
            if scratch == wanted {
                return if !criteria && space.is_some_and(|s| s.vsac) {
                    None
                } else {
                    Some(index)
                };
            }
            let h = hash_str(&scratch);
            let start = id_arena.len();
            id_arena.push_str(&scratch);
            let end = id_arena.len();
            let pos = id_spans.len();
            id_spans.push((start, end));
            taken.insert_unique(h, pos, |&idx| {
                let (s, e) = id_spans[idx];
                hash_str(&id_arena[s..e])
            });
        }
        None
    }

    /// Resolve an installed `ValueSet` by exact logical `id` without constructing (or
    /// blocking on) the full 42k-row ICU-sorted `RestTable` when `rest_value_sets` is not
    /// yet initialized. Matches `RestTable::by_id` (and `searched_only` / `criteria`)
    /// identically for all spaced, unspaced, empty-id, `claim_id`, and `x-resource-` cases.
    fn direct_value_set_by_id(&self, wanted: &str, criteria: bool) -> Option<&Arc<Indexed>> {
        if wanted.is_empty() {
            return None;
        }
        let indexes = self.by_type.get("ValueSet")?;
        if wanted.starts_with("x-resource-") {
            return self.resolve_value_set_id_unsorted(indexes, wanted, criteria);
        }
        if let Some(ids) = self.value_set_ids.get()
            && !may_exist_in_authored_ids(ids, wanted)
        {
            return None;
        }
        let has_builtin_vs = BUILTINS
            .iter()
            .any(|b| b.resource["resourceType"] == "ValueSet");
        let has_yields_to_tho = !self.yields_to_tho.is_empty();
        for (pos, &i) in indexes.iter().enumerate().rev() {
            let index = &self.installed[i];
            let r = &index.resource;
            let authored = field(r, "id");
            if !can_emit_id(authored, wanted) {
                continue;
            }
            let ptr = Arc::as_ptr(index) as usize;
            if (has_builtin_vs && is_builtin(index))
                || (has_yields_to_tho && self.yields_to_tho.contains(&ptr))
            {
                continue;
            }
            let Some(space) = self.rest_id_spaces.get(&ptr) else {
                if !could_claim_non_x_id(r, authored, wanted) {
                    continue;
                }
                if self.is_shadowed_value_set(
                    i,
                    "",
                    field(r, "url"),
                    field(r, "version"),
                    has_builtin_vs,
                    has_yields_to_tho,
                ) {
                    continue;
                }
                return self.resolve_value_set_id_unsorted(indexes, wanted, criteria);
            };
            if wanted
                .strip_prefix(&*space.space)
                .and_then(|rest| rest.strip_prefix('-'))
                == Some(authored)
            {
                if self.is_shadowed_value_set(
                    i,
                    &space.space,
                    field(r, "url"),
                    field(r, "version"),
                    has_builtin_vs,
                    has_yields_to_tho,
                ) {
                    continue;
                }
                if !criteria && space.vsac {
                    return None;
                }
                return Some(index);
            }
            // A spaced row only reaches `claim_id` (and could emit `authored` or
            // `{authored}-{version}`) if its own `spaced_id` was already taken by a later
            // kept row (`indexes[pos + 1..]`).
            if !could_claim_non_x_id(r, authored, wanted) {
                continue;
            }
            if self.is_shadowed_value_set(
                i,
                &space.space,
                field(r, "url"),
                field(r, "version"),
                has_builtin_vs,
                has_yields_to_tho,
            ) {
                continue;
            }
            let sid = format!("{}-{authored}", space.space);
            if sid.starts_with("x-resource-")
                || indexes[pos + 1..].iter().any(|&j| {
                    self.row_may_emit_id(
                        &self.installed[j],
                        &sid,
                        has_builtin_vs,
                        has_yields_to_tho,
                    )
                })
            {
                return self.resolve_value_set_id_unsorted(indexes, wanted, criteria);
            }
        }
        None
    }
}

fn table(kind: &str, bodies: Vec<Body>, id_spaces: &HashMap<usize, IdSpace>) -> RestTable {
    let space = |body: &Body| match body {
        Body::Installed(index) => id_spaces.get(&(Arc::as_ptr(index) as usize)),
        Body::Provider(_) | Body::Factory { .. } => None,
    };
    let n_bodies = bodies.len();
    let mut table = RestTable {
        is_code_system: kind == "CodeSystem",
        ..RestTable::default()
    };
    let mut first_of_space: HashMap<&str, usize> = HashMap::new();
    let ranks: Vec<_> = bodies
        .iter()
        .enumerate()
        .map(|(ordinal, body)| match space(body) {
            Some(space) if &*space.space == "core" => 0,
            Some(space) => *first_of_space.entry(&*space.space).or_insert(ordinal + 1),
            None => ordinal + 1,
        })
        .collect();
    // Deduplicate identities and assign logical IDs while borrowing `bodies` so `identities`
    // and lazy `reserved` borrow `&str` without allocating per input row.
    let mut reserved: Option<HashSet<&str>> = None;
    let mut identities: HashSet<(&str, std::borrow::Cow<'_, str>, &str)> =
        HashSet::with_capacity(n_bodies);
    let mut kept: Vec<(usize, String, bool, (usize, usize))> = Vec::with_capacity(n_bodies);
    let mut taken: hashbrown::HashTable<usize> = hashbrown::HashTable::with_capacity(n_bodies);
    let hasher = std::hash::RandomState::new();
    let hash_str = |s: &str| {
        use std::hash::{BuildHasher, Hash, Hasher};
        let mut h = hasher.build_hasher();
        s.hash(&mut h);
        h.finish()
    };
    for (ordinal, body) in bodies.iter().enumerate().rev() {
        let r = body.resource();
        let space = space(body);
        // One code system answers for a url and version, and FHIRsmith lists and
        // reads only that one (tx/provider.js getCodeSystemById walks the
        // url|version map). Each source's value sets and concept maps are listed
        // (tx/workers/search.js searchValueSets asks every provider), and the
        // factory behind a bundled table is listed beside a loaded resource for
        // the same system (searchCodeSystemProviders).
        let scope = match (body, space) {
            (Body::Factory { .. }, _) => "x",
            (_, Some(space)) if kind != "CodeSystem" => &space.space,
            _ => "",
        };
        if !identities.insert((scope, Indexed::binding_key(r), field(r, "version"))) {
            continue;
        }
        let is_taken = |id: &str| {
            let h = hash_str(id);
            taken.find(h, |&pos| kept[pos].1 == id).is_some()
        };
        let id = space
            .and_then(|space| spaced_id(space, r))
            .filter(|id| !is_taken(id))
            .unwrap_or_else(|| {
                let res = reserved.get_or_insert_with(|| {
                    bodies.iter().map(|b| field(b.resource(), "id")).collect()
                });
                claim_id(r, is_taken, |id| res.contains(id))
            });
        let h = hash_str(&id);
        let pos = kept.len();
        let searched_only = space.is_some_and(|space| space.vsac);
        table.searched_only += usize::from(searched_only);
        kept.push((ordinal, id, searched_only, (ranks[ordinal], ordinal)));
        taken.insert_unique(h, pos, |&idx| hash_str(&kept[idx].1));
    }
    drop(identities);
    drop(reserved);
    drop(taken);
    kept.reverse();
    let mut slots: Vec<Option<Body>> = bodies.into_iter().map(Some).collect();
    table.rows = kept
        .into_iter()
        .map(|(ordinal, id, searched_only, listed)| Row {
            id,
            body: slots[ordinal].take().expect("each ordinal kept once"),
            searched_only,
            listed,
        })
        .collect();
    // (the rows' sort keys made on up to eight threads into one contiguous buffer per chunk)
    let n = table.rows.len();
    let chunk = n.div_ceil(8).max(1024);
    let make_keys = |rows: &[Row]| {
        let collator = shared_collator();
        let mut buf = Vec::with_capacity(rows.len() * 48);
        let mut ranges = Vec::with_capacity(rows.len());
        for row in rows {
            let start = buf.len();
            match collator {
                Some(c) => {
                    let Ok(()) = c.write_sort_key_to(&row.id, &mut buf);
                }
                None => buf.extend_from_slice(row.id.as_bytes()),
            }
            ranges.push((start, buf.len()));
        }
        (buf, ranges)
    };
    #[cfg(target_arch = "wasm32")]
    let key_chunks: Vec<_> = table.rows.chunks(chunk).map(make_keys).collect();
    #[cfg(not(target_arch = "wasm32"))]
    let key_chunks: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = table
            .rows
            .chunks(chunk)
            .map(|rows| scope.spawn(move || make_keys(rows)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().expect("a sort key thread panicked"))
            .collect()
    });
    let key_of = |idx: usize| -> &[u8] {
        let (buf, ranges) = &key_chunks[idx / chunk];
        let (start, end) = ranges[idx % chunk];
        &buf[start..end]
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| key_of(a).cmp(key_of(b)));
    table.ids_strictly_ordered = order.windows(2).all(|w| key_of(w[0]) < key_of(w[1]));
    let mut row_slots: Vec<Option<Row>> = table.rows.drain(..).map(Some).collect();
    table.rows = order
        .into_iter()
        .map(|i| row_slots[i].take().expect("each row sorted once"))
        .collect();
    table.by_id.reserve(n);
    table.by_url.reserve(n);
    table.by_identity.reserve(n);
    for (i, row) in table.rows.iter().enumerate() {
        let r = row.body.resource();
        table.by_id.insert(row.id.clone(), i);
        if let Some(url) = r["url"].as_str() {
            table.by_url.entry(url.to_owned()).or_default().push(i);
        }
        table
            .by_identity
            .entry((
                Indexed::binding_key(r).into_owned(),
                field(r, "version").to_owned(),
            ))
            .or_default()
            .push(i);
    }
    table
}

impl View {
    /// Evaluate predicates against borrowed resources. Only the requested page
    /// receives cloned FHIR bodies, and an exact logical ID uses the REST index.
    pub fn rest_page(
        &self,
        kind: &str,
        exact_id: Option<&str>,
        offset: usize,
        count: usize,
        matches: impl FnMut(&Value) -> bool,
    ) -> (usize, Vec<Value>) {
        self.rest_page_projected(kind, exact_id, offset, count, matches, Value::clone)
    }

    /// Build the requested page directly from borrowed resources.
    pub fn rest_page_projected(
        &self,
        kind: &str,
        exact_id: Option<&str>,
        offset: usize,
        count: usize,
        matches: impl FnMut(&Value) -> bool,
        project: impl FnMut(&Value) -> Value,
    ) -> (usize, Vec<Value>) {
        let reading = exact_id.is_some();
        self.rest_rows(
            kind,
            exact_id,
            None,
            (false, true),
            reading,
            (offset, count),
            matches,
            project,
        )
    }

    /// Select installed candidates from the canonical index when the caller has an
    /// exact URL constraint. Private rows still go through normal shadow resolution.
    /// `criteria`: the search has a parameter other than `_id` and the control
    /// parameters, without which `IdSpace::vsac` sources are not listed.
    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per search constraint and paging option"
    )]
    pub fn rest_page_candidates(
        &self,
        kind: &str,
        exact_id: Option<&str>,
        canonical_url: Option<&str>,
        (select_all, criteria): (bool, bool),
        offset: usize,
        count: usize,
        matches: impl FnMut(&Value) -> bool,
        project: impl FnMut(&Value) -> Value,
    ) -> (usize, Vec<Value>) {
        let page = (offset, count);
        self.rest_rows(
            kind,
            exact_id,
            canonical_url,
            (select_all, criteria),
            false,
            page,
            matches,
            project,
        )
    }

    /// Emit an unconverted CodeSystem read directly, preserving the same id selection as
    /// `rest_page`. Only a factory has a different read body from the one listed in search.
    pub fn rest_code_system_json(&self, id: &str) -> Option<Vec<u8>> {
        if self.extra.is_empty() && self.catalog.ocl.is_none() {
            let table = self.catalog.rest_table("CodeSystem")?;
            let &row_idx = table.by_id.get(id)?;
            let row = &table.rows[row_idx];
            if let Body::Factory { read, .. } = &row.body {
                let mut bytes = Vec::new();
                write_value_with_id(&mut bytes, read, &row.id);
                return Some(bytes);
            }
            if let Body::Installed(index) = &row.body {
                let hit = table
                    .listed_json_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&row_idx)
                    .cloned();
                if let Some(bytes) = hit {
                    return Some(bytes.to_vec());
                }
                let mut bytes = Vec::new();
                write_installed_row_cached(table, row_idx, index, &row.id, &mut bytes);
                return Some(bytes);
            }
            let mut bytes = Vec::new();
            write_value_with_id(&mut bytes, row.body.resource(), &row.id);
            return Some(bytes);
        }
        let mut found = None;
        self.walk("CodeSystem", Some(id), None, true, &mut |hit| {
            if found.is_some() {
                return;
            }
            let mut bytes = Vec::new();
            if let Some(Body::Factory { read, .. }) = hit.body {
                write_value_with_id(&mut bytes, read, &hit.id);
            } else {
                self.rest_write_listed_hit(&hit, &mut bytes);
            }
            found = Some(bytes);
        });
        found
    }

    /// The resource read by id (`rest_page` with `exact_id`) as far as an instance-level
    /// operation needs it when it reads only its url and version: a code system in a package
    /// store gives its metadata, without reading its concepts back.
    pub fn rest_read_identity(&self, kind: &str, id: &str) -> Option<Value> {
        if kind == "ValueSet"
            && self.extra.is_empty()
            && self.catalog.ocl.is_none()
            && self.catalog.rest_value_sets.get().is_none()
        {
            return self.catalog.direct_value_set_by_id(id, true).map(|index| {
                let mut value = if index.stored.is_some() {
                    index.resource.clone()
                } else {
                    let mut v = index.resource_with_concepts().into_owned();
                    index.restore_stored_contains(&mut v);
                    v
                };
                value["id"] = id.into();
                value
            });
        }
        let mut found = None;
        self.walk(kind, Some(id), None, true, &mut |hit| {
            if found.is_none() {
                let mut value = match hit.body {
                    Some(Body::Installed(index)) if index.stored.is_some() => {
                        index.resource.clone()
                    }
                    Some(body) => body.projected(&mut Value::clone, true),
                    None => hit.resource.clone(),
                };
                value["id"] = hit.id.as_str().into();
                found = Some(value);
            }
        });
        found
    }
    /// `reading`: the page is a read by id, so a factory gives its read body.
    #[allow(clippy::too_many_arguments)]
    fn rest_rows(
        &self,
        kind: &str,
        exact_id: Option<&str>,
        canonical_url: Option<&str>,
        (select_all, criteria): (bool, bool),
        reading: bool,
        (offset, count): (usize, usize),
        mut matches: impl FnMut(&Value) -> bool,
        mut project: impl FnMut(&Value) -> Value,
    ) -> (usize, Vec<Value>) {
        if self.extra.is_empty() && select_all {
            let empty = RestTable::default();
            let table = self.catalog.rest_table(kind).unwrap_or(&empty);
            if criteria || table.searched_only == 0 {
                let page = table
                    .rows
                    .iter()
                    .skip(offset)
                    .take(count)
                    .map(|row| {
                        let mut value = row.body.projected(&mut project, reading);
                        value["id"] = row.id.as_str().into();
                        value
                    })
                    .collect();
                return (table.rows.len(), page);
            }
        }
        if kind == "ValueSet"
            && let Some(wanted) = exact_id
            && self.extra.is_empty()
            && self.catalog.ocl.is_none()
            && self.catalog.rest_value_sets.get().is_none()
        {
            if let Some(index) = self.catalog.direct_value_set_by_id(wanted, criteria)
                && matches(&index.resource)
            {
                let mut page = Vec::new();
                if offset == 0 && count > 0 {
                    let mut value = project(&index.resource_with_concepts());
                    index.restore_stored_contains(&mut value);
                    value["id"] = wanted.into();
                    page.push(value);
                }
                return (1, page);
            }
            return (0, Vec::new());
        }
        let mut total = 0;
        let mut page = Vec::new();
        self.walk(kind, exact_id, canonical_url, criteria, &mut |hit| {
            if matches(hit.resource) {
                if total >= offset && page.len() < count {
                    let mut value = match hit.body {
                        Some(body) => body.projected(&mut project, reading),
                        None => project(hit.resource),
                    };
                    value["id"] = hit.id.as_str().into();
                    page.push(value);
                }
                total += 1;
            }
        });
        (total, page)
    }

    /// Every resource of a type a search can list, in id order, with where FHIRsmith's
    /// providers list it (`Hit::listed`). Without `criteria` (a search parameter other
    /// than `_id` and the control parameters) `IdSpace::vsac` sources are not listed.
    /// `url`: only the installed resources with that url (the request's own all).
    /// The source a hit's provider names (tx/vs/vs-package.js and cm-package.js
    /// sourcePackage(): the package name; vs-vsac.js: `vsac`); none for a resource of another
    /// provider or supplied with the request.
    pub fn rest_source_package<'a>(&'a self, hit: &Hit<'a>) -> Option<&'a str> {
        let Some(Body::Installed(index)) = hit.body else {
            return None;
        };
        if self.catalog.vsac.contains(&(Arc::as_ptr(index) as usize)) {
            return Some("vsac");
        }
        index.source_package.as_deref()
    }

    pub fn rest_hits(&self, kind: &str, criteria: bool, url: Option<&str>) -> Vec<Hit<'_>> {
        let mut hits = Vec::new();
        self.walk(kind, None, url, criteria, &mut |hit| hits.push(hit));
        hits
    }

    /// Each installed row's position in an order a search sorts by, made once per catalog
    /// by `rank` from every installed row as a hit (in row order); `name` names the
    /// order. Hits sorted by their rows' positions are in that order.
    pub fn rest_order(
        &self,
        kind: &str,
        name: &str,
        rank: impl FnOnce(&[Hit<'_>]) -> Vec<u32>,
    ) -> Arc<[u32]> {
        let Some(table) = self.catalog.rest_table(kind) else {
            return Arc::new([]);
        };
        let mut orders = table.orders.lock().unwrap();
        if let Some(order) = orders.get(name) {
            return order.clone();
        }
        let hits: Vec<Hit<'_>> = table
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| Hit {
                id: row.id.clone(),
                resource: row.body.resource(),
                body: Some(&row.body),
                listed: row.listed,
                row: Some(i),
            })
            .collect();
        let order: Arc<[u32]> = rank(&hits).into();
        orders.insert(name.to_owned(), order.clone());
        order
    }

    /// The installed rows of a type whose text (`Hit::text`) can contain `literal`, ASCII
    /// letters compared without case; `None` when the index cannot narrow (a literal
    /// shorter than three bytes). The index is made on the first call for the type.
    pub fn rest_text_candidates(&self, kind: &str, literal: &str) -> Option<RowSet> {
        let table = self.catalog.rest_table(kind)?;
        table
            .text
            .get_or_init(|| TextIndex::new(table.rows.iter().map(|row| row.body.text())))
            .candidates(literal)
    }

    /// `project_hit` for a projection that reads only the resource's top-level elements
    /// other than `concept`: a code system in a package store, or a supplement in its own
    /// store, is projected from its metadata (the resource without its concepts), without
    /// reading its concepts back.
    pub fn project_hit_without_concepts(
        &self,
        hit: &Hit<'_>,
        mut project: impl FnMut(&Value) -> Value,
    ) -> Value {
        if let Some(Body::Installed(index)) = hit.body
            && (index.stored.is_some() || index.disk.is_some())
        {
            let mut value = project(&index.resource);
            value["id"] = hit.id.as_str().into();
            return value;
        }
        self.project_hit(hit, project)
    }
    /// The body a search lists for a hit, whole, under the hit's id (`project_hit` with a
    /// copy of the body as the projection, without that copy).
    pub fn listed_hit(&self, hit: &Hit<'_>) -> Value {
        let mut value = match hit.body {
            Some(body) => body.listed(),
            None => hit.resource.clone(),
        };
        value["id"] = hit.id.as_str().into();
        value
    }
    /// `listed_hit` as the compact JSON text `serde_json` writes of it, made from the text a
    /// store holds without parsing it, when it can be (a code system held in a store).
    pub fn listed_hit_text(&self, hit: &Hit<'_>) -> Option<String> {
        let Some(Body::Installed(index)) = hit.body else {
            return None;
        };
        let text = index.stored_source_text()?;
        crate::json_text::compact_with_id(&text, hit.id.as_str())
    }
    /// The body a search lists for a hit, projected, under the hit's id.
    pub fn project_hit(&self, hit: &Hit<'_>, mut project: impl FnMut(&Value) -> Value) -> Value {
        let mut value = match hit.body {
            Some(body) => body.projected(&mut project, false),
            None => project(hit.resource),
        };
        value["id"] = hit.id.as_str().into();
        value
    }

    /// Whether this view carries request-local resources (`self.extra`) or dynamic OCL resources.
    pub fn rest_has_extra(&self) -> bool {
        !self.extra.is_empty() || self.catalog.ocl.is_some()
    }

    /// Whether installed rows of `kind` are strictly ordered by `id_order` (so `_sort=id`
    /// on installed rows needs no sort pass at all).
    pub fn rest_ids_strictly_ordered(&self, kind: &str) -> bool {
        self.catalog
            .rest_table(kind)
            .is_none_or(|table| table.ids_strictly_ordered)
    }

    /// O(1) count of installed rows of `kind` visible with no search criteria.
    pub fn rest_unfiltered_installed_count(&self, kind: &str, criteria: bool) -> usize {
        let Some(table) = self.catalog.rest_table(kind) else {
            return 0;
        };
        if criteria || table.searched_only == 0 {
            table.rows.len()
        } else {
            table.rows.len() - table.searched_only
        }
    }

    /// Installed row indices in `range` (in id order) when there are no search filters.
    pub fn rest_unfiltered_installed_slice(
        &self,
        kind: &str,
        criteria: bool,
        range: std::ops::Range<usize>,
    ) -> Vec<u32> {
        let Some(table) = self.catalog.rest_table(kind) else {
            return Vec::new();
        };
        if range.is_empty() {
            return Vec::new();
        }
        if criteria || table.searched_only == 0 {
            let end = range.end.min(table.rows.len());
            let start = range.start.min(end);
            return (start as u32..end as u32).collect();
        }
        let mut out = Vec::with_capacity(range.len());
        let mut seen = 0usize;
        for (i, row) in table.rows.iter().enumerate() {
            if !row.searched_only {
                if seen >= range.start {
                    out.push(i as u32);
                    if out.len() == range.len() {
                        break;
                    }
                }
                seen += 1;
            }
        }
        out
    }

    /// Filter installed `CodeSystem` rows using columnar metadata without cloning `Hit` or
    /// walking `serde_json::Value` trees for standard fields.
    pub fn rest_match_code_systems(
        &self,
        has_criteria: bool,
        exact_url: Option<&str>,
        id_lists: &[Vec<String>],
        criteria: &[(&str, bool, &str)],
        version_matches: impl Fn(&str, Option<&str>, Option<&str>) -> bool,
    ) -> Vec<u32> {
        let Some(table) = self.catalog.rest_table("CodeSystem") else {
            return Vec::new();
        };
        // Non-single url/system/version can never match any CodeSystem.
        if criteria
            .iter()
            .any(|&(name, is_one, _)| !is_one && matches!(name, "url" | "system" | "version"))
        {
            return Vec::new();
        }
        let by_id_candidates = if !id_lists.is_empty() {
            let rows = candidate_rows_by_id(table, id_lists);
            if rows.is_empty() {
                return Vec::new();
            }
            Some(rows)
        } else {
            None
        };
        let url_slice = if by_id_candidates.is_none() {
            if let Some(url) = exact_url {
                match table.by_url.get(url) {
                    Some(rows) if !rows.is_empty() => Some(rows.as_slice()),
                    _ => return Vec::new(),
                }
            } else {
                None
            }
        } else {
            None
        };
        let cols = (!criteria.is_empty()).then(|| table.search_columns());
        let mut out = Vec::new();
        let mut check = |i: usize| {
            let row = &table.rows[i];
            if !has_criteria && row.searched_only {
                return;
            }
            if let Some(cols) = cols {
                let matched = criteria.iter().all(|&(name, is_one, wanted)| match name {
                    "jurisdiction" => cols.jurisdictions(i).any(|t| t.contains(wanted)),
                    "text" => cols
                        .get(cols.text_combined_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "version" => {
                        let alg = if cols.placeholder[i] {
                            None
                        } else {
                            cols.get(cols.version_algorithm[i])
                        };
                        is_one && version_matches(wanted, cols.get(cols.version[i]), alg)
                    }
                    "url" | "system" => is_one && cols.get(cols.url[i]) == Some(wanted),
                    "url:below" => cols.get(cols.url[i]).unwrap_or("").starts_with(wanted),
                    "url:contains" => cols.get(cols.url_lower[i]).unwrap_or("").contains(wanted),
                    "content-mode" => cols
                        .get(cols.content_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "name" => cols
                        .get(cols.name_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "title" => cols
                        .get(cols.title_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "description" => cols
                        .get(cols.description_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "status" => cols
                        .get(cols.status_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "publisher" => cols
                        .get(cols.publisher_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "date" => cols
                        .get(cols.date_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    "supplements" => cols
                        .get(cols.supplements_lower[i])
                        .is_some_and(|t| t.contains(wanted)),
                    other => {
                        let value = &row.body.resource()[other];
                        !value.is_null() && js_string_value(value).to_lowercase().contains(wanted)
                    }
                });
                if !matched {
                    return;
                }
            }
            out.push(i as u32);
        };
        if let Some(rows) = &by_id_candidates {
            for &i in rows {
                check(i);
            }
        } else if let Some(rows) = url_slice {
            for &i in rows {
                check(i);
            }
        } else {
            for i in 0..table.rows.len() {
                check(i);
            }
        }
        out
    }

    /// Filter installed `ValueSet` or `ConceptMap` rows using columnar metadata without
    /// cloning `Hit` or walking `serde_json::Value` trees for standard database columns.
    #[expect(
        clippy::too_many_arguments,
        reason = "search constraints for installed ValueSet/ConceptMap columnar scan"
    )]
    pub fn rest_match_database(
        &self,
        kind: &str,
        has_criteria: bool,
        exact_url: Option<&str>,
        id_lists: &[Vec<String>],
        source_package: Option<&str>,
        narrowed: &[RowSet],
        criteria: &[(&str, &str)],
        version_matches: impl Fn(&str, Option<&str>, Option<&str>) -> bool,
        like_matches: impl Fn(&str, &str) -> bool,
    ) -> Vec<u32> {
        let Some(table) = self.catalog.rest_table(kind) else {
            return Vec::new();
        };
        let concept_map = kind == "ConceptMap";
        let by_id_candidates = if !id_lists.is_empty() {
            let rows = candidate_rows_by_id(table, id_lists);
            if rows.is_empty() {
                return Vec::new();
            }
            Some(rows)
        } else {
            None
        };
        let url_slice = if by_id_candidates.is_none() {
            if let Some(url) = exact_url {
                match table.by_url.get(url) {
                    Some(rows) if !rows.is_empty() => Some(rows.as_slice()),
                    _ => return Vec::new(),
                }
            } else {
                None
            }
        } else {
            None
        };
        enum Compiled<'a> {
            Url(&'a str),
            UrlBelow(&'a str),
            UrlContains(String),
            Version { value: &'a str, prefix: &'a str },
            ColContains(u8, String),
            ColLike(u8, String),
            Identifier { value: &'a str, pattern: String },
            Jurisdiction { value: &'a str, pattern: String },
            SystemCm(String),
            SystemExact(&'a str),
            SystemVersion(&'a str, &'a str),
            Content(String),
        }
        let col_idx = |name: &str| -> u8 {
            match name {
                "name" => 0,
                "title" => 1,
                "status" => 2,
                "publisher" => 3,
                "description" => 4,
                "date" => 5,
                _ => unreachable!(),
            }
        };
        let mut needs_cols = false;
        let compiled: Vec<Compiled<'_>> = criteria
            .iter()
            .map(|&(name, value)| match name {
                "url" => {
                    needs_cols = true;
                    Compiled::Url(value)
                }
                "url:below" => {
                    needs_cols = true;
                    Compiled::UrlBelow(value)
                }
                "url:contains" => {
                    needs_cols = true;
                    Compiled::UrlContains(value.to_ascii_lowercase())
                }
                "version" => {
                    needs_cols = true;
                    let prefix = value
                        .find(['x', 'X', '*', '?'])
                        .map_or(value, |i| &value[..i]);
                    Compiled::Version { value, prefix }
                }
                "name" | "title" | "status" | "publisher" | "description" | "date" => {
                    needs_cols = true;
                    let idx = col_idx(name);
                    if !value.contains(['%', '_']) {
                        Compiled::ColContains(idx, value.to_ascii_lowercase())
                    } else {
                        Compiled::ColLike(idx, format!("%{value}%"))
                    }
                }
                "identifier" => Compiled::Identifier {
                    value,
                    pattern: format!("%{value}%"),
                },
                "jurisdiction" => Compiled::Jurisdiction {
                    value,
                    pattern: format!("%{value}%"),
                },
                "system" => {
                    if concept_map {
                        Compiled::SystemCm(format!("%{value}%"))
                    } else if let Some((url, wanted)) = value.split_once('|') {
                        Compiled::SystemVersion(url, wanted)
                    } else {
                        Compiled::SystemExact(value)
                    }
                }
                _ => Compiled::Content(if concept_map {
                    format!("%\"{name}\"%{value}%")
                } else {
                    format!("%{value}%")
                }),
            })
            .collect();
        let cols = needs_cols.then(|| table.search_columns());
        fn db_col<'a>(json: &'a Value, name: &str) -> Option<&'a str> {
            json[name].as_str().filter(|t| !t.is_empty())
        }
        let mut out = Vec::new();
        let mut check = |i: usize| {
            let row = &table.rows[i];
            if !has_criteria && row.searched_only {
                return;
            }
            if let Some(wanted_source) = source_package
                && row_source_package(&self.catalog, row) != Some(wanted_source)
            {
                return;
            }
            if !narrowed.iter().all(|rows| rows.contains(i)) {
                return;
            }
            let matched = compiled.iter().all(|cond| match cond {
                Compiled::Url(value) => cols.unwrap().get(cols.unwrap().url[i]) == Some(*value),
                Compiled::UrlBelow(value) => cols
                    .unwrap()
                    .get(cols.unwrap().url[i])
                    .is_some_and(|url| url.starts_with(value)),
                Compiled::UrlContains(lower) => cols
                    .unwrap()
                    .get(cols.unwrap().url_lower[i])
                    .is_some_and(|url| url.contains(lower.as_str())),
                Compiled::Version { value, prefix } => {
                    let cols = cols.unwrap();
                    cols.get(cols.version[i]).is_some_and(|version| {
                        version.len() >= prefix.len()
                            && version.is_char_boundary(prefix.len())
                            && version[..prefix.len()].eq_ignore_ascii_case(prefix)
                            && version_matches(
                                value,
                                Some(version),
                                cols.get(cols.version_algorithm[i]),
                            )
                    })
                }
                Compiled::ColContains(idx, lower) => {
                    let cols = cols.unwrap();
                    let span = match idx {
                        0 => cols.name_lower[i],
                        1 => cols.title_lower[i],
                        2 => cols.status_lower[i],
                        3 => cols.publisher_lower[i],
                        4 => cols.description_lower[i],
                        _ => cols.date_lower[i],
                    };
                    cols.get(span)
                        .is_some_and(|text| text.contains(lower.as_str()))
                }
                Compiled::ColLike(idx, pattern) => {
                    let cols = cols.unwrap();
                    let span = match idx {
                        0 => cols.name_lower[i],
                        1 => cols.title_lower[i],
                        2 => cols.status_lower[i],
                        3 => cols.publisher_lower[i],
                        4 => cols.description_lower[i],
                        _ => cols.date_lower[i],
                    };
                    cols.get(span)
                        .is_some_and(|text| like_matches(text, pattern))
                }
                Compiled::Identifier { value, pattern } => {
                    let json = row.body.resource();
                    let identifiers = match &json["identifier"] {
                        Value::Array(items) => items.as_slice(),
                        Value::Null => &[],
                        single => std::slice::from_ref(single),
                    };
                    identifiers.iter().any(|id| {
                        db_col(id, "system") == Some(*value)
                            || db_col(id, "value").is_some_and(|t| like_matches(t, pattern))
                    })
                }
                Compiled::Jurisdiction { value, pattern } => {
                    let json = row.body.resource();
                    json["jurisdiction"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|cc| {
                            cc["coding"].as_array().into_iter().flatten().any(|coding| {
                                db_col(coding, "system") == Some(*value)
                                    || db_col(coding, "code")
                                        .is_some_and(|t| like_matches(t, pattern))
                            })
                        })
                }
                Compiled::SystemCm(pattern) => {
                    let systems: std::borrow::Cow<'_, [(String, Option<String>)]> = match &row.body
                    {
                        Body::Installed(index) => {
                            std::borrow::Cow::Borrowed(&index.include_systems)
                        }
                        _ => crate::indexed::include_systems(row.body.resource()).into(),
                    };
                    systems.iter().any(|(s, _)| like_matches(s, pattern))
                }
                Compiled::SystemExact(value) => {
                    let systems: std::borrow::Cow<'_, [(String, Option<String>)]> = match &row.body
                    {
                        Body::Installed(index) => {
                            std::borrow::Cow::Borrowed(&index.include_systems)
                        }
                        _ => crate::indexed::include_systems(row.body.resource()).into(),
                    };
                    systems.iter().any(|(s, _)| s == value)
                }
                Compiled::SystemVersion(url, wanted) => {
                    let systems: std::borrow::Cow<'_, [(String, Option<String>)]> = match &row.body
                    {
                        Body::Installed(index) => {
                            std::borrow::Cow::Borrowed(&index.include_systems)
                        }
                        _ => crate::indexed::include_systems(row.body.resource()).into(),
                    };
                    systems
                        .iter()
                        .any(|(s, v)| s == url && v.as_deref() == Some(*wanted))
                }
                Compiled::Content(pattern) => like_matches(&row.body.text(), pattern),
            });
            if matched {
                out.push(i as u32);
            }
        };
        if let Some(rows) = &by_id_candidates {
            for &i in rows {
                check(i);
            }
        } else if let Some(rows) = url_slice {
            for &i in rows {
                check(i);
            }
        } else {
            for i in 0..table.rows.len() {
                check(i);
            }
        }
        out
    }

    /// Sort installed row indices (given in ascending row-index order) into the exact order
    /// of stable sort by `"listed"` followed by stable sort by `sort_field`. Uses a single
    /// cached total-order rank table (or zero sorting for default `_sort=id` when ids are
    /// strictly ordered).
    pub fn rest_sort_installed(
        &self,
        kind: &str,
        sort_field: Option<&str>,
        columns_only: bool,
        elements: Option<&[String]>,
        rows: &mut [u32],
    ) {
        if rows.len() <= 1 {
            return;
        }
        let Some(table) = self.catalog.rest_table(kind) else {
            return;
        };
        if sort_field == Some("id") && table.ids_strictly_ordered {
            return;
        }
        let database = kind != "CodeSystem";
        let selected = |name: &str| {
            !columns_only || name == "id" || elements.is_some_and(|e| e.iter().any(|e| e == name))
        };
        let (first, second) = match sort_field {
            Some("vurl") => ("url", "version"),
            Some(field) => (field, ""),
            None => ("", ""),
        };
        let sel1 = !first.is_empty() && selected(first);
        let sel2 = !second.is_empty() && selected(second);
        let cache_key = match sort_field {
            None => "combined:none".to_owned(),
            Some(field) => format!("combined:{field} {sel1} {sel2}"),
        };
        const FEW: usize = 64;
        if let Some(ranks) = table.orders.lock().unwrap().get(&cache_key).cloned() {
            rows.sort_unstable_by_key(|&r| ranks[r as usize]);
            return;
        }
        let sort_key_fn = id_sort_key();
        fn row_field_str<'a>(
            row: &'a Row,
            name: &str,
            is_selected: bool,
        ) -> std::borrow::Cow<'a, str> {
            if name == "id" {
                std::borrow::Cow::Borrowed(row.id.as_str())
            } else if is_selected {
                match &row.body.resource()[name] {
                    Value::Null | Value::Bool(false) => std::borrow::Cow::Borrowed(""),
                    Value::String(s) => std::borrow::Cow::Borrowed(s.as_str()),
                    other => std::borrow::Cow::Owned(js_string_value(other)),
                }
            } else {
                std::borrow::Cow::Borrowed("")
            }
        }
        fn row_listed_key(row: &Row, database: bool) -> (usize, &str, Vec<u8>) {
            let r = row.body.resource();
            let url = if database {
                r["url"].as_str().unwrap_or("")
            } else {
                ""
            };
            let authored = r["id"].as_str().unwrap_or(&row.id);
            let mut file = String::with_capacity(authored.len() + 5);
            file.push_str(authored);
            file.push_str(".json");
            // Package `.index.json` filenames are sorted in ASCII byte order (Java
            // `String.compareTo`), so uppercase IDs such as `FHIR-version.json` precede
            // `abstract-types.json` in FHIRsmith's insertion order.
            (row.listed.0, url, file.into_bytes())
        }
        if rows.len() <= FEW {
            let mut keyed: Vec<_> = rows
                .iter()
                .map(|&idx| {
                    let row = &table.rows[idx as usize];
                    let k1 = if sort_field.is_some() {
                        sort_key_fn(&row_field_str(row, first, sel1))
                    } else {
                        Vec::new()
                    };
                    let k2 = if !second.is_empty() {
                        sort_key_fn(&row_field_str(row, second, sel2))
                    } else {
                        Vec::new()
                    };
                    let lk = row_listed_key(row, database);
                    (idx, k1, k2, lk)
                })
                .collect();
            keyed.sort_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.3.cmp(&b.3))
                    .then_with(|| a.0.cmp(&b.0))
            });
            for (dst, (idx, _, _, _)) in rows.iter_mut().zip(keyed) {
                *dst = idx;
            }
            return;
        }
        let n = table.rows.len();
        let listed_keys: Vec<_> = table
            .rows
            .iter()
            .map(|row| row_listed_key(row, database))
            .collect();
        let mut sorted: Vec<usize> = (0..n).collect();
        if sort_field.is_some() {
            let sort_keys: Vec<(Vec<u8>, Vec<u8>)> = table
                .rows
                .iter()
                .map(|row| {
                    let k1 = sort_key_fn(&row_field_str(row, first, sel1));
                    let k2 = if !second.is_empty() {
                        sort_key_fn(&row_field_str(row, second, sel2))
                    } else {
                        Vec::new()
                    };
                    (k1, k2)
                })
                .collect();
            sorted.sort_by(|&a, &b| {
                sort_keys[a]
                    .cmp(&sort_keys[b])
                    .then_with(|| listed_keys[a].cmp(&listed_keys[b]))
                    .then_with(|| a.cmp(&b))
            });
        } else {
            sorted.sort_by(|&a, &b| listed_keys[a].cmp(&listed_keys[b]).then_with(|| a.cmp(&b)));
        }
        let mut ranks = vec![0u32; n];
        for (pos, &row_idx) in sorted.iter().enumerate() {
            ranks[row_idx] = pos as u32;
        }
        let ranks: Arc<[u32]> = ranks.into();
        table
            .orders
            .lock()
            .unwrap()
            .insert(cache_key, ranks.clone());
        rows.sort_unstable_by_key(|&r| ranks[r as usize]);
    }

    /// Stream full listed JSON for each installed row in `rows` directly into the caller's
    /// buffer (nothing of it kept for another request).
    pub fn rest_stream_installed_listed<C>(
        &self,
        kind: &str,
        rows: &[u32],
        ctx: &mut C,
        mut buf_of: impl FnMut(&mut C) -> &mut Vec<u8>,
        mut before_resource: impl FnMut(&mut C, &str),
        mut after_resource: impl FnMut(&mut C),
    ) {
        let Some(table) = self.catalog.rest_table(kind) else {
            return;
        };
        for &row_idx in rows {
            let row = &table.rows[row_idx as usize];
            before_resource(ctx, &row.id);
            write_row_listed(table, row_idx as usize, row, buf_of(ctx));
            after_resource(ctx);
        }
    }

    /// Visit each installed row in `rows` with the minimal `&Value` needed for element
    /// projection (`columns_only` uses in-memory summary; `!needs_whole` uses `index.metadata()`
    /// avoiding `compose` or `concept` loading; `needs_whole` uses `index.with_whole_resource`).
    pub fn rest_stream_installed_projected(
        &self,
        kind: &str,
        rows: &[u32],
        columns_only: bool,
        needs_whole: bool,
        mut emit: impl FnMut(&str, &Value),
    ) {
        let Some(table) = self.catalog.rest_table(kind) else {
            return;
        };
        for &row_idx in rows {
            let row = &table.rows[row_idx as usize];
            if columns_only {
                emit(&row.id, row.body.resource());
            } else if !needs_whole {
                match &row.body {
                    Body::Installed(index) => emit(&row.id, &index.metadata()),
                    _ => emit(&row.id, row.body.resource()),
                }
            } else {
                match &row.body {
                    Body::Installed(index) => index.with_whole_resource(|r| emit(&row.id, r)),
                    _ => emit(&row.id, row.body.resource()),
                }
            }
        }
    }

    /// Write a general `Hit`'s full listed JSON directly into `buf` without cloning `Value`.
    pub fn rest_write_listed_hit(&self, hit: &Hit<'_>, buf: &mut Vec<u8>) {
        if let Some(Body::Installed(index)) = hit.body {
            if let Some(row_idx) = hit.row
                && let Some(kind) = hit.resource["resourceType"].as_str()
                && let Some(table) = self.catalog.rest_table(kind)
            {
                write_installed_row_cached(table, row_idx, index, &hit.id, buf);
                return;
            }
            write_installed_uncached(index, &hit.id, buf);
            return;
        }
        write_value_with_id(buf, hit.resource, &hit.id);
    }

    /// Borrow a general `Hit`'s resource `&Value` for element projection without unnecessary
    /// cloning or compose/concept loading.
    pub fn rest_with_hit_resource(
        &self,
        hit: &Hit<'_>,
        columns_only: bool,
        needs_whole: bool,
        emit: impl FnOnce(&Value),
    ) {
        if columns_only {
            emit(hit.resource);
            return;
        }
        match hit.body {
            Some(Body::Installed(index)) if !needs_whole => emit(&index.metadata()),
            Some(Body::Installed(index)) => index.with_whole_resource(emit),
            _ => emit(hit.resource),
        }
    }

    fn walk<'a>(
        &'a self,
        kind: &str,
        exact_id: Option<&str>,
        canonical_url: Option<&str>,
        criteria: bool,
        collect: &mut dyn FnMut(Hit<'a>),
    ) {
        static EMPTY: std::sync::LazyLock<RestTable> = std::sync::LazyLock::new(RestTable::default);
        let table = self.catalog.rest_table(kind).unwrap_or(&EMPTY);
        let listed = |row: &Row| criteria || !row.searched_only;
        let mut hidden = HashSet::new();
        let mut extra: Vec<(&'a Value, String)> = Vec::new();
        if !self.extra.is_empty()
            || (self.catalog.ocl.is_some() && matches!(kind, "CodeSystem" | "ValueSet"))
        {
            let mut scoped: Vec<&'a Value> = self
                .extra
                .iter()
                .map(|r| &r.resource)
                .filter(|r| r["resourceType"] == kind)
                .collect();
            let ocl_items =
                if self.catalog.ocl.is_some() && matches!(kind, "CodeSystem" | "ValueSet") {
                    self.ocl_discovered_resources(kind)
                } else {
                    &[]
                };
            let local_identities: HashSet<(String, String)> = scoped
                .iter()
                .map(|r| {
                    (
                        Indexed::binding_key(r).into_owned(),
                        field(r, "version").to_owned(),
                    )
                })
                .collect();
            for idx in ocl_items {
                let r = &idx.resource;
                let key = (
                    Indexed::binding_key(r).into_owned(),
                    field(r, "version").to_owned(),
                );
                if !table.by_identity.contains_key(&key) && !local_identities.contains(&key) {
                    scoped.push(r);
                }
            }
            let reserved: HashSet<_> = scoped.iter().map(|r| field(r, "id")).collect();
            let mut taken = HashSet::new();
            let mut seen = HashSet::new();
            for r in scoped.into_iter().rev() {
                let key = (
                    Indexed::binding_key(r).into_owned(),
                    field(r, "version").to_owned(),
                );
                if !seen.insert(key.clone()) {
                    continue;
                }
                let id = if let Some(rows) = table.by_identity.get(&key) {
                    // Canonical resolution permits a private complete or fragment
                    // to replace a native edition. Procedural systems keep their provider.
                    if rows
                        .iter()
                        .any(|&i| matches!(table.rows[i].body, Body::Provider(_)))
                        && self
                            .resolved_provider_metadata(&key.0, Some(&key.1))
                            .is_some()
                    {
                        continue;
                    }
                    hidden.extend(rows.iter().copied());
                    table.rows[rows[0]].id.clone()
                } else {
                    claim_id(
                        r,
                        |id| table.by_id.contains_key(id) || taken.contains(id),
                        |id| reserved.contains(id),
                    )
                };
                taken.insert(id.clone());
                extra.push((r, id));
            }
        }
        let request_row = |n: usize| (usize::MAX, n);
        if let Some(wanted) = exact_id {
            if let Some(&i) = table.by_id.get(wanted)
                && !hidden.contains(&i)
                && listed(&table.rows[i])
            {
                let row = &table.rows[i];
                collect(Hit {
                    id: wanted.to_owned(),
                    resource: row.body.resource(),
                    body: Some(&row.body),
                    listed: row.listed,
                    row: Some(i),
                });
            } else if let Some(n) = extra.iter().position(|(_, id)| id == wanted) {
                collect(Hit {
                    id: extra[n].1.clone(),
                    resource: extra[n].0,
                    body: None,
                    listed: request_row(n),
                    row: None,
                });
            }
            return;
        }
        // The installed rows are in id order; the request's own resources take
        // their places among them.
        let order = (!extra.is_empty()).then(id_order);
        extra.reverse();
        if let Some(order) = &order {
            extra.sort_by(|a, b| order(&a.1, &b.1));
        }
        let mut extra = extra.into_iter().enumerate().peekable();
        let mut installed = |i: usize, collect: &mut dyn FnMut(Hit<'a>)| {
            if !hidden.contains(&i) && listed(&table.rows[i]) {
                let row = &table.rows[i];
                if let Some(order) = &order {
                    while let Some((n, (r, id))) =
                        extra.next_if(|(_, (_, id))| order(id, &row.id).is_lt())
                    {
                        collect(Hit {
                            id,
                            resource: r,
                            body: None,
                            listed: request_row(n),
                            row: None,
                        });
                    }
                }
                collect(Hit {
                    id: row.id.clone(),
                    resource: row.body.resource(),
                    body: Some(&row.body),
                    listed: row.listed,
                    row: Some(i),
                });
            }
        };
        if let Some(url) = canonical_url {
            for &i in table.by_url.get(url).into_iter().flatten() {
                installed(i, collect);
            }
        } else {
            for i in 0..table.rows.len() {
                installed(i, collect);
            }
        }
        for (n, (r, id)) in extra {
            collect(Hit {
                id,
                resource: r,
                body: None,
                listed: request_row(n),
                row: None,
            });
        }
    }
}

/// A resource a search can list (`View::rest_hits`).
pub struct Hit<'a> {
    pub id: String,
    /// What the catalog holds of the resource in memory (an installed value set: without
    /// its compose; see `with_concepts`).
    pub resource: &'a Value,
    body: Option<&'a Body>,
    /// Where FHIRsmith's providers list it before a search sorts: the position of its
    /// source, then its position (a resource supplied with the request comes last).
    pub listed: (usize, usize),
    row: Option<usize>,
}
impl Hit<'_> {
    /// The resource with its concepts and compose (`Indexed::resource_with_concepts`).
    pub fn with_concepts(&self) -> std::borrow::Cow<'_, Value> {
        match self.body {
            Some(Body::Installed(index)) => rest_body(index).resource_with_concepts(),
            _ => std::borrow::Cow::Borrowed(self.resource),
        }
    }
    /// The `system` (non-empty) and `version` (when a string) of each compose include.
    pub fn include_systems(&self) -> std::borrow::Cow<'_, [(String, Option<String>)]> {
        match self.body {
            Some(Body::Installed(index)) => std::borrow::Cow::Borrowed(&index.include_systems),
            _ => crate::indexed::include_systems(self.resource).into(),
        }
    }
    /// The JSON text of `with_concepts`.
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        match self.body {
            Some(body) => body.text(),
            None => serde_json::to_string(self.resource)
                .unwrap_or_default()
                .into(),
        }
    }
    /// The installed row the hit is (`None`: a resource supplied with the request), the
    /// position `View::rest_order` and `View::rest_text_candidates` answer for.
    pub fn row(&self) -> Option<usize> {
        self.row
    }
}

fn candidate_rows_by_id(table: &RestTable, id_lists: &[Vec<String>]) -> Vec<usize> {
    let mut rows = Vec::new();
    for id in &id_lists[0] {
        if id_lists[1..].iter().all(|list| list.contains(id))
            && let Some(&i) = table.by_id.get(id)
        {
            rows.push(i);
        }
    }
    rows.sort_unstable();
    rows.dedup();
    rows
}

fn row_source_package<'a>(catalog: &'a Catalog, row: &'a Row) -> Option<&'a str> {
    let Body::Installed(index) = &row.body else {
        return None;
    };
    if catalog.vsac.contains(&(Arc::as_ptr(index) as usize)) {
        return Some("vsac");
    }
    index.source_package.as_deref()
}

// Keep lookup and sorting on the projection. Hydrate only emitted CodeSystems.
fn rest_body(index: &Arc<Indexed>) -> &Indexed {
    if index.resource["resourceType"] == "CodeSystem" {
        index.hydrated().unwrap_or(index)
    } else {
        index
    }
}

fn write_installed_uncached(index: &Arc<Indexed>, id: &str, buf: &mut Vec<u8>) {
    let index = rest_body(index);
    if let Some(text) = index.stored_source_text()
        && compact_with_id_into(&text, id, buf)
    {
        return;
    }
    index.with_whole_resource(|r| write_value_with_id(buf, r, id));
}

fn write_installed_row_cached(
    table: &RestTable,
    row_idx: usize,
    index: &Arc<Indexed>,
    id: &str,
    buf: &mut Vec<u8>,
) {
    let hit = table
        .listed_json_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&row_idx)
        .cloned();
    if let Some(bytes) = hit {
        buf.extend_from_slice(&bytes);
        return;
    }
    let start = buf.len();
    write_installed_uncached(index, id, buf);
    let written = &buf[start..];
    if written.len() >= REST_JSON_CACHE_MIN_BYTES
        && written.len() <= REST_JSON_CACHE_MAX_ENTRY_BYTES
    {
        let cached: Arc<[u8]> = Arc::from(written);
        let len = cached.len();
        let mut evicted = Vec::new();
        {
            let mut cache = table
                .listed_json_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cache.insert_evicting(row_idx, cached, len, &mut evicted);
        }
        drop(evicted);
    }
}

/// A row's listed JSON with its id: a stored resource's text compacted as it is copied
/// (`compact_with_id_into`), read from the resource when the text cannot be, with a
/// bounded LRU cache on the table for large installed rows.
fn write_row_listed(table: &RestTable, row_idx: usize, row: &Row, buf: &mut Vec<u8>) {
    if let Body::Installed(index) = &row.body {
        write_installed_row_cached(table, row_idx, index, &row.id, buf);
        return;
    }
    write_value_with_id(buf, row.body.resource(), &row.id);
}

#[cfg(test)]
mod id_order_tests {
    use super::*;

    /// Ids sorted by their sort keys are in `id_order` (FHIRsmith's localeCompare).
    #[test]
    fn sort_keys_order_ids_as_the_collator_compares_them() {
        let ids = [
            "1-v3-ActCode",
            "core-administrative-gender",
            "Core-x",
            "tho-v3-ActCode",
            "a.b",
            "a-b",
            "ab",
            "a",
            "A",
            "aB",
            "Ab",
            "2.16.840.1.113762.1.4.1146.1774-20220602",
            "2.16.840.1.113762.1.4.1146.1774",
            "2.16.840.1.113762.1.4.1146.17",
            "x-loinc2.83",
            "x-SCT-900000000000207008-20260701",
            "x-resource-0a",
            "x-RxNorm-03022026",
            "10",
            "9",
            "1-1",
            "1.1",
            "11",
            "1-2",
            "z",
            "Z",
            "é",
            "e",
            "f",
            "-a",
            ".a",
            "0",
            "a0",
            "a-0",
        ];
        let compare = id_order();
        let key = id_sort_key();
        let mut by_compare: Vec<&str> = ids.to_vec();
        by_compare.sort_by(|a, b| compare(a, b));
        let mut by_key: Vec<&str> = ids.to_vec();
        by_key.sort_by_cached_key(|id| key(id));
        assert_eq!(by_compare, by_key);
        for a in ids {
            for b in ids {
                assert_eq!(compare(a, b), key(a).cmp(&key(b)), "{a} {b}");
            }
        }
    }

    #[test]
    fn compact_with_id_into_matches_serde_json() {
        let texts = [
            r#"{"resourceType":"CodeSystem","id":"x","concept":[{"code":"a"}]}"#,
            "{\n  \"resourceType\" : \"CodeSystem\",\n  \"url\" : \"http://example.org/cs\",\n  \"concept\" : [ {\n    \"code\" : \"a\", \"display\" : \"\\u00e9t\\u00E9 \\/ \\\"q\\\" \\n\"\n  } ]\n}\n",
            r#"{"id":"same","n":[0,-1,12,1.5,1.50,1e3,-0,-0.0,123456789012345678901234,2.5E-3,18446744073709551615]}"#,
            r#"{"a":{},"b":[],"c":[[],{}],"d":null,"e":true,"f":false,"id":7}"#,
            r#"{}"#,
            r#"{"resourceType":"CodeSystem","url":"http://example.org/no-id"}"#,
            r#"{"nested":{"id":"inner"},"text":"日本語 ü","esc":"line\n\"q\""}"#,
            r#"{"k\u0069d":1,"id\u0020":2}"#,
        ];
        for text in texts {
            for id in ["x", "tho-other", "with \"quote\""] {
                let mut parsed: Value = serde_json::from_str(text).unwrap();
                parsed["id"] = id.into();
                let expected = parsed.to_string();

                let mut out = Vec::new();
                assert!(compact_with_id_into(text, id, &mut out), "{text}");
                assert_eq!(String::from_utf8(out).unwrap(), expected, "{text} / {id}");

                let mut by_val = Vec::new();
                let orig: Value = serde_json::from_str(text).unwrap();
                write_value_with_id(&mut by_val, &orig, id);
                assert_eq!(String::from_utf8(by_val).unwrap(), expected);
            }
        }
        // Invalid/duplicate inputs must leave `out` as it was and report false.
        for bad in [
            r#"{"a":1,"a":2}"#,
            r#"{"id":1,"id":2}"#,
            r#"[1]"#,
            r#"{"a":1} trailing"#,
        ] {
            let mut out = b"prefix".to_vec();
            assert!(!compact_with_id_into(bad, "x", &mut out));
            assert_eq!(out, b"prefix");
        }
    }

    #[test]
    fn search_columns_preserve_js_text_and_jurisdiction_semantics() {
        let make_row = |id: &str, v: Value| Row {
            id: id.to_owned(),
            body: Body::Provider(v),
            searched_only: false,
            listed: (0, 0),
        };
        let rows = vec![
            make_row("r0", serde_json::json!({"resourceType":"CodeSystem"})),
            make_row(
                "r1",
                serde_json::json!({"resourceType":"CodeSystem","title":"Alpha"}),
            ),
            make_row(
                "r2",
                serde_json::json!({"resourceType":"CodeSystem","description":"Beta"}),
            ),
            make_row(
                "x-r3",
                serde_json::json!({
                    "resourceType":"CodeSystem",
                    "url":"http://Example.Org/CS",
                    "title":"Éclair",
                    "description":"Desc",
                    "jurisdiction":[{"coding":[{"code":"US","display":"United States"}],"text":"USA"}]
                }),
            ),
        ];
        let cols = SearchColumns::build(&rows, true);
        assert_eq!(cols.get(cols.text_combined_lower[0]), Some("nan"));
        assert_eq!(
            cols.get(cols.text_combined_lower[1]),
            Some("alphaundefined")
        );
        assert_eq!(cols.get(cols.text_combined_lower[2]), Some("undefinedbeta"));
        assert_eq!(cols.get(cols.text_combined_lower[3]), Some("éclairdesc"));
        assert_eq!(cols.get(cols.url[3]), Some("http://Example.Org/CS"));
        assert_eq!(cols.get(cols.url_lower[3]), Some("http://example.org/cs"));
        assert!(cols.placeholder[3]);
        assert!(!cols.placeholder[0]);
        let j: Vec<_> = cols.jurisdictions(3).collect();
        assert_eq!(j, vec!["us", "united states", "usa"]);
    }

    #[test]
    fn large_code_system_json_is_cached_and_respects_shadowing_and_min_size() {
        let big_concepts: Vec<Value> = (0..200)
            .map(|i| {
                json!({
                    "code": format!("C{i:04}"),
                    "display": format!("Concept number {i} with enough text to exceed 4 KiB")
                })
            })
            .collect();
        let big_cs = json!({
            "resourceType": "CodeSystem",
            "id": "big-cs",
            "url": "urn:test:big-cs",
            "version": "1.0.0",
            "status": "active",
            "content": "complete",
            "concept": big_concepts
        });
        let small_cs = json!({
            "resourceType": "CodeSystem",
            "id": "small-cs",
            "url": "urn:test:small-cs",
            "version": "1.0.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "a", "display": "Alpha"}]
        });
        let pkg: Arc<str> = Arc::from("pkg");
        let base = Catalog::load(vec![], vec![]).unwrap();
        let catalog = Arc::new(base.bind_resources_in_id_spaces(vec![
            (
                Arc::new(Indexed::new(big_cs.clone())),
                Some(IdSpace {
                    space: pkg.clone(),
                    position: 1,
                    vsac: false,
                }),
            ),
            (
                Arc::new(Indexed::new(small_cs.clone())),
                Some(IdSpace {
                    space: pkg,
                    position: 2,
                    vsac: false,
                }),
            ),
        ]));
        let table = catalog.rest_table("CodeSystem").unwrap();
        assert!(table.listed_json_cache.lock().unwrap().is_empty());

        let view = catalog.view(vec![], &json!({}));
        let first = view.rest_code_system_json("pkg-big-cs").unwrap();
        assert!(first.len() >= REST_JSON_CACHE_MIN_BYTES);
        let mut expected_big = big_cs.clone();
        expected_big["id"] = "pkg-big-cs".into();
        assert_eq!(
            String::from_utf8(first.clone()).unwrap(),
            expected_big.to_string()
        );
        {
            let cache = table.listed_json_cache.lock().unwrap();
            assert_eq!(cache.len(), 1);
            assert_eq!(cache.total_bytes(), first.len());
        }
        // Second read serves exact same bytes from cache.
        let second = view.rest_code_system_json("pkg-big-cs").unwrap();
        assert_eq!(first, second);

        // Tiny CodeSystems (< REST_JSON_CACHE_MIN_BYTES) do not pollute the LRU.
        let small_bytes = view.rest_code_system_json("pkg-small-cs").unwrap();
        assert!(small_bytes.len() < REST_JSON_CACHE_MIN_BYTES);
        let mut expected_small = small_cs.clone();
        expected_small["id"] = "pkg-small-cs".into();
        assert_eq!(
            String::from_utf8(small_bytes).unwrap(),
            expected_small.to_string()
        );
        assert_eq!(table.listed_json_cache.lock().unwrap().len(), 1);

        // Request-local shadow of the same (url, version) bypasses the installed cache.
        let shadow = json!({
            "resourceType": "CodeSystem",
            "id": "shadow-id",
            "url": "urn:test:big-cs",
            "version": "1.0.0",
            "title": "Shadowed Title",
            "status": "active",
            "content": "complete"
        });
        let shadowed_view = catalog.view(vec![shadow.clone()], &json!({}));
        let shadowed_bytes = shadowed_view.rest_code_system_json("pkg-big-cs").unwrap();
        let mut expected_shadow = shadow;
        expected_shadow["id"] = "pkg-big-cs".into();
        assert_eq!(
            String::from_utf8(shadowed_bytes).unwrap(),
            expected_shadow.to_string()
        );

        // Streaming installed rows also produces byte-identical output via the cache.
        let row_idx = *table.by_id.get("pkg-big-cs").unwrap() as u32;
        let mut streamed = Vec::new();
        view.rest_stream_installed_listed(
            "CodeSystem",
            &[row_idx],
            &mut streamed,
            |buf| buf,
            |_, _| {},
            |_| {},
        );
        assert_eq!(streamed, first);
    }

    #[test]
    fn direct_value_set_reads_avoid_building_rest_table_and_match_table_semantics() {
        let core: Arc<str> = Arc::from("core");
        let vsac: Arc<str> = Arc::from("vsac");
        let pkg: Arc<str> = Arc::from("pkg");
        let mut items: Vec<(Arc<Indexed>, Option<IdSpace>)> = Vec::new();
        for i in 0..50 {
            items.push((
                Arc::new(Indexed::new(json!({
                    "resourceType": "ValueSet",
                    "id": format!("oid-{i}"),
                    "url": format!("http://cts.nlm.nih.gov/fhir/ValueSet/oid-{i}"),
                    "version": "20260101",
                    "status": "active"
                }))),
                Some(IdSpace {
                    space: vsac.clone(),
                    position: i + 1,
                    vsac: true,
                }),
            ));
        }
        items.push((
            Arc::new(Indexed::new(json!({
                "resourceType": "ValueSet",
                "id": "admin-gender",
                "url": "http://hl7.org/fhir/ValueSet/administrative-gender",
                "version": "5.0.0",
                "status": "active",
                "title": "Admin Gender"
            }))),
            Some(IdSpace {
                space: core,
                position: 1,
                vsac: false,
            }),
        ));
        // Duplicate (space, url, version): later entry must win.
        items.push((
            Arc::new(Indexed::new(json!({
                "resourceType": "ValueSet",
                "id": "dup-id",
                "url": "urn:test:dup-identity",
                "version": "1.0.0",
                "status": "active",
                "title": "Earlier Copy"
            }))),
            Some(IdSpace {
                space: pkg.clone(),
                position: 1,
                vsac: false,
            }),
        ));
        items.push((
            Arc::new(Indexed::new(json!({
                "resourceType": "ValueSet",
                "id": "dup-id",
                "url": "urn:test:dup-identity",
                "version": "1.0.0",
                "status": "active",
                "title": "Later Copy"
            }))),
            Some(IdSpace {
                space: pkg.clone(),
                position: 2,
                vsac: false,
            }),
        ));
        // Distinct URLs sharing the same authored id in one space: earlier falls back to claim_id.
        items.push((
            Arc::new(Indexed::new(json!({
                "resourceType": "ValueSet",
                "id": "shared-id",
                "url": "urn:test:shared-a",
                "version": "1.0.0",
                "status": "active",
                "title": "Shared A"
            }))),
            Some(IdSpace {
                space: pkg.clone(),
                position: 3,
                vsac: false,
            }),
        ));
        items.push((
            Arc::new(Indexed::new(json!({
                "resourceType": "ValueSet",
                "id": "shared-id",
                "url": "urn:test:shared-b",
                "version": "2.0.0",
                "status": "active",
                "title": "Shared B"
            }))),
            Some(IdSpace {
                space: pkg,
                position: 4,
                vsac: false,
            }),
        ));

        let base = Catalog::load(vec![], vec![]).unwrap();
        let catalog = Arc::new(base.bind_resources_in_id_spaces(items));
        assert!(catalog.rest_value_sets.get().is_none());
        let view = catalog.view(vec![], &json!({}));

        // Direct read of core ValueSet succeeds WITHOUT initializing rest_value_sets.
        let (total, page) = view.rest_page("ValueSet", Some("core-admin-gender"), 0, 1, |_| true);
        assert_eq!(total, 1);
        assert_eq!(page[0]["id"], "core-admin-gender");
        assert_eq!(page[0]["title"], "Admin Gender");
        assert_eq!(
            view.rest_read_identity("ValueSet", "core-admin-gender")
                .unwrap()["url"],
            "http://hl7.org/fhir/ValueSet/administrative-gender"
        );
        assert!(catalog.rest_value_sets.get().is_none());

        // Direct read of VSAC ValueSet obeys `criteria` (found on read, hidden without criteria).
        let (vsac_total, vsac_page) =
            view.rest_page("ValueSet", Some("vsac-oid-17"), 0, 1, |_| true);
        assert_eq!(vsac_total, 1);
        assert_eq!(vsac_page[0]["id"], "vsac-oid-17");
        let (hidden_total, hidden_page) = view.rest_page_candidates(
            "ValueSet",
            Some("vsac-oid-17"),
            None,
            (false, false),
            0,
            1,
            |_| true,
            Value::clone,
        );
        assert_eq!(hidden_total, 0);
        assert!(hidden_page.is_empty());
        assert!(catalog.rest_value_sets.get().is_none());

        // Missing ID returns 0 without initializing rest_value_sets.
        let (missing_total, missing_page) =
            view.rest_page("ValueSet", Some("does-not-exist"), 0, 1, |_| true);
        assert_eq!(missing_total, 0);
        assert!(missing_page.is_empty());
        assert!(catalog.rest_value_sets.get().is_none());

        // Duplicate (space, url, version) returns the later copy without initializing rest_value_sets.
        let (_, dup_page) = view.rest_page("ValueSet", Some("pkg-dup-id"), 0, 1, |_| true);
        assert_eq!(dup_page[0]["title"], "Later Copy");
        assert!(catalog.rest_value_sets.get().is_none());

        // Shared authored ID: later wins `pkg-shared-id` directly, earlier's `claim_id`
        // (`shared-id`) resolves via the unsorted path WITHOUT building RestTable.
        let (_, shared_b) = view.rest_page("ValueSet", Some("pkg-shared-id"), 0, 1, |_| true);
        assert_eq!(shared_b[0]["title"], "Shared B");
        assert!(catalog.rest_value_sets.get().is_none());

        let (_, shared_a) = view.rest_page("ValueSet", Some("shared-id"), 0, 1, |_| true);
        assert_eq!(shared_a[0]["title"], "Shared A");
        assert!(catalog.rest_value_sets.get().is_none());

        // Verify RestTable rows are sorted strictly in `id_order`.
        let table = catalog.rest_table("ValueSet").unwrap();
        let cmp = id_order();
        for w in table.rows.windows(2) {
            assert!(
                cmp(&w[0].id, &w[1].id).is_le(),
                "out of order: {} vs {}",
                w[0].id,
                w[1].id
            );
        }
    }

    #[test]
    fn unspaced_value_set_404_avoids_rest_table_and_matches_rest_table() {
        let core: Arc<str> = Arc::from("core");
        let tho: Arc<str> = Arc::from("tho");
        let vsac: Arc<str> = Arc::from("vsac");
        let hyphen_space: Arc<str> = Arc::from("us-core");

        let make_vs_pkg = |id: &str, url: &str, version: &str, title: &str, pkg: Option<&str>| {
            let mut idx = Indexed::new(json!({
                "resourceType": "ValueSet",
                "id": id,
                "url": url,
                "version": version,
                "status": "active",
                "title": title,
            }));
            idx.source_package = pkg.map(Arc::from);
            Arc::new(idx)
        };
        let make_vs = |id: &str, url: &str, version: &str, title: &str| {
            make_vs_pkg(id, url, version, title, None)
        };

        let items = vec![
            (
                make_vs(
                    "package-material",
                    "http://hl7.org/fhir/ValueSet/package-material",
                    "5.0.0",
                    "Core Package Material",
                ),
                Some(IdSpace {
                    space: core.clone(),
                    position: 1,
                    vsac: false,
                }),
            ),
            // Same authored id in another space (`tho`), different URL — neither collides.
            (
                make_vs(
                    "package-material",
                    "http://terminology.hl7.org/ValueSet/package-material",
                    "1.0.0",
                    "THO Package Material",
                ),
                Some(IdSpace {
                    space: tho.clone(),
                    position: 1,
                    vsac: false,
                }),
            ),
            // Hyphenated space name (`us-core`).
            (
                make_vs(
                    "race",
                    "http://hl7.org/fhir/us/core/ValueSet/omb-race-category",
                    "6.1.0",
                    "US Core Race",
                ),
                Some(IdSpace {
                    space: hyphen_space,
                    position: 1,
                    vsac: false,
                }),
            ),
            // VSAC entry whose `{authored}-{version}` matches an unspaced probe.
            (
                make_vs(
                    "2.16.840.1.113762.1.4.1247.234",
                    "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1247.234",
                    "20241214",
                    "VSAC Entry",
                ),
                Some(IdSpace {
                    space: vsac,
                    position: 1,
                    vsac: true,
                }),
            ),
            // Core ValueSet yielding to THO (same URL in hl7.fhir.r5.core and hl7.terminology).
            (
                make_vs_pkg(
                    "yielded-vs",
                    "http://terminology.hl7.org/ValueSet/yielded",
                    "5.0.0",
                    "Core Yielded",
                    Some("hl7.fhir.r5.core"),
                ),
                Some(IdSpace {
                    space: core,
                    position: 2,
                    vsac: false,
                }),
            ),
            (
                make_vs_pkg(
                    "yielded-vs",
                    "http://terminology.hl7.org/ValueSet/yielded",
                    "2.0.0",
                    "THO Winner",
                    Some("hl7.terminology"),
                ),
                Some(IdSpace {
                    space: tho,
                    position: 2,
                    vsac: false,
                }),
            ),
        ];

        let base = Catalog::load(vec![], vec![]).unwrap();
        let catalog = Arc::new(base.bind_resources_in_id_spaces(items));
        assert!(!catalog.yields_to_tho.is_empty());
        assert!(catalog.rest_value_sets.get().is_none());
        let view = catalog.view(vec![], &json!({}));

        let miss_ids = [
            "",
            "package-material",
            "package-material-5.0.0",
            "package-material-1.0.0",
            "2.16.840.1.113762.1.4.1247.234",
            "2.16.840.1.113762.1.4.1247.234-20241214",
            "race",
            "race-6.1.0",
            "CodeSystem-v2-0270.html",
            "x-resource-00000000000000000000000000000000",
            "core-yielded-vs",
        ];
        for id in miss_ids {
            assert_eq!(
                view.rest_page("ValueSet", Some(id), 0, 1, |_| true),
                (0, vec![]),
                "expected miss for {id:?}"
            );
            assert!(
                view.rest_read_identity("ValueSet", id).is_none(),
                "expected rest_read_identity None for {id:?}"
            );
        }
        assert!(
            catalog.rest_value_sets.get().is_none(),
            "unspaced 404 probes must not initialize rest_value_sets"
        );

        let hit_ids = [
            ("core-package-material", "Core Package Material"),
            ("tho-package-material", "THO Package Material"),
            ("us-core-race", "US Core Race"),
            ("vsac-2.16.840.1.113762.1.4.1247.234", "VSAC Entry"),
            ("tho-yielded-vs", "THO Winner"),
        ];
        for (id, title) in hit_ids {
            let (total, page) = view.rest_page("ValueSet", Some(id), 0, 1, |_| true);
            assert_eq!(total, 1, "expected hit for {id}");
            assert_eq!(page[0]["title"], title);
            assert_eq!(page[0]["id"], id);
        }
        assert!(catalog.rest_value_sets.get().is_none());

        // Populate `value_set_ids` (as `warm_package_stores` does) and re-check both misses
        // and hits without initializing `rest_value_sets`.
        catalog.installed_value_set_ids();
        for id in miss_ids {
            assert_eq!(
                view.rest_page("ValueSet", Some(id), 0, 1, |_| true),
                (0, vec![]),
                "post-value_set_ids miss mismatch for {id:?}"
            );
        }
        for (id, title) in hit_ids {
            let (total, page) = view.rest_page("ValueSet", Some(id), 0, 1, |_| true);
            assert_eq!(total, 1, "post-value_set_ids hit mismatch for {id}");
            assert_eq!(page[0]["title"], title);
        }
        assert!(catalog.rest_value_sets.get().is_none());

        // Now build RestTable and assert 100% parity for every miss and hit ID.
        let _ = catalog.rest_table("ValueSet").unwrap();
        assert!(catalog.rest_value_sets.get().is_some());
        for id in miss_ids {
            assert_eq!(
                view.rest_page("ValueSet", Some(id), 0, 1, |_| true),
                (0, vec![]),
                "RestTable parity mismatch for miss {id:?}"
            );
        }
        for (id, title) in hit_ids {
            let (total, page) = view.rest_page("ValueSet", Some(id), 0, 1, |_| true);
            assert_eq!(total, 1, "RestTable parity mismatch for hit {id}");
            assert_eq!(page[0]["title"], title);
        }
    }

    #[test]
    fn unspaced_claim_id_empty_id_and_chained_collisions_match_rest_table() {
        let pkg: Arc<str> = Arc::from("pkg");
        let a_space: Arc<str> = Arc::from("a");
        let x_space: Arc<str> = Arc::from("x");
        let vsac: Arc<str> = Arc::from("vsac");

        let make_vs = |id: Option<&str>, url: &str, version: &str, title: &str| {
            let mut v = json!({
                "resourceType": "ValueSet",
                "url": url,
                "version": version,
                "status": "active",
                "title": title,
            });
            if let Some(id) = id {
                v["id"] = id.into();
            }
            Arc::new(Indexed::new(v))
        };

        // Precompute the exact `x-resource-...` id an empty-authored-id ValueSet will claim
        // so we can also test a spaced row colliding directly against it.
        let empty_vs = make_vs(None, "urn:test:empty-id", "1.0.0", "Empty Authored ID");
        let empty_x_id = claim_id(&empty_vs.resource, |_| false, |_| false);
        assert!(empty_x_id.starts_with("x-resource-"));
        let empty_x_suffix = empty_x_id.strip_prefix("x-").unwrap().to_owned();

        let items = vec![
            // 3-deep chained collision:
            //   (last)  pkg + a-b (urn:chain:1) -> "pkg-a-b"
            //   (mid)   pkg + a-b (urn:chain:2) -> collides on "pkg-a-b" -> claims "a-b"
            //   (first) a + b     (urn:chain:3) -> collides on "a-b" -> claims "b"
            (
                make_vs(Some("b"), "urn:chain:3", "1.0.0", "Chain Third (claims b)"),
                Some(IdSpace {
                    space: a_space,
                    position: 1,
                    vsac: false,
                }),
            ),
            (
                make_vs(
                    Some("a-b"),
                    "urn:chain:2",
                    "1.0.0",
                    "Chain Second (claims a-b)",
                ),
                Some(IdSpace {
                    space: pkg.clone(),
                    position: 1,
                    vsac: false,
                }),
            ),
            (
                make_vs(
                    Some("a-b"),
                    "urn:chain:1",
                    "1.0.0",
                    "Chain First (wins pkg-a-b)",
                ),
                Some(IdSpace {
                    space: pkg.clone(),
                    position: 2,
                    vsac: false,
                }),
            ),
            // Three unspaced ValueSets sharing authored id "solo" so claim_id exercises
            // step 1 ("solo"), step 2 ("solo-2.0"), and step 3 ("x-resource-...").
            (
                make_vs(Some("solo"), "urn:unspaced:3", "2.0", "Unspaced Step 3"),
                None,
            ),
            (
                make_vs(Some("solo"), "urn:unspaced:2", "2.0", "Unspaced Step 2"),
                None,
            ),
            (
                make_vs(Some("solo"), "urn:unspaced:1", "1.0", "Unspaced Step 1"),
                None,
            ),
            // Spaced row whose `spaced_id` equals `empty_x_id`, placed BEFORE `empty_vs` so
            // `empty_vs` (processed first in reverse order) takes `empty_x_id` and forces
            // this row to fall through to `claim_id` (`empty_x_suffix`).
            (
                make_vs(
                    Some(&empty_x_suffix),
                    "urn:test:collides-with-empty-x",
                    "1.0.0",
                    "Spaced Collides With Empty X",
                ),
                Some(IdSpace {
                    space: x_space,
                    position: 1,
                    vsac: false,
                }),
            ),
            (
                empty_vs,
                Some(IdSpace {
                    space: pkg,
                    position: 3,
                    vsac: false,
                }),
            ),
            // Two VSAC rows sharing authored id to verify `criteria=false` hides both the
            // spaced winner and the `claim_id` fallback.
            (
                make_vs(Some("vsac-dup"), "urn:vsac:a", "1.0", "VSAC Earlier"),
                Some(IdSpace {
                    space: vsac.clone(),
                    position: 1,
                    vsac: true,
                }),
            ),
            (
                make_vs(Some("vsac-dup"), "urn:vsac:b", "2.0", "VSAC Later"),
                Some(IdSpace {
                    space: vsac,
                    position: 2,
                    vsac: true,
                }),
            ),
        ];

        // Build two identical catalogs: `direct_cat` stays without `rest_value_sets` while
        // `table_cat` builds `RestTable` as ground truth.
        let direct_cat = Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .bind_resources_in_id_spaces(items.clone()),
        );
        let table_cat = Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .bind_resources_in_id_spaces(items),
        );

        let table = table_cat.rest_table("ValueSet").unwrap();
        let direct_view = direct_cat.view(vec![], &json!({}));
        let table_view = table_cat.view(vec![], &json!({}));

        let mut all_probes: Vec<String> = table.by_id.keys().cloned().collect();
        all_probes.extend(
            [
                "",
                "nonexistent",
                "solo-1.0",
                "pkg-b",
                "a-a-b",
                "x-resource-ffffffffffffffffffffffffffffffff",
            ]
            .into_iter()
            .map(str::to_owned),
        );

        // Verify expected key resolutions explicitly.
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some("pkg-a-b"), 0, 1, |_| true)
                .1[0]["title"],
            "Chain First (wins pkg-a-b)"
        );
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some("a-b"), 0, 1, |_| true)
                .1[0]["title"],
            "Chain Second (claims a-b)"
        );
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some("b"), 0, 1, |_| true)
                .1[0]["title"],
            "Chain Third (claims b)"
        );
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some("solo"), 0, 1, |_| true)
                .1[0]["title"],
            "Unspaced Step 1"
        );
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some("solo-2.0"), 0, 1, |_| true)
                .1[0]["title"],
            "Unspaced Step 2"
        );
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some(&empty_x_id), 0, 1, |_| true)
                .1[0]["title"],
            "Empty Authored ID"
        );
        assert_eq!(
            direct_view
                .rest_page("ValueSet", Some(&empty_x_suffix), 0, 1, |_| true)
                .1[0]["title"],
            "Spaced Collides With Empty X"
        );

        // Exhaustive parity check across every assigned ID and negative probe for both
        // `criteria = true` and `criteria = false`.
        for id in &all_probes {
            for criteria in [true, false] {
                let got = direct_view.rest_page_candidates(
                    "ValueSet",
                    Some(id),
                    None,
                    (false, criteria),
                    0,
                    1,
                    |_| true,
                    Value::clone,
                );
                let expected = table_view.rest_page_candidates(
                    "ValueSet",
                    Some(id),
                    None,
                    (false, criteria),
                    0,
                    1,
                    |_| true,
                    Value::clone,
                );
                assert_eq!(
                    got, expected,
                    "parity mismatch for id={id:?} criteria={criteria}"
                );
            }
            assert_eq!(
                direct_view.rest_read_identity("ValueSet", id),
                table_view.rest_read_identity("ValueSet", id),
                "rest_read_identity parity mismatch for id={id:?}"
            );
        }
        assert!(
            direct_cat.rest_value_sets.get().is_none(),
            "all direct ValueSet lookups must avoid initializing rest_value_sets"
        );
    }
}
