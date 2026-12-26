//! Single-pass byte-level JSON parser for FHIR operation requests and resources, producing
//! exact-sized `serde_json::Value` containers while validating UTF-8, RFC-8259 syntax,
//! `json_deep::MAX_DEPTH`, and duplicate object keys, and optionally streaming canonical
//! SHA-256 identity digests (`json_digest`) without re-serializing.
mod flat;
pub(crate) use flat::FlatUpload;
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

/// What `parse` made of a text.
pub struct Parsed {
    pub value: Value,
    /// for each `parameter[n].resource` of the outermost object asked for (`digest_of`), when
    /// it is an object: n, and its `json_digest` (digest and length of its compact text)
    pub digests: Vec<(usize, ([u8; 32], usize))>,
}

/// serde_json reads an object whose first property has this name as a raw value (feature
/// `raw_value`); such a text is left to serde_json.
const RAW_VALUE_TOKEN: &str = "$serde_json::private::RawValue";

/// Compatibility shim delegating to `parse_value_fast` and computing canonical `json_digest`
/// entries for requested `parameter[n].resource` objects. Returns `None` when `serde_json`
/// would refuse the text, an object has a duplicate key, depth exceeds `MAX_DEPTH`, or the
/// text uses serde_json's raw-value token.
pub fn parse(text: &str, digest_of: &dyn Fn(usize) -> bool) -> Option<Parsed> {
    let value = parse_value_fast(text.as_bytes())?;
    let mut digests = Vec::new();
    if let Some(params) = value
        .as_object()
        .and_then(|o| o.get("parameter"))
        .and_then(Value::as_array)
    {
        for (n, entry) in params.iter().enumerate() {
            if digest_of(n)
                && let Some(res) = entry.as_object().and_then(|o| o.get("resource"))
                && res.is_object()
            {
                digests.push((n, crate::indexed::json_digest(res)));
            }
        }
    }
    Some(Parsed { value, digests })
}

/// How many bytes of the compact text are written into the digest at a time.
const BLOCK: usize = 16 * 1024;

/// The compact text of a value as it is read, written into its digest a block at a time.
struct Canon {
    hasher: Sha256,
    buffer: Vec<u8>,
    length: usize,
    /// a value was written at this level: the next one is after a comma
    comma: bool,
}
impl Canon {
    fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            buffer: Vec::with_capacity(BLOCK),
            length: 0,
            comma: false,
        }
    }
    #[inline]
    fn put(&mut self, bytes: &[u8]) {
        if self.buffer.len() + bytes.len() <= BLOCK {
            self.buffer.extend_from_slice(bytes);
        } else {
            self.flush_with(bytes);
        }
    }
    #[inline]
    fn byte(&mut self, byte: u8) {
        if self.buffer.len() < BLOCK {
            self.buffer.push(byte);
        } else {
            self.flush_with(&[byte]);
        }
    }
    #[cold]
    fn flush_with(&mut self, bytes: &[u8]) {
        self.length += self.buffer.len();
        self.hasher.update(&self.buffer);
        self.buffer.clear();
        if bytes.len() >= BLOCK {
            self.length += bytes.len();
            self.hasher.update(bytes);
        } else {
            self.buffer.extend_from_slice(bytes);
        }
    }
    /// before a value: the comma that separates it from the one before
    fn open(&mut self) {
        if self.comma {
            self.byte(b',');
        }
    }
    /// a string as serde_json writes it: as read when it was written without escapes (such a
    /// text has no quote, backslash or control character: serde_json refuses one), else with
    /// serde_json's escapes (`"`, `\\` and the control characters, these as `\b`, `\f`,
    /// `\n`, `\r`, `\t` or `\u00XX`)
    fn string(&mut self, s: &str, as_read: bool) {
        self.byte(b'"');
        if as_read {
            self.put(s.as_bytes());
        } else {
            let bytes = s.as_bytes();
            let mut from = 0;
            for (at, &byte) in bytes.iter().enumerate() {
                let escape: &[u8] = match byte {
                    b'"' => b"\\\"",
                    b'\\' => b"\\\\",
                    0x08 => b"\\b",
                    0x0c => b"\\f",
                    b'\n' => b"\\n",
                    b'\r' => b"\\r",
                    b'\t' => b"\\t",
                    0x00..=0x1f => {
                        const HEX: &[u8; 16] = b"0123456789abcdef";
                        self.put(&bytes[from..at]);
                        self.put(&[
                            b'\\',
                            b'u',
                            b'0',
                            b'0',
                            HEX[(byte >> 4) as usize],
                            HEX[(byte & 0xf) as usize],
                        ]);
                        from = at + 1;
                        continue;
                    }
                    _ => continue,
                };
                self.put(&bytes[from..at]);
                self.put(escape);
                from = at + 1;
            }
            self.put(&bytes[from..]);
        }
        self.byte(b'"');
    }
    fn scalar(&mut self, value: &Value) {
        self.open();
        match value {
            Value::Null => self.put(b"null"),
            Value::Bool(true) => self.put(b"true"),
            Value::Bool(false) => self.put(b"false"),
            _ => {
                let mut text = Vec::with_capacity(24);
                serde_json::to_writer(&mut text, value).expect("JSON is serializable");
                self.put(&text);
            }
        }
        self.comma = true;
    }
    fn finish(mut self) -> ([u8; 32], usize) {
        self.length += self.buffer.len();
        self.hasher.update(&self.buffer);
        (self.hasher.finalize().into(), self.length)
    }
}

/// A compact string stored either as a static interned FHIR token, a validated UTF-8
/// byte range into the request's `Bytes` buffer, or a heap-allocated `Box<str>`.
#[derive(Clone, Debug)]
pub enum MetaStr {
    Static(&'static str),
    Span(u32, u32),
    Owned(Box<str>),
}

impl MetaStr {
    #[inline]
    pub fn into_owned(&self, body: &[u8]) -> Self {
        match self {
            Self::Static(s) => Self::Static(s),
            Self::Span(start, end) => {
                let s = std::str::from_utf8(&body[*start as usize..*end as usize])
                    .expect("validated UTF-8 span");
                Self::from_str_intern(s)
            }
            Self::Owned(s) => Self::Owned(s.clone()),
        }
    }

    #[inline]
    pub fn as_str<'a>(&'a self, body: &'a [u8]) -> &'a str {
        match self {
            Self::Static(s) => s,
            Self::Span(start, end) => std::str::from_utf8(&body[*start as usize..*end as usize])
                .expect("validated UTF-8 span"),
            Self::Owned(s) => s,
        }
    }

    #[inline]
    pub fn as_bytes<'a>(&'a self, body: &'a [u8]) -> &'a [u8] {
        match self {
            Self::Static(s) => s.as_bytes(),
            Self::Span(start, end) => &body[*start as usize..*end as usize],
            Self::Owned(s) => s.as_bytes(),
        }
    }

    fn intern(s: &[u8]) -> Option<&'static str> {
        match s {
            b"CodeSystem" => Some("CodeSystem"),
            b"ValueSet" => Some("ValueSet"),
            b"ConceptMap" => Some("ConceptMap"),
            b"complete" => Some("complete"),
            b"fragment" => Some("fragment"),
            b"supplement" => Some("supplement"),
            b"example" => Some("example"),
            b"not-present" => Some("not-present"),
            _ => None,
        }
    }

    pub fn from_str_intern(s: &str) -> Self {
        match Self::intern(s.as_bytes()) {
            Some(st) => Self::Static(st),
            None => Self::Owned(s.into()),
        }
    }

    #[inline]
    fn from_span(body: &[u8], start: usize, end: usize) -> Self {
        let slice = &body[start..end];
        if let Some(st) = Self::intern(slice) {
            Self::Static(st)
        } else if end <= u32::MAX as usize {
            Self::Span(start as u32, end as u32)
        } else {
            let s = std::str::from_utf8(slice).expect("validated UTF-8 span");
            Self::Owned(s.into())
        }
    }
}

/// Top-level metadata extracted from a request-supplied resource without constructing its
/// `Value` tree or `Indexed` concept tables.
#[derive(Clone, Debug, Default)]
pub struct ResourceMeta {
    pub kind: Option<MetaStr>,
    pub id: Option<MetaStr>,
    pub url: Option<MetaStr>,
    pub version: Option<MetaStr>,
    pub content: Option<MetaStr>,
    pub supplements: Option<MetaStr>,
    /// True if `resourceType == "CodeSystem" && content == "supplement"` and `supplements`
    /// base URL equals `url`.
    pub same_url_supplement: bool,
    /// The deferred scan saw a concept field requiring the general tree walker.
    /// A negative hint never bypasses the direct reader's own shape checks.
    pub complex_concepts: bool,
}

impl ResourceMeta {
    /// Detach any `MetaStr::Span` references from `body` so this metadata can be cached
    /// across requests.
    pub fn into_owned(&self, body: &[u8]) -> Self {
        Self {
            kind: self.kind.as_ref().map(|s| s.into_owned(body)),
            id: self.id.as_ref().map(|s| s.into_owned(body)),
            url: self.url.as_ref().map(|s| s.into_owned(body)),
            version: self.version.as_ref().map(|s| s.into_owned(body)),
            content: self.content.as_ref().map(|s| s.into_owned(body)),
            supplements: self.supplements.as_ref().map(|s| s.into_owned(body)),
            same_url_supplement: self.same_url_supplement,
            complex_concepts: self.complex_concepts,
        }
    }

    pub fn from_value(r: &Value) -> Self {
        let opt = |k: &str| {
            r.get(k)
                .and_then(Value::as_str)
                .map(MetaStr::from_str_intern)
        };
        let mut meta = Self {
            kind: opt("resourceType"),
            id: opt("id"),
            url: opt("url"),
            version: opt("version"),
            content: opt("content"),
            supplements: opt("supplements"),
            same_url_supplement: false,
            complex_concepts: false,
        };
        meta.finalize(&[]);
        meta
    }

    pub fn finalize(&mut self, body: &[u8]) {
        self.same_url_supplement = self.kind_bytes(body) == Some(b"CodeSystem")
            && self.content_bytes(body) == Some(b"supplement")
            && self
                .supplements_bytes(body)
                .map(|s| s.split(|&b| b == b'|').next().unwrap_or(s))
                .is_some_and(|base| base == self.url_bytes(body).unwrap_or(b""));
    }

    #[inline]
    pub fn kind_bytes<'a>(&'a self, body: &'a [u8]) -> Option<&'a [u8]> {
        self.kind.as_ref().map(|s| s.as_bytes(body))
    }
    #[inline]
    pub fn url_bytes<'a>(&'a self, body: &'a [u8]) -> Option<&'a [u8]> {
        self.url.as_ref().map(|s| s.as_bytes(body))
    }
    #[inline]
    pub fn content_bytes<'a>(&'a self, body: &'a [u8]) -> Option<&'a [u8]> {
        self.content.as_ref().map(|s| s.as_bytes(body))
    }
    #[inline]
    pub fn supplements_bytes<'a>(&'a self, body: &'a [u8]) -> Option<&'a [u8]> {
        self.supplements.as_ref().map(|s| s.as_bytes(body))
    }

    #[inline]
    pub fn kind_str<'a>(&'a self, body: &'a [u8]) -> Option<&'a str> {
        self.kind.as_ref().map(|s| s.as_str(body))
    }
    #[inline]
    pub fn id_str<'a>(&'a self, body: &'a [u8]) -> Option<&'a str> {
        self.id.as_ref().map(|s| s.as_str(body))
    }
    #[inline]
    pub fn url_str<'a>(&'a self, body: &'a [u8]) -> Option<&'a str> {
        self.url.as_ref().map(|s| s.as_str(body))
    }
    #[inline]
    pub fn version_str<'a>(&'a self, body: &'a [u8]) -> Option<&'a str> {
        self.version.as_ref().map(|s| s.as_str(body))
    }
    #[inline]
    pub fn content_str<'a>(&'a self, body: &'a [u8]) -> Option<&'a str> {
        self.content.as_ref().map(|s| s.as_str(body))
    }
    #[inline]
    pub fn supplements_str<'a>(&'a self, body: &'a [u8]) -> Option<&'a str> {
        self.supplements.as_ref().map(|s| s.as_str(body))
    }
    #[inline]
    pub fn is_indexable_tx_resource(&self, body: &[u8]) -> bool {
        !(self.kind_str(body) == Some("CodeSystem")
            && matches!(self.content_str(body), Some("example" | "not-present")))
    }
}

/// A `tx-resource` object validated in a single streaming pass without constructing `Value`.
#[derive(Clone, Debug)]
pub struct DeferredTx {
    /// Original 0-based index in `Parameters.parameter`.
    pub param_index: usize,
    /// Byte range `[start..end)` of the `resource` JSON object in `body`.
    pub range: std::ops::Range<usize>,
    /// Extracted top-level metadata.
    pub meta: ResourceMeta,
    /// When recognized by its text digest in `uploads::KNOWN`, the slot index.
    pub known_slot: Option<usize>,
}

/// Result of a `check_known` lookup for a large `tx-resource` or `valueSet`.
pub struct KnownMatch {
    /// `Some(slot)` when an already-indexed `Arc<Indexed>` was attached to `known[slot]`;
    /// `None` when only validated `ResourceMeta` was cached (for deferred `tx-resource` fast-skip).
    pub slot: Option<usize>,
    pub meta: ResourceMeta,
    /// True when the cached resource exceeds FHIR concept/contains nesting depth (100),
    /// so it must remain in `Parameters.parameter` as a placeholder for `engine.rs`.
    pub needs_nesting_refusal: bool,
}

/// Callback looking up a large upload slice in the session `KNOWN` cache.
pub type KnownLookup<'a> = &'a mut dyn FnMut(&[u8]) -> Option<KnownMatch>;
/// `(emitted_param_index, byte_range, (sha256_digest, compact_len))` for a parsed large upload.
pub type DigestedUpload = (usize, std::ops::Range<usize>, ([u8; 32], usize));

/// Options for single-pass operation JSON decoding (`parse_operation`).
pub struct ParseOpts<'a> {
    /// Defer `tx-resource` objects as validated raw slices instead of building `Value` trees.
    pub defer_tx: bool,
    /// Minimum byte size of an upload eligible for `check_known` / `digested` / `large_uploads`.
    pub upload_bytes: usize,
    /// Stream compact `json_digest` SHA-256 while parsing large uploads.
    pub need_digest: bool,
    /// Optional lookup for large uploads previously bound by a session.
    pub check_known: Option<KnownLookup<'a>>,
}

/// What `parse_operation` decoded in one pass over the request bytes.
pub struct ParsedOperation {
    pub value: Value,
    /// `(emitted_param_index, range, (digest, compact_len))` for large parsed uploads.
    pub digested: Vec<DigestedUpload>,
    /// Validated deferred `tx-resource` entries (never parsed into `Value`).
    pub deferred_tx: Vec<DeferredTx>,
    /// Original `param_index` of each emitted `valueSet` / `codeSystem` / `conceptMap`
    /// entry in `value["parameter"]`, in emitted order.
    pub resource_param_indices: Vec<usize>,
    /// `(emitted_param_index, range, known_slot)` for large `tx-resource` / `valueSet`
    /// entries kept in `value["parameter"]`.
    pub large_uploads: Vec<(usize, std::ops::Range<usize>, Option<usize>)>,
    /// Whether any exact duplicate `property` parameter entry was elided.
    pub deduped_props: bool,
}

/// Why `parse_operation` did not produce a `ParsedOperation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// First `[` or `{` that opens a level deeper than `json_deep::MAX_DEPTH`.
    TooDeep(usize),
    /// Syntax error, invalid UTF-8, duplicate property, `$serde_json::private::RawValue`,
    /// or non-object root: caller falls back to `too_deep` + `duplicates::check` + `decode`.
    Fallback,
}

/// Single-pass byte-level JSON operation parser: validates UTF-8, RFC-8259 syntax,
/// `json_deep::MAX_DEPTH`, and duplicate JSON keys in one pass; skips whitespace via
/// 32-byte SWAR; streams `tx-resource` objects without constructing `Value` trees when
/// `opts.defer_tx` is set; deduplicates repeated identical 2-key `property` parameters.
pub fn parse_operation(body: &[u8], opts: ParseOpts<'_>) -> Result<ParsedOperation, ParseError> {
    let mut reader = ByteReader::new(body);
    reader.skip_ws();
    if reader.peek() != Some(b'{') {
        return Err(ParseError::Fallback);
    }
    let mut state = OpState {
        defer_tx: opts.defer_tx,
        upload_bytes: opts.upload_bytes,
        need_digest: opts.need_digest,
        check_known: opts.check_known,
        digested: Vec::new(),
        deferred_tx: Vec::new(),
        resource_param_indices: Vec::new(),
        large_uploads: Vec::new(),
        seen_props: std::collections::HashSet::new(),
        deduped_props: false,
    };
    let value = reader.parse_root_object(&mut state)?;
    reader.skip_ws();
    if reader.pos != body.len() {
        return Err(ParseError::Fallback);
    }
    let is_parameters = value.get("resourceType").and_then(Value::as_str) == Some("Parameters");
    if !is_parameters
        && (!state.deferred_tx.is_empty() || !state.large_uploads.is_empty() || state.deduped_props)
    {
        return Err(ParseError::Fallback);
    }
    Ok(ParsedOperation {
        value,
        digested: state.digested,
        deferred_tx: state.deferred_tx,
        resource_param_indices: state.resource_param_indices,
        large_uploads: state.large_uploads,
        deduped_props: state.deduped_props,
    })
}

/// Parse a validated (or arbitrary) JSON byte slice into `Value` using the fast byte reader.
/// Returns `None` on invalid JSON, duplicate keys, excessive depth, or raw-value token.
pub fn parse_value_fast(slice: &[u8]) -> Option<Value> {
    let mut reader = ByteReader::new(slice);
    reader.skip_ws();
    let value = reader.parse_value().ok()?;
    reader.skip_ws();
    (reader.pos == slice.len()).then_some(value)
}

/// Parse a JSON byte slice into `Value` while streaming its compact `json_digest` SHA-256.
pub fn parse_value_with_digest(slice: &[u8]) -> Option<(Value, ([u8; 32], usize))> {
    let mut reader = ByteReader::new(slice);
    reader.skip_ws();
    reader.sink = Some(Canon::new());
    let value = reader.parse_value().ok()?;
    let digest = reader.sink.take().expect("sink set above").finish();
    reader.skip_ws();
    (reader.pos == slice.len()).then_some((value, digest))
}

struct OpState<'a> {
    defer_tx: bool,
    upload_bytes: usize,
    need_digest: bool,
    check_known: Option<KnownLookup<'a>>,
    digested: Vec<DigestedUpload>,
    deferred_tx: Vec<DeferredTx>,
    resource_param_indices: Vec<usize>,
    large_uploads: Vec<(usize, std::ops::Range<usize>, Option<usize>)>,
    seen_props: std::collections::HashSet<(Box<str>, Box<str>)>,
    deduped_props: bool,
}

/// Stop at controls, quotes and backslashes. A byte-only consumer can also
/// stop at non-ASCII to avoid checking UTF-8 for a plain ASCII span.
const STR_CLASS: [u8; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = match i as u8 {
            0..=31 | b'"' | b'\\' => 2,
            128.. => 1,
            _ => 0,
        };
        i += 1;
    }
    table
};

/// Fast SWAR loop for runs of 2+ whitespace bytes (e.g. multi-megabyte space padding).
#[cold]
#[inline(never)]
fn skip_ws_long(bytes: &[u8], mut i: usize) -> usize {
    const SPACES: u64 = 0x2020_2020_2020_2020;
    while i + 32 <= bytes.len() {
        let w0 = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
        let w1 = u64::from_ne_bytes(bytes[i + 8..i + 16].try_into().unwrap());
        let w2 = u64::from_ne_bytes(bytes[i + 16..i + 24].try_into().unwrap());
        let w3 = u64::from_ne_bytes(bytes[i + 24..i + 32].try_into().unwrap());
        if (w0 ^ SPACES) | (w1 ^ SPACES) | (w2 ^ SPACES) | (w3 ^ SPACES) != 0 {
            break;
        }
        i += 32;
    }
    while i + 8 <= bytes.len() {
        let w = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
        if w != SPACES {
            break;
        }
        i += 8;
    }
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\n' | b'\r' | b'\t') {
        i += 1;
    }
    i
}

/// An unescaped span stores its start offset and either the validated text
/// (`read_str`) or its end offset (`scan_str`). Escapes always use offsets in
/// the scratch string so another decoded string can grow it safely.
enum StrRef<T> {
    Span(usize, T),
    Escaped(usize, usize),
}

#[derive(Clone, Copy)]
enum NestTrack {
    None,
    ResourceRoot,
    ConceptArray(u16),
    ConceptItem(u16),
    ExpansionObj,
    ContainsArray(u16),
    ContainsItem(u16),
}

#[derive(Default)]
struct ResourceScan {
    meta: ResourceMeta,
    exceeds_fhir_nesting: bool,
}

struct ByteReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
    /// Staging buffers for exact-capacity `Value::Array` / `Value::Object` construction.
    values: Vec<Value>,
    entries: Vec<(String, Value)>,
    /// Reusable scratch buffers for zero-allocation streaming validation (`scan_tx_resource`).
    str_buf: String,
    key_arena: Vec<u8>,
    /// `(in_arena, start, end)`: unescaped keys reference `self.bytes` with zero copy.
    key_spans: Vec<(bool, usize, usize)>,
    hasher: std::hash::RandomState,
    /// Optional canonical SHA-256 sink (active only while parsing large uploads needing digest).
    sink: Option<Canon>,
}

impl<'a> ByteReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            depth: 0,
            values: Vec::new(),
            entries: Vec::new(),
            str_buf: String::new(),
            key_arena: Vec::new(),
            key_spans: Vec::new(),
            hasher: std::hash::RandomState::new(),
            sink: None,
        }
    }

    #[inline(always)]
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    #[inline(always)]
    fn skip_ws(&mut self) {
        let bytes = self.bytes;
        let mut i = self.pos;
        // Fast path for 0 or 1 whitespace byte (compact JSON or single space after `:` / `,`).
        if i < bytes.len() && matches!(bytes[i], b' ' | b'\n' | b'\r' | b'\t') {
            i += 1;
            if i < bytes.len() && matches!(bytes[i], b' ' | b'\n' | b'\r' | b'\t') {
                i = skip_ws_long(bytes, i + 1);
            }
            self.pos = i;
        }
    }

    #[inline(always)]
    fn enter(&mut self, open_at: usize) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > crate::json_deep::MAX_DEPTH {
            return Err(ParseError::TooDeep(open_at));
        }
        Ok(())
    }

    #[inline]
    fn plain_end(&self, mut i: usize, ascii_only: bool) -> usize {
        let stop = if ascii_only { 1 } else { 2 };
        while i < self.bytes.len() && STR_CLASS[self.bytes[i] as usize] < stop {
            i += 1;
        }
        i
    }

    /// Deferred keys and skipped values need only verified byte offsets.
    #[inline]
    fn scan_str(&mut self) -> Result<StrRef<usize>, ParseError> {
        if self.peek() != Some(b'"') {
            return Err(ParseError::Fallback);
        }
        let start = self.pos + 1;
        let end = self.plain_end(start, true);
        if self.bytes.get(end) == Some(&b'"') {
            self.pos = end + 1;
            return Ok(StrRef::Span(start, end));
        }
        Ok(match self.decode_str(start, end)? {
            StrRef::Span(a, s) => StrRef::Span(a, a + s.len()),
            StrRef::Escaped(a, b) => StrRef::Escaped(a, b),
        })
    }

    #[inline]
    fn read_str(&mut self) -> Result<StrRef<&'a str>, ParseError> {
        if self.peek() != Some(b'"') {
            return Err(ParseError::Fallback);
        }
        self.decode_str(self.pos + 1, self.pos + 1)
    }

    #[inline]
    fn decode_str(&mut self, start: usize, from: usize) -> Result<StrRef<&'a str>, ParseError> {
        let bytes = self.bytes;
        let i = self.plain_end(from, false);
        match bytes.get(i) {
            Some(b'"') => {
                let s = std::str::from_utf8(&bytes[start..i]).map_err(|_| ParseError::Fallback)?;
                self.pos = i + 1;
                Ok(StrRef::Span(start, s))
            }
            Some(b'\\') => self.read_escaped_str(start, i),
            _ => Err(ParseError::Fallback),
        }
    }

    #[cold]
    fn read_escaped_str(
        &mut self,
        start: usize,
        mut i: usize,
    ) -> Result<StrRef<&'a str>, ParseError> {
        let bytes = self.bytes;
        let buf_start = self.str_buf.len();
        let mut chunk_start = start;
        while i < bytes.len() {
            let b = bytes[i];
            if b < 0x20 {
                return Err(ParseError::Fallback);
            }
            if b == b'\\' || b == b'"' {
                if chunk_start < i {
                    let s = std::str::from_utf8(&bytes[chunk_start..i])
                        .map_err(|_| ParseError::Fallback)?;
                    self.str_buf.push_str(s);
                }
                if b == b'"' {
                    self.pos = i + 1;
                    return Ok(StrRef::Escaped(buf_start, self.str_buf.len()));
                }
                i += 1;
                if i >= bytes.len() {
                    return Err(ParseError::Fallback);
                }
                match bytes[i] {
                    b'"' => self.str_buf.push('"'),
                    b'\\' => self.str_buf.push('\\'),
                    b'/' => self.str_buf.push('/'),
                    b'b' => self.str_buf.push('\x08'),
                    b'f' => self.str_buf.push('\x0c'),
                    b'n' => self.str_buf.push('\n'),
                    b'r' => self.str_buf.push('\r'),
                    b't' => self.str_buf.push('\t'),
                    b'u' => {
                        let code = parse_hex4(bytes, i + 1)?;
                        i += 4;
                        let ch = if (0xD800..=0xDBFF).contains(&code) {
                            // High surrogate must be followed by \uXXXX low surrogate.
                            if i + 6 >= bytes.len() || bytes[i + 1] != b'\\' || bytes[i + 2] != b'u'
                            {
                                return Err(ParseError::Fallback);
                            }
                            let low = parse_hex4(bytes, i + 3)?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(ParseError::Fallback);
                            }
                            i += 6;
                            let cp =
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            char::from_u32(cp).ok_or(ParseError::Fallback)?
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(ParseError::Fallback);
                        } else {
                            char::from_u32(code as u32).ok_or(ParseError::Fallback)?
                        };
                        self.str_buf.push(ch);
                    }
                    _ => return Err(ParseError::Fallback),
                }
                i += 1;
                chunk_start = i;
                continue;
            }
            i += 1;
        }
        Err(ParseError::Fallback)
    }

    /// Skip over a JSON string quickly during `scan_tx_resource`, validating UTF-8,
    /// control characters, and escapes without allocating.
    #[inline]
    fn skip_str(&mut self) -> Result<(), ParseError> {
        let mark = self.str_buf.len();
        self.scan_str()?;
        self.str_buf.truncate(mark);
        Ok(())
    }

    #[inline]
    fn str_ref_as_bytes(&self, r: &StrRef<&'a str>) -> &[u8] {
        self.str_ref_as_str(r).as_bytes()
    }

    #[inline]
    fn str_ref_as_str(&self, r: &StrRef<&'a str>) -> &str {
        match *r {
            StrRef::Span(_, s) => s,
            StrRef::Escaped(a, b) => &self.str_buf[a..b],
        }
    }

    #[inline]
    fn str_ref_into_string(&mut self, r: StrRef<&'a str>) -> (String, bool) {
        match r {
            StrRef::Span(_, s) => (s.to_owned(), true),
            StrRef::Escaped(a, b) => {
                let s = self.str_buf[a..b].to_owned();
                self.str_buf.truncate(a);
                (s, false)
            }
        }
    }

    /// Scan and validate a JSON number; returns the byte span `[start..end)`.
    #[inline]
    fn scan_number_span(&mut self) -> Result<(usize, usize, bool, bool), ParseError> {
        let bytes = self.bytes;
        let start = self.pos;
        let mut i = start;
        let neg = if i < bytes.len() && bytes[i] == b'-' {
            i += 1;
            true
        } else {
            false
        };
        if i >= bytes.len() {
            return Err(ParseError::Fallback);
        }
        match bytes[i] {
            b'0' => {
                i += 1;
                if i < bytes.len() && bytes[i].is_ascii_digit() {
                    return Err(ParseError::Fallback);
                }
            }
            b'1'..=b'9' => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            _ => return Err(ParseError::Fallback),
        }
        let mut is_float = false;
        if i < bytes.len() && bytes[i] == b'.' {
            is_float = true;
            i += 1;
            if i >= bytes.len() || !bytes[i].is_ascii_digit() {
                return Err(ParseError::Fallback);
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
            is_float = true;
            i += 1;
            if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                i += 1;
            }
            if i >= bytes.len() || !bytes[i].is_ascii_digit() {
                return Err(ParseError::Fallback);
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        self.pos = i;
        Ok((start, i, neg, is_float))
    }

    #[inline]
    fn parse_number(&mut self) -> Result<Value, ParseError> {
        let (start, end, neg, is_float) = self.scan_number_span()?;
        let slice = &self.bytes[start..end];
        let val = if !is_float && end - start <= 18 {
            if !neg {
                let mut n: u64 = 0;
                for &b in slice {
                    n = n * 10 + (b - b'0') as u64;
                }
                Value::Number(n.into())
            } else if slice != b"-0" {
                let mut n: i64 = 0;
                for &b in &slice[1..] {
                    n = n * 10 + (b - b'0') as i64;
                }
                Value::Number((-n).into())
            } else {
                let num: Number =
                    serde_json::from_slice(slice).map_err(|_| ParseError::Fallback)?;
                Value::Number(num)
            }
        } else {
            let num: Number = serde_json::from_slice(slice).map_err(|_| ParseError::Fallback)?;
            Value::Number(num)
        };
        if let Some(sink) = &mut self.sink {
            sink.scalar(&val);
        }
        Ok(val)
    }

    #[inline]
    fn skip_number(&mut self) -> Result<(), ParseError> {
        let (start, end, _neg, is_float) = self.scan_number_span()?;
        if is_float || end - start > 18 {
            let slice = &self.bytes[start..end];
            let _: Number = serde_json::from_slice(slice).map_err(|_| ParseError::Fallback)?;
        }
        Ok(())
    }

    /// Parse any JSON value into `serde_json::Value` (checking `MAX_DEPTH`, duplicate keys,
    /// and `$serde_json::private::RawValue`, and feeding `self.sink` when active).
    fn parse_value(&mut self) -> Result<Value, ParseError> {
        match self.peek().ok_or(ParseError::Fallback)? {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => {
                let r = self.read_str()?;
                let (s, as_read) = self.str_ref_into_string(r);
                if let Some(sink) = &mut self.sink {
                    sink.open();
                    sink.string(&s, as_read);
                    sink.comma = true;
                }
                Ok(Value::String(s))
            }
            b't' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"true") {
                    self.pos += 4;
                    if let Some(sink) = &mut self.sink {
                        sink.open();
                        sink.put(b"true");
                        sink.comma = true;
                    }
                    Ok(Value::Bool(true))
                } else {
                    Err(ParseError::Fallback)
                }
            }
            b'f' => {
                if self.bytes.get(self.pos..self.pos + 5) == Some(b"false") {
                    self.pos += 5;
                    if let Some(sink) = &mut self.sink {
                        sink.open();
                        sink.put(b"false");
                        sink.comma = true;
                    }
                    Ok(Value::Bool(false))
                } else {
                    Err(ParseError::Fallback)
                }
            }
            b'n' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
                    self.pos += 4;
                    if let Some(sink) = &mut self.sink {
                        sink.open();
                        sink.put(b"null");
                        sink.comma = true;
                    }
                    Ok(Value::Null)
                } else {
                    Err(ParseError::Fallback)
                }
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(ParseError::Fallback),
        }
    }

    fn parse_array(&mut self) -> Result<Value, ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // consume '['
        if let Some(sink) = &mut self.sink {
            sink.open();
            sink.byte(b'[');
            sink.comma = false;
        }
        let start = self.values.len();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            if let Some(sink) = &mut self.sink {
                sink.byte(b']');
                sink.comma = true;
            }
            self.depth -= 1;
            return Ok(Value::Array(Vec::new()));
        }
        loop {
            let val = self.parse_value()?;
            self.values.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(ParseError::Fallback),
            }
        }
        if let Some(sink) = &mut self.sink {
            sink.byte(b']');
            sink.comma = true;
        }
        self.depth -= 1;
        Ok(Value::Array(self.values.drain(start..).collect()))
    }

    fn parse_object(&mut self) -> Result<Value, ParseError> {
        self.parse_object_with(|reader, _, _| reader.parse_value())
    }

    fn parse_object_with(
        &mut self,
        mut member: impl FnMut(&mut Self, &str, usize) -> Result<Value, ParseError>,
    ) -> Result<Value, ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // consume '{'
        if let Some(sink) = &mut self.sink {
            sink.open();
            sink.byte(b'{');
            sink.comma = false;
        }
        let start = self.entries.len();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            if let Some(sink) = &mut self.sink {
                sink.byte(b'}');
                sink.comma = true;
            }
            self.depth -= 1;
            return Ok(Value::Object(Map::new()));
        }
        let mut first = true;
        loop {
            let r = self.read_str()?;
            let (key, as_read) = self.str_ref_into_string(r);
            if first && key == RAW_VALUE_TOKEN {
                return Err(ParseError::Fallback);
            }
            first = false;
            if let Some(sink) = &mut self.sink {
                sink.open();
                sink.string(&key, as_read);
                sink.byte(b':');
                sink.comma = false;
            }
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(ParseError::Fallback);
            }
            self.pos += 1;
            self.skip_ws();
            let val = member(self, &key, self.entries.len() - start)?;
            self.entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(ParseError::Fallback),
            }
        }
        if let Some(sink) = &mut self.sink {
            sink.byte(b'}');
            sink.comma = true;
        }
        let mut object = Map::with_capacity(self.entries.len() - start);
        for (key, val) in self.entries.drain(start..) {
            if object.insert(key, val).is_some() {
                return Err(ParseError::Fallback);
            }
        }
        self.depth -= 1;
        Ok(Value::Object(object))
    }

    /// Parse the root JSON object of an operation request, giving special handling to
    /// its top-level `"parameter"` array.
    fn parse_root_object(&mut self, state: &mut OpState<'_>) -> Result<Value, ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // consume '{'
        let start = self.entries.len();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(Value::Object(Map::new()));
        }
        let mut first = true;
        loop {
            let r = self.read_str()?;
            let (key, _) = self.str_ref_into_string(r);
            if first && key == RAW_VALUE_TOKEN {
                return Err(ParseError::Fallback);
            }
            first = false;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(ParseError::Fallback);
            }
            self.pos += 1;
            self.skip_ws();
            let val = if key == "parameter" && self.peek() == Some(b'[') {
                self.parse_parameter_array(state)?
            } else {
                self.parse_value()?
            };
            self.entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(ParseError::Fallback),
            }
        }
        let mut object = Map::with_capacity(self.entries.len() - start);
        for (key, val) in self.entries.drain(start..) {
            if object.insert(key, val).is_some() {
                return Err(ParseError::Fallback);
            }
        }
        self.depth -= 1;
        Ok(Value::Object(object))
    }

    fn parse_parameter_array(&mut self, state: &mut OpState<'_>) -> Result<Value, ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // consume '['
        let mut params = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(Value::Array(params));
        }
        let mut param_index = 0usize;
        loop {
            if self.peek() == Some(b'{') {
                self.parse_parameter_entry(param_index, &mut params, state)?;
            } else {
                let val = self.parse_value()?;
                params.push(val);
            }
            param_index += 1;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(ParseError::Fallback),
            }
        }
        self.depth -= 1;
        Ok(Value::Array(params))
    }

    /// Parse one object element of `Parameters.parameter`.
    /// Fast paths:
    /// - Exact repeated 2-key `{"name":"property","value...":"<str>"}`: elided without allocation.
    /// - `{"name":"tx-resource","resource":{...}}` (and reversed key order): validated in-place
    ///   via zero-allocation `scan_tx_resource` and recorded in `state.deferred_tx` when
    ///   `state.defer_tx` is enabled and FHIR nesting depth <= 100.
    /// - Large `tx-resource` / `valueSet` recognized in `check_known`: replaced with placeholder.
    fn parse_parameter_entry(
        &mut self,
        param_index: usize,
        params: &mut Vec<Value>,
        state: &mut OpState<'_>,
    ) -> Result<(), ParseError> {
        let entry_start = self.pos;
        let saved_depth = self.depth;

        // Try ultra-fast 2-key path when first key is `"name"` (99%+ of Parameters entries).
        if let Some(handled) = self.try_fast_parameter_entry(param_index, params, state)? {
            if handled {
                return Ok(());
            }
            // Rewind cleanly and fall through to general parameter object parser.
            self.pos = entry_start;
            self.depth = saved_depth;
        }

        self.parse_general_parameter_entry(param_index, params, state)
    }

    /// Attempts fast handling for the common `"name"`-first shapes:
    /// 1) `{"name":"property","value...":"<str>"}` (deduplication)
    /// 2) `{"name":"tx-resource","resource":{...}}` (streaming defer or known placeholder)
    ///
    /// Returns `Ok(Some(true))` if handled, `Ok(Some(false))` to rewind and use general parser.
    fn try_fast_parameter_entry(
        &mut self,
        param_index: usize,
        params: &mut Vec<Value>,
        state: &mut OpState<'_>,
    ) -> Result<Option<bool>, ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // '{'
        self.skip_ws();
        if self.peek() != Some(b'"') {
            return Ok(Some(false));
        }
        let k1 = self.read_str()?;
        let is_name_key = self.str_ref_as_bytes(&k1) == b"name";
        if let StrRef::Escaped(a, _) = k1 {
            self.str_buf.truncate(a);
        }
        if !is_name_key {
            return Ok(Some(false));
        }
        self.skip_ws();
        if self.peek() != Some(b':') {
            return Err(ParseError::Fallback);
        }
        self.pos += 1;
        self.skip_ws();
        if self.peek() != Some(b'"') {
            return Ok(Some(false));
        }
        let v1 = self.read_str()?;
        let kind_tag = match self.str_ref_as_bytes(&v1) {
            b"tx-resource" => 1u8,
            b"property" => 2u8,
            _ => 0u8,
        };
        if let StrRef::Escaped(a, _) = v1 {
            self.str_buf.truncate(a);
        }
        if kind_tag == 0 {
            return Ok(Some(false));
        }
        self.skip_ws();
        if self.peek() != Some(b',') {
            return Ok(Some(false));
        }
        self.pos += 1;
        self.skip_ws();
        if self.peek() != Some(b'"') {
            return Ok(Some(false));
        }
        let k2 = self.read_str()?;
        if kind_tag == 2 {
            // Possible `{"name":"property","value...":"<str>"}`.
            let k2_ok = self.str_ref_as_bytes(&k2).starts_with(b"value");
            if !k2_ok {
                if let StrRef::Escaped(a, _) = k2 {
                    self.str_buf.truncate(a);
                }
                return Ok(Some(false));
            }
            self.skip_ws();
            if self.peek() != Some(b':') {
                if let StrRef::Escaped(a, _) = k2 {
                    self.str_buf.truncate(a);
                }
                return Err(ParseError::Fallback);
            }
            self.pos += 1;
            self.skip_ws();
            if self.peek() != Some(b'"') {
                if let StrRef::Escaped(a, _) = k2 {
                    self.str_buf.truncate(a);
                }
                return Ok(Some(false));
            }
            let v2 = self.read_str()?;
            // Check closing '}' before mutating `seen_props`!
            self.skip_ws();
            if self.peek() != Some(b'}') {
                if let StrRef::Escaped(a, _) = v2 {
                    self.str_buf.truncate(a);
                }
                if let StrRef::Escaped(a, _) = k2 {
                    self.str_buf.truncate(a);
                }
                return Ok(Some(false));
            }
            let already_seen = {
                let k2_b = self.str_ref_as_bytes(&k2);
                let v2_b = self.str_ref_as_bytes(&v2);
                if state.seen_props.len() <= 8 {
                    state
                        .seen_props
                        .iter()
                        .any(|(k, v)| k.as_bytes() == k2_b && v.as_bytes() == v2_b)
                } else {
                    let k2_s = self.str_ref_as_str(&k2);
                    let v2_s = self.str_ref_as_str(&v2);
                    let pair: (Box<str>, Box<str>) = (k2_s.into(), v2_s.into());
                    state.seen_props.contains(&pair)
                }
            };
            if already_seen {
                if let StrRef::Escaped(a, _) = v2 {
                    self.str_buf.truncate(a);
                }
                if let StrRef::Escaped(a, _) = k2 {
                    self.str_buf.truncate(a);
                }
                self.pos += 1; // consume '}'
                self.depth -= 1;
                state.deduped_props = true;
                return Ok(Some(true));
            }
            // Note: truncate in reverse order (v2 before k2) if escaped.
            let (v2_owned, _) = self.str_ref_into_string(v2);
            let (k2_owned, _) = self.str_ref_into_string(k2);
            state
                .seen_props
                .insert((k2_owned.as_str().into(), v2_owned.as_str().into()));
            let mut obj = Map::with_capacity(2);
            obj.insert("name".to_owned(), Value::String("property".to_owned()));
            obj.insert(k2_owned, Value::String(v2_owned));
            params.push(Value::Object(obj));
            self.pos += 1; // consume '}'
            self.depth -= 1;
            return Ok(Some(true));
        }

        // kind_tag == 1: `{"name":"tx-resource", ...}`
        let is_resource_key = self.str_ref_as_bytes(&k2) == b"resource";
        if let StrRef::Escaped(a, _) = k2 {
            self.str_buf.truncate(a);
        }
        if !is_resource_key {
            return Ok(Some(false));
        }
        self.skip_ws();
        if self.peek() != Some(b':') {
            return Err(ParseError::Fallback);
        }
        self.pos += 1;
        self.skip_ws();
        if self.peek() != Some(b'{') {
            return Ok(Some(false));
        }
        let res_start = self.pos;

        // 1) Check `uploads::KNOWN` if active and remaining bytes >= threshold.
        // Sessionless (`defer_tx`) checks slices >= 4 KB (matching JS RawUploadCache);
        // session requests keep `upload_bytes` (32 KB).
        let known_min = if state.defer_tx {
            state.upload_bytes.min(4 * 1024)
        } else {
            state.upload_bytes
        };
        if state.check_known.is_some() && self.bytes.len() - res_start >= known_min {
            let res_end = scan_container_end(self.bytes, res_start, self.depth)?;
            if res_end - res_start >= known_min
                && let Some(check) = state.check_known.as_deref_mut()
                && let Some(km) = check(&self.bytes[res_start..res_end])
                && (km.slot.is_some() || (state.defer_tx && !km.needs_nesting_refusal))
            {
                self.pos = res_end;
                self.skip_ws();
                if self.peek() != Some(b'}') {
                    // Extra keys on parameter object: fall back to general parser.
                    return Ok(Some(false));
                }
                self.pos += 1; // '}'
                self.depth -= 1;
                if state.defer_tx && !km.needs_nesting_refusal {
                    state.deferred_tx.push(DeferredTx {
                        param_index,
                        range: res_start..res_end,
                        meta: km.meta,
                        known_slot: km.slot,
                    });
                } else {
                    let slot = km.slot.expect("checked above");
                    let emitted = params.len();
                    let mut obj = Map::with_capacity(2);
                    obj.insert("name".to_owned(), Value::String("tx-resource".to_owned()));
                    obj.insert("resource".to_owned(), crate::placeholder(slot));
                    params.push(Value::Object(obj));
                    state.resource_param_indices.push(param_index);
                    state
                        .large_uploads
                        .push((emitted, res_start..res_end, Some(slot)));
                }
                return Ok(Some(true));
            }
        }

        // 2) If `defer_tx` is on, stream-validate and extract `ResourceMeta` with zero `Value` allocation.
        if state.defer_tx {
            let (meta, exceeds_fhir_nesting) = self.scan_tx_resource()?;
            let res_end = self.pos;
            self.skip_ws();
            if self.peek() == Some(b'}') && !exceeds_fhir_nesting {
                self.pos += 1; // '}'
                self.depth -= 1;
                state.deferred_tx.push(DeferredTx {
                    param_index,
                    range: res_start..res_end,
                    meta,
                    known_slot: None,
                });
                return Ok(Some(true));
            }
            // Either extra keys after `resource` or FHIR nesting depth > 100: rewind to general parser.
            return Ok(Some(false));
        }

        // `defer_tx == false` (session with x-cache-id header): use general parser so Canon digest runs.
        Ok(Some(false))
    }

    fn parse_general_parameter_entry(
        &mut self,
        param_index: usize,
        params: &mut Vec<Value>,
        state: &mut OpState<'_>,
    ) -> Result<(), ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // '{'
        let start = self.entries.len();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            params.push(Value::Object(Map::new()));
            return Ok(());
        }
        let mut first = true;
        let mut param_name: Option<String> = None;
        type ParsedResInfo = (
            std::ops::Range<usize>,
            Option<usize>,
            Option<([u8; 32], usize)>,
        );
        let mut res_info: Option<ParsedResInfo> = None;
        // If `"resource"` appears before `"name"` and `state.defer_tx` is enabled, we can
        // stream-scan it once and only parse to `Value` if `"name"` is not `"tx-resource"`.
        let mut scanned_before_name: Option<(std::ops::Range<usize>, ResourceMeta, bool)> = None;
        let mut res_entry_offset: Option<usize> = None;

        loop {
            let r = self.read_str()?;
            let (key, _) = self.str_ref_into_string(r);
            if first && key == RAW_VALUE_TOKEN {
                return Err(ParseError::Fallback);
            }
            first = false;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(ParseError::Fallback);
            }
            self.pos += 1;
            self.skip_ws();

            let val = if key == "resource" && self.peek() == Some(b'{') {
                let res_start = self.pos;
                let maybe_upload = matches!(
                    param_name.as_deref(),
                    Some("tx-resource" | "valueSet") | None
                );
                let mut matched_known = None;
                if maybe_upload
                    && state.check_known.is_some()
                    && self.bytes.len() - res_start >= state.upload_bytes
                {
                    let res_end = scan_container_end(self.bytes, res_start, self.depth)?;
                    if res_end - res_start >= state.upload_bytes
                        && let Some(check) = state.check_known.as_deref_mut()
                        && let Some(km) = check(&self.bytes[res_start..res_end])
                        && let Some(slot) = km.slot
                    {
                        matched_known = Some((res_end, slot));
                    }
                }
                if let Some((res_end, slot)) = matched_known {
                    self.pos = res_end;
                    res_info = Some((res_start..res_end, Some(slot), None));
                    res_entry_offset = Some(self.entries.len() - start);
                    crate::placeholder(slot)
                } else if param_name.is_none() && state.defer_tx {
                    let (meta, exceeds_fhir) = self.scan_tx_resource()?;
                    let res_end = self.pos;
                    scanned_before_name = Some((res_start..res_end, meta, exceeds_fhir));
                    res_entry_offset = Some(self.entries.len() - start);
                    Value::Null // replaced if name != "tx-resource"
                } else {
                    let want_digest = state.need_digest
                        && maybe_upload
                        && self.bytes.len() - res_start >= state.upload_bytes;
                    if want_digest {
                        self.sink = Some(Canon::new());
                    }
                    let v = self.parse_value()?;
                    let digest = if want_digest {
                        Some(self.sink.take().expect("sink set above").finish())
                    } else {
                        None
                    };
                    let res_end = self.pos;
                    let digest = digest.filter(|_| res_end - res_start >= state.upload_bytes);
                    res_info = Some((res_start..res_end, None, digest));
                    res_entry_offset = Some(self.entries.len() - start);
                    v
                }
            } else {
                let v = self.parse_value()?;
                if key == "name"
                    && param_name.is_none()
                    && let Some(s) = v.as_str()
                {
                    param_name = Some(s.to_owned());
                }
                v
            };

            self.entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(ParseError::Fallback),
            }
        }
        self.depth -= 1;

        let entry_count = self.entries.len() - start;

        // If we matched a known placeholder BEFORE seeing `"name"`, verify `"name"` actually
        // qualifies (`tx-resource` or `valueSet`); otherwise parse the resource normally.
        if let Some((ref range, Some(_), _)) = res_info
            && !matches!(param_name.as_deref(), Some("tx-resource" | "valueSet"))
            && let Some(off) = res_entry_offset
        {
            let slice = &self.bytes[range.clone()];
            let v = parse_value_fast(slice).ok_or(ParseError::Fallback)?;
            self.entries[start + off].1 = v;
            res_info = None;
        }

        // Check duplicate keys in the parameter object!
        // If `scanned_before_name` is `Some` and `name == "tx-resource"` and `entry_count == 2`
        // and `!exceeds_fhir`, we can defer without building `Value`!
        if let Some((range, meta, exceeds_fhir)) = scanned_before_name {
            if param_name.as_deref() == Some("tx-resource")
                && entry_count == 2
                && !exceeds_fhir
                && self.entries[start].0 != self.entries[start + 1].0
            {
                self.entries.truncate(start);
                state.deferred_tx.push(DeferredTx {
                    param_index,
                    range,
                    meta,
                    known_slot: None,
                });
                return Ok(());
            }
            // Otherwise materialize that scanned slice into `Value` (computing digest if needed).
            if let Some(off) = res_entry_offset {
                let slice = &self.bytes[range.clone()];
                let want_digest = state.need_digest
                    && matches!(param_name.as_deref(), Some("tx-resource" | "valueSet"))
                    && range.len() >= state.upload_bytes;
                let (v, digest) = if want_digest {
                    let (v, d) = parse_value_with_digest(slice).ok_or(ParseError::Fallback)?;
                    (v, Some(d))
                } else {
                    (parse_value_fast(slice).ok_or(ParseError::Fallback)?, None)
                };
                self.entries[start + off].1 = v;
                res_info = Some((range, None, digest));
            }
        }

        let mut object = Map::with_capacity(entry_count);
        for (key, val) in self.entries.drain(start..) {
            if object.insert(key, val).is_some() {
                return Err(ParseError::Fallback);
            }
        }

        // Also deduplicate reversed-order 2-key `{"valueCode":"...","name":"property"}`.
        if param_name.as_deref() == Some("property")
            && object.len() == 2
            && let Some((vk, Value::String(vv))) =
                object.iter().find(|(k, _)| k.starts_with("value"))
        {
            let pair: (Box<str>, Box<str>) = (vk.as_str().into(), vv.as_str().into());
            if !state.seen_props.insert(pair) {
                state.deduped_props = true;
                return Ok(());
            }
        }

        let emitted = params.len();
        if matches!(
            param_name.as_deref(),
            Some("tx-resource" | "valueSet" | "codeSystem" | "conceptMap")
        ) && object.contains_key("resource")
        {
            state.resource_param_indices.push(param_index);
        }
        if matches!(param_name.as_deref(), Some("tx-resource" | "valueSet"))
            && let Some((range, known_slot, digest)) = res_info
            && range.len() >= state.upload_bytes
        {
            state
                .large_uploads
                .push((emitted, range.clone(), known_slot));
            if let Some(d) = digest {
                state.digested.push((emitted, range, d));
            }
        }
        params.push(Value::Object(object));
        Ok(())
    }

    /// Zero-allocation streaming validator & top-level metadata extractor for a `tx-resource`
    /// JSON object starting at `self.pos` (`b'{'`).
    /// Guarantees: valid UTF-8, valid RFC-8259 JSON, depth <= `MAX_DEPTH`, no duplicate keys
    /// in any nested object, no `$serde_json::private::RawValue`, and tracks FHIR
    /// `CodeSystem.concept` / `ValueSet.expansion.contains` nesting > 100.
    fn scan_tx_resource(&mut self) -> Result<(ResourceMeta, bool), ParseError> {
        let mut scan = ResourceScan::default();
        self.scan_object_tx(NestTrack::ResourceRoot, &mut scan)?;
        scan.meta.finalize(self.bytes);
        Ok((scan.meta, scan.exceeds_fhir_nesting))
    }

    fn scan_value_tx(
        &mut self,
        track: NestTrack,
        scan: &mut ResourceScan,
    ) -> Result<(), ParseError> {
        match self.peek().ok_or(ParseError::Fallback)? {
            b'{' => self.scan_object_tx(track, scan),
            b'[' => self.scan_array_tx(track, scan),
            b'"' => self.skip_str(),
            b't' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"true") {
                    self.pos += 4;
                    Ok(())
                } else {
                    Err(ParseError::Fallback)
                }
            }
            b'f' => {
                if self.bytes.get(self.pos..self.pos + 5) == Some(b"false") {
                    self.pos += 5;
                    Ok(())
                } else {
                    Err(ParseError::Fallback)
                }
            }
            b'n' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
                    self.pos += 4;
                    Ok(())
                } else {
                    Err(ParseError::Fallback)
                }
            }
            b'-' | b'0'..=b'9' => self.skip_number(),
            _ => Err(ParseError::Fallback),
        }
    }

    fn scan_array_tx(
        &mut self,
        track: NestTrack,
        scan: &mut ResourceScan,
    ) -> Result<(), ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // '['
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(());
        }
        let item_track = match track {
            NestTrack::ConceptArray(n) => {
                if n as usize > crate::parameter_policy::MAX_NESTING_DEPTH {
                    scan.exceeds_fhir_nesting = true;
                }
                NestTrack::ConceptItem(n)
            }
            NestTrack::ContainsArray(n) => {
                if n as usize > crate::parameter_policy::MAX_NESTING_DEPTH {
                    scan.exceeds_fhir_nesting = true;
                }
                NestTrack::ContainsItem(n)
            }
            _ => NestTrack::None,
        };
        loop {
            self.scan_value_tx(item_track, scan)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(ParseError::Fallback),
            }
        }
        self.depth -= 1;
        Ok(())
    }

    fn scan_object_tx(
        &mut self,
        track: NestTrack,
        scan: &mut ResourceScan,
    ) -> Result<(), ParseError> {
        self.enter(self.pos)?;
        self.pos += 1; // '{'
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(());
        }
        let spans_start = self.key_spans.len();
        let arena_start = self.key_arena.len();
        let mut many: Option<hashbrown::HashTable<usize>> = None;
        let mut first = true;
        loop {
            let kref = self.scan_str()?;
            // Unescaped keys reference `self.bytes` directly (zero copy); escaped keys copy
            // into `self.key_arena` so `self.str_buf` stays free for nested values.
            let span: (bool, usize, usize) = match kref {
                StrRef::Span(a, b) => (false, a, b),
                StrRef::Escaped(a, b) => {
                    let ka_start = self.key_arena.len();
                    self.key_arena
                        .extend_from_slice(&self.str_buf.as_bytes()[a..b]);
                    let ka_end = self.key_arena.len();
                    self.str_buf.truncate(a);
                    (true, ka_start, ka_end)
                }
            };
            let this_key = if span.0 {
                &self.key_arena[span.1..span.2]
            } else {
                &self.bytes[span.1..span.2]
            };
            if first && this_key == RAW_VALUE_TOKEN.as_bytes() {
                self.key_spans.truncate(spans_start);
                self.key_arena.truncate(arena_start);
                return Err(ParseError::Fallback);
            }
            first = false;

            // Duplicate-key check: linear scan for <= 16 keys (zero alloc), hash table past 16.
            let duplicate = if let Some(table) = &mut many {
                let hash = std::hash::BuildHasher::hash_one(&self.hasher, this_key);
                let spans = &self.key_spans;
                let arena = &self.key_arena;
                let bytes = self.bytes;
                let hasher = &self.hasher;
                match table.entry(
                    hash,
                    |&idx| {
                        let s = spans[idx];
                        let k = if s.0 {
                            &arena[s.1..s.2]
                        } else {
                            &bytes[s.1..s.2]
                        };
                        k == this_key
                    },
                    |&idx| {
                        let s = spans[idx];
                        let k = if s.0 {
                            &arena[s.1..s.2]
                        } else {
                            &bytes[s.1..s.2]
                        };
                        std::hash::BuildHasher::hash_one(hasher, k)
                    },
                ) {
                    hashbrown::hash_table::Entry::Occupied(_) => true,
                    hashbrown::hash_table::Entry::Vacant(e) => {
                        e.insert(self.key_spans.len());
                        false
                    }
                }
            } else {
                let mut dup = false;
                let this_len = this_key.len();
                for &(in_arena, a, b) in &self.key_spans[spans_start..] {
                    if b - a == this_len {
                        let k = if in_arena {
                            &self.key_arena[a..b]
                        } else {
                            &self.bytes[a..b]
                        };
                        if k == this_key {
                            dup = true;
                            break;
                        }
                    }
                }
                dup
            };
            if duplicate {
                self.key_spans.truncate(spans_start);
                self.key_arena.truncate(arena_start);
                return Err(ParseError::Fallback);
            }
            self.key_spans.push(span);
            if many.is_none() && self.key_spans.len() - spans_start > 16 {
                let mut table = hashbrown::HashTable::with_capacity(32);
                for idx in spans_start..self.key_spans.len() {
                    let s = self.key_spans[idx];
                    let k = if s.0 {
                        &self.key_arena[s.1..s.2]
                    } else {
                        &self.bytes[s.1..s.2]
                    };
                    let h = std::hash::BuildHasher::hash_one(&self.hasher, k);
                    table.insert_unique(h, idx, |&i| {
                        let s = self.key_spans[i];
                        let k = if s.0 {
                            &self.key_arena[s.1..s.2]
                        } else {
                            &self.bytes[s.1..s.2]
                        };
                        std::hash::BuildHasher::hash_one(&self.hasher, k)
                    });
                }
                many = Some(table);
            }

            // Compute child tracking and optional metadata field before advancing `self`.
            let (child_track, meta_field) = {
                let k = if span.0 {
                    &self.key_arena[span.1..span.2]
                } else {
                    &self.bytes[span.1..span.2]
                };
                let ct = match track {
                    NestTrack::ResourceRoot => match k {
                        b"concept" => NestTrack::ConceptArray(1),
                        b"expansion" => NestTrack::ExpansionObj,
                        _ => NestTrack::None,
                    },
                    NestTrack::ConceptItem(n) => {
                        if !matches!(k, b"code" | b"display" | b"definition") {
                            scan.meta.complex_concepts = true;
                        }
                        if k == b"concept" {
                            NestTrack::ConceptArray(n.saturating_add(1))
                        } else {
                            NestTrack::None
                        }
                    }
                    NestTrack::ExpansionObj => {
                        if k == b"contains" {
                            NestTrack::ContainsArray(1)
                        } else {
                            NestTrack::None
                        }
                    }
                    NestTrack::ContainsItem(n) => {
                        if k == b"contains" {
                            NestTrack::ContainsArray(n.saturating_add(1))
                        } else {
                            NestTrack::None
                        }
                    }
                    _ => NestTrack::None,
                };
                let mf = if matches!(track, NestTrack::ResourceRoot) {
                    match k {
                        b"resourceType" => 1u8,
                        b"id" => 2,
                        b"url" => 3,
                        b"version" => 4,
                        b"content" => 5,
                        b"supplements" => 6,
                        _ => 0,
                    }
                } else {
                    0
                };
                (ct, mf)
            };

            self.skip_ws();
            if self.peek() != Some(b':') {
                self.key_spans.truncate(spans_start);
                self.key_arena.truncate(arena_start);
                return Err(ParseError::Fallback);
            }
            self.pos += 1;
            self.skip_ws();

            if meta_field != 0 && self.peek() == Some(b'"') {
                let vref = self.read_str()?;
                let ms = match vref {
                    StrRef::Span(a, s) => MetaStr::from_span(self.bytes, a, a + s.len()),
                    StrRef::Escaped(a, b) => {
                        let s = &self.str_buf[a..b];
                        let m = MetaStr::from_str_intern(s);
                        self.str_buf.truncate(a);
                        m
                    }
                };
                let m = &mut scan.meta;
                match meta_field {
                    1 => m.kind = Some(ms),
                    2 => m.id = Some(ms),
                    3 => m.url = Some(ms),
                    4 => m.version = Some(ms),
                    5 => m.content = Some(ms),
                    6 => m.supplements = Some(ms),
                    _ => {}
                }
            } else {
                self.scan_value_tx(child_track, scan)?;
            }

            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    self.key_spans.truncate(spans_start);
                    self.key_arena.truncate(arena_start);
                    return Err(ParseError::Fallback);
                }
            }
        }
        self.key_spans.truncate(spans_start);
        self.key_arena.truncate(arena_start);
        self.depth -= 1;
        Ok(())
    }
}

#[inline]
fn parse_hex4(bytes: &[u8], at: usize) -> Result<u16, ParseError> {
    if at + 4 > bytes.len() {
        return Err(ParseError::Fallback);
    }
    let mut val = 0u16;
    for &b in &bytes[at..at + 4] {
        let d = match b {
            b'0'..=b'9' => (b - b'0') as u16,
            b'a'..=b'f' => (b - b'a' + 10) as u16,
            b'A'..=b'F' => (b - b'A' + 10) as u16,
            _ => return Err(ParseError::Fallback),
        };
        val = (val << 4) | d;
    }
    Ok(val)
}

/// Find the byte position right after the JSON object or array starting at `at`,
/// enforcing `json_deep::MAX_DEPTH` with `outer` surrounding open containers.
fn scan_container_end(text: &[u8], mut at: usize, outer: usize) -> Result<usize, ParseError> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    let has = |word: u64, byte: u8| {
        let x = word ^ (ONES * u64::from(byte));
        x.wrapping_sub(ONES) & !x & HIGHS != 0
    };
    let mut depth = 0usize;
    while at < text.len() {
        match text[at] {
            b'"' => {
                let mut j = at + 1;
                loop {
                    while j + 8 <= text.len() {
                        let w = u64::from_le_bytes(text[j..j + 8].try_into().unwrap());
                        if has(w, b'"') || has(w, b'\\') {
                            break;
                        }
                        j += 8;
                    }
                    while j < text.len() && text[j] != b'"' && text[j] != b'\\' {
                        j += 1;
                    }
                    if j >= text.len() {
                        return Err(ParseError::Fallback);
                    }
                    if text[j] == b'"' {
                        break;
                    }
                    j += 2;
                }
                at = j + 1;
                continue;
            }
            b'{' | b'[' => {
                depth += 1;
                if outer + depth > crate::json_deep::MAX_DEPTH {
                    return Err(ParseError::TooDeep(at));
                }
            }
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(at + 1);
                }
            }
            _ => {}
        }
        at += 1;
    }
    Err(ParseError::Fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
    use std::fmt;

    /// 0 read by both, 1 refused for a property twice (or the raw-value name), 2 refused by both
    fn same_as_serde(text: &str) -> usize {
        let all = |_: usize| true;
        // (both as a request's text is read: bounded by `json_deep` first, without serde_json's
        // own nesting limit. `parse` is the reference reading the request readers are compared
        // with, and no request's reader: through serde_json's reader it takes some 4 KiB of
        // stack a level unoptimised, so a text past the bound, which it reads to
        // `json_deep::MAX_DEPTH` + 1 levels before refusing it, would take more than a test
        // thread's 2 MiB.)
        let too_deep = crate::json_deep::too_deep(text.as_bytes());
        let ours = too_deep.is_none().then(|| parse(text, &all)).flatten();
        let theirs = match too_deep {
            Some(_) => Err(serde_json::from_str::<Value>("[").unwrap_err()),
            None => crate::json_deep::from_str::<Value>(text),
        };
        let duplicated = crate::json_parse::tests::has_duplicate(text);
        match (&ours, &theirs) {
            (Some(parsed), Ok(value)) => {
                assert_eq!(&parsed.value, value, "{text}");
                // the same order of properties, and so the same compact text
                assert_eq!(
                    serde_json::to_string(&parsed.value).unwrap(),
                    serde_json::to_string(value).unwrap(),
                    "{text}"
                );
                assert!(!duplicated, "{text}");
                let resources: Vec<(usize, &Value)> = value["parameter"]
                    .as_array()
                    .map(|entries| {
                        entries
                            .iter()
                            .enumerate()
                            .filter(|(_, e)| e["resource"].is_object())
                            .map(|(n, e)| (n, &e["resource"]))
                            .collect()
                    })
                    .unwrap_or_default();
                if value.is_object() {
                    assert_eq!(parsed.digests.len(), resources.len(), "{text}");
                    for ((n, digest), (m, resource)) in parsed.digests.iter().zip(&resources) {
                        assert_eq!(n, m, "{text}");
                        assert_eq!(*digest, crate::indexed::json_digest(resource), "{text}");
                    }
                }
                0
            }
            (None, Ok(_)) => {
                assert!(
                    duplicated || text.contains(RAW_VALUE_TOKEN),
                    "refused but serde_json reads it: {text}"
                );
                1
            }
            (Some(_), Err(error)) => panic!("read, but serde_json refuses it ({error}): {text}"),
            (None, Err(_)) => 2,
        }
    }

    /// whether an object of the text has a property twice (by its decoded name)
    pub(super) fn has_duplicate(text: &str) -> bool {
        // serde_json keeps the last of a property given twice: count the names as written
        // by reading the text with a visitor that sees every property
        struct Count(bool);
        impl<'de> Visitor<'de> for &mut Count {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("json")
            }
            fn visit_bool<E>(self, _: bool) -> Result<(), E> {
                Ok(())
            }
            fn visit_i64<E>(self, _: i64) -> Result<(), E> {
                Ok(())
            }
            fn visit_u64<E>(self, _: u64) -> Result<(), E> {
                Ok(())
            }
            fn visit_f64<E>(self, _: f64) -> Result<(), E> {
                Ok(())
            }
            fn visit_str<E>(self, _: &str) -> Result<(), E> {
                Ok(())
            }
            fn visit_unit<E>(self) -> Result<(), E> {
                Ok(())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while seq.next_element_seed(&mut *self)?.is_some() {}
                Ok(())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                let mut names = std::collections::HashSet::new();
                while let Some(name) = map.next_key::<String>()? {
                    if !names.insert(name) {
                        self.0 = true;
                    }
                    map.next_value_seed(&mut *self)?;
                }
                Ok(())
            }
        }
        impl<'de> DeserializeSeed<'de> for &mut Count {
            type Value = ();
            fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
                d.deserialize_any(self)
            }
        }
        let mut count = Count(false);
        let mut reader = serde_json::Deserializer::from_str(text);
        (&mut count).deserialize(&mut reader).is_ok() && count.0
    }

    #[test]
    fn values_are_serde_jsons_and_digests_the_compact_texts() {
        let texts = [
            r#"{}"#,
            r#"[]"#,
            r#"null"#,
            r#"  "text"  "#,
            r#"0"#,
            r#"-0"#,
            r#"-0.0"#,
            r#"1e400"#,
            r#"18446744073709551615"#,
            r#"18446744073709551616"#,
            r#"-9223372036854775808"#,
            r#"-9223372036854775809"#,
            r#"1.10"#,
            r#"1E2"#,
            r#"0.1e-5"#,
            r#"123456789012345678901234567890"#,
            r#"{"a":1,"b":[true,false,null,{"c":"d"}],"e":{}}"#,
            r#"{"b":1,"a":2}"#,
            r#"{ "a" : 1 , "b" : [ 1 , 2 ] }"#,
            "{\n\t\"a\":\r\n1}",
            r#"{"a":1,"a":2}"#,
            r#"{"a":{"x":1,"x":1}}"#,
            r#"{"a":1,"\u0061":2}"#,
            r#"{"\u0061":1}"#,
            r#"{"a\"b":"c\\d\/e\b\f\n\r\t\u0001\u001f\u007f\u2028"}"#,
            r#"{"é":"\u00e9","😀":"\ud83d\ude00","x":"\u00E9t\u00E9"}"#,
            r#"{"a":"\ud83d"}"#,
            r#"{"a":"\udc00x"}"#,
            "{\"a\":\"tab\there\"}",
            r#"{"a":1,}"#,
            r#"{"a":1} x"#,
            r#"{"a":1} "#,
            r#"[1,2,]"#,
            r#"{"a":01}"#,
            r#"{"$serde_json::private::RawValue":"[1,2]"}"#,
            r#"{"x":1,"$serde_json::private::RawValue":"[1,2]"}"#,
            r#"{"resourceType":"Parameters","parameter":[{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"u","concept":[{"code":"a","display":"\u00e9 \"q\""}]}},{"name":"x","valueString":"y"},{"resource":{"b":2,"a":[1.5,-2,3e10]},"name":"valueSet"},{"name":"r","resource":[1]},{"name":"e","resource":{}}]}"#,
            r#"{"parameter":[{"resource":{"a":1,"a":2}}]}"#,
            r#"{"parameter":{"resource":{"a":1}}}"#,
            r#"{"x":{"parameter":[{"resource":{"a":1}}]}}"#,
        ];
        for text in texts {
            same_as_serde(text);
        }
        let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
        for n in [1, 100, 127, 128, 129, 200, 5000] {
            same_as_serde(&deep(n));
        }
        let deep_objects = |n: usize| format!("{}1{}", "{\"a\":".repeat(n), "}".repeat(n));
        for n in [1, 127, 128, 129, 1000] {
            same_as_serde(&deep_objects(n));
        }
    }

    /// Varied generated texts: the same values, refusals and digests as serde_json's reading.
    #[test]
    fn generated_texts_read_as_serde_json_reads_them() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        fn string(next: &mut dyn FnMut() -> u64) -> String {
            let pieces = [
                "a",
                "b",
                "code",
                "display",
                "é",
                "\\u00e9",
                "\\\"",
                "\\\\",
                "\\/",
                "\\n",
                "\\t",
                "\\u0000",
                "\\u001f",
                "\\ud83d\\ude00",
                "😀",
                " ",
                "\\u2028",
                "x y",
                "\u{7f}",
            ];
            let n = next() % 4;
            let mut s = String::from("\"");
            for _ in 0..n {
                s.push_str(pieces[(next() % pieces.len() as u64) as usize]);
            }
            s.push('"');
            s
        }
        fn value(next: &mut dyn FnMut() -> u64, depth: usize) -> String {
            let ws = |next: &mut dyn FnMut() -> u64| {
                ["", " ", "\n", "\t ", "\r\n"][(next() % 5) as usize].to_owned()
            };
            match if depth > 4 { next() % 6 } else { next() % 9 } {
                0 => "null".into(),
                1 => ["true", "false"][(next() % 2) as usize].into(),
                2 => [
                    "0",
                    "-1",
                    "42",
                    "1.5",
                    "-0",
                    "1e3",
                    "2.50",
                    "-3.25E-2",
                    "18446744073709551615",
                    "99999999999999999999",
                ][(next() % 10) as usize]
                    .into(),
                3..=5 => string(next),
                6 | 7 => {
                    let n = next() % 5;
                    let names = [
                        "\"a\"",
                        "\"b\"",
                        "\"c\"",
                        "\"\\u0061\"",
                        "\"resourceType\"",
                        "\"d\"",
                    ];
                    let mut used = Vec::new();
                    let parts: Vec<String> = (0..n)
                        .map(|_| {
                            let name = names[(next() % names.len() as u64) as usize];
                            used.push(name);
                            format!(
                                "{}{}{}:{}{}",
                                ws(next),
                                name,
                                ws(next),
                                ws(next),
                                value(next, depth + 1)
                            )
                        })
                        .collect();
                    format!("{{{}}}", parts.join(","))
                }
                _ => {
                    let n = next() % 5;
                    let parts: Vec<String> = (0..n)
                        .map(|_| format!("{}{}", ws(next), value(next, depth + 1)))
                        .collect();
                    format!("[{}]", parts.join(","))
                }
            }
        }
        let mut kinds = [0; 3];
        for _ in 0..4000 {
            let entries: Vec<String> = (0..next() % 4)
                .map(|_| {
                    format!(
                        "{{\"name\":\"tx-resource\",\"resource\":{}}}",
                        value(&mut next, 1)
                    )
                })
                .collect();
            let text = format!(
                "{{\"resourceType\":\"Parameters\",\"parameter\":[{}],\"x\":{}}}",
                entries.join(","),
                value(&mut next, 2)
            );
            kinds[same_as_serde(&text)] += 1;
            kinds[same_as_serde(&value(&mut next, 0))] += 1;
            // and broken: cut short, or a byte changed
            let mut bytes = text.clone().into_bytes();
            let at = (next() % bytes.len() as u64) as usize;
            if next() % 2 == 0 {
                bytes.truncate(at);
            } else {
                bytes[at] = b",}]\\\"\x01: x"[(next() % 9) as usize];
            }
            if let Ok(broken) = String::from_utf8(bytes) {
                kinds[same_as_serde(&broken)] += 1;
            }
        }
        // (texts of each kind were read)
        assert!(kinds.iter().all(|&k| k > 100), "{kinds:?}");
    }

    #[test]
    fn escaped_and_literal_text_have_the_same_value_digest_and_deferred_metadata() {
        let literal = r#"{"resourceType":"CodeSystem","url":"urn:café","concept":[{"code":"a","display":"肺炎 🧬\nÅ"}]}"#;
        let escaped = r#"{"resource\u0054ype":"Code\u0053ystem","url":"urn:caf\u00e9","concept":[{"code":"a","displa\u0079":"\u80ba炎 \ud83e\uddec\u000aÅ"}]}"#;
        let expected: Value = serde_json::from_str(literal).unwrap();
        let digest = crate::indexed::json_digest(&expected);
        for resource in [literal, escaped] {
            let (value, actual) = parse_value_with_digest(resource.as_bytes()).unwrap();
            assert_eq!(value, expected);
            assert_eq!(actual, digest);
            let body = format!(
                r#"{{"resourceType":"Parameters","parameter":[{{"name":"tx-resource","resource":{resource}}}]}}"#
            );
            let bytes = body.as_bytes();
            let parsed = parse_operation(
                bytes,
                ParseOpts {
                    defer_tx: true,
                    upload_bytes: 0,
                    need_digest: false,
                    check_known: None,
                },
            )
            .unwrap();
            let [tx] = parsed.deferred_tx.as_slice() else {
                panic!("expected one deferred resource")
            };
            assert_eq!(tx.meta.kind_str(bytes), Some("CodeSystem"));
            assert_eq!(tx.meta.url_str(bytes), Some("urn:café"));
            assert_eq!(&bytes[tx.range.clone()], resource.as_bytes());
        }
    }

    #[test]
    fn invalid_utf8_is_refused_in_each_chunk_of_a_string() {
        for bad in [
            &b"\xff"[..],
            b"\xc0\x80",
            b"\xed\xa0\x80",
            b"\xf4\x90\x80\x80",
            b"\xe2\x82",
        ] {
            for text in [r#"x"#, r#"x\nok"#, r#"\nx\t"#, r#"\nx"#, r#"\nx\u0000"#] {
                let mut body = br#"{"resourceType":"Parameters","parameter":[{"name":"tx-resource","resource":{"resourceType":"CodeSystem","display":""#.to_vec();
                let (prefix, suffix) = text.split_once('x').unwrap();
                body.extend_from_slice(prefix.as_bytes());
                body.extend_from_slice(bad);
                body.extend_from_slice(suffix.as_bytes());
                body.extend_from_slice(br#""}}]}"#);
                assert!(serde_json::from_slice::<Value>(&body).is_err());
                assert!(parse_value_with_digest(&body).is_none());
                for defer_tx in [false, true] {
                    assert_eq!(
                        parse_operation(
                            &body,
                            ParseOpts {
                                defer_tx,
                                upload_bytes: 0,
                                need_digest: false,
                                check_known: None,
                            }
                        )
                        .err(),
                        Some(ParseError::Fallback)
                    );
                }
            }
        }
    }

    #[test]
    fn fast_byte_parser_matches_serde_json_and_defers_tx_resources() {
        // 1) Value & digest parity across tricky numbers, escapes, surrogates, and duplicates.
        let cases = [
            r#"{}"#,
            r#"[]"#,
            r#"0"#,
            r#"-0"#,
            r#"-0.0"#,
            r#"1e400"#,
            r#"18446744073709551615"#,
            r#"18446744073709551616"#,
            r#"-9223372036854775808"#,
            r#"-9223372036854775809"#,
            r#"{"a":1,"a":2}"#,
            r#"{"a":1,"\u0061":2}"#,
            r#"{"é":"\u00e9","😀":"\ud83d\ude00"}"#,
            r#"{"a":"\ud83d"}"#,
            r#"{"a":"\udc00"}"#,
            "{\"a\":\"tab\there\"}",
            r#"{"a":01}"#,
            r#"{"a":1,}"#,
            r#"{"$serde_json::private::RawValue":"[1,2]"}"#,
        ];
        for text in cases {
            let fast = parse_value_fast(text.as_bytes());
            let reference = serde_json::from_str::<Value>(text)
                .ok()
                .filter(|_| !has_duplicate(text) && !text.contains(RAW_VALUE_TOKEN));
            assert_eq!(fast, reference, "{text}");
            if let Some(expected) = &reference {
                let (v, digest) = parse_value_with_digest(text.as_bytes()).unwrap();
                assert_eq!(&v, expected, "{text}");
                assert_eq!(digest, crate::indexed::json_digest(expected), "{text}");
            }
        }

        // 2) Deferring tx-resources (normal and reversed key order), metadata extraction,
        //    property dedup, and whitespace skipping.
        let ws = " ".repeat(1024);
        let body = format!(
            r#"{ws}{{"resourceType":"Parameters","parameter":[
                {{"name":"system","valueUri":"urn:used"}},
                {{"name":"property","valueCode":"parent"}},
                {{"name":"property","valueCode":"parent"}},
                {{"valueCode":"parent","name":"property"}},
                {{"name":"property","valueCode":"child"}},
                {{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","id":"cs1","url":"urn:cs1","version":"1.0.0","content":"complete","concept":[{{"code":"a"}}]}}}},
                {{"resource":{{"resourceType":"CodeSystem","url":"urn:sup","version":"2","content":"supplement","supplements":"urn:sup|1"}},"name":"tx-resource"}}
            ]}}{ws}"#
        );
        let parsed = parse_operation(
            body.as_bytes(),
            ParseOpts {
                defer_tx: true,
                upload_bytes: 32 * 1024,
                need_digest: false,
                check_known: None,
            },
        )
        .unwrap();
        assert!(parsed.deduped_props);
        // system + parent + child (the two duplicate `parent` entries elided; both tx-resources deferred)
        assert_eq!(parsed.value["parameter"].as_array().unwrap().len(), 3);
        assert_eq!(parsed.deferred_tx.len(), 2);
        assert_eq!(parsed.deferred_tx[0].param_index, 5);
        assert_eq!(
            parsed.deferred_tx[0].meta.kind_str(body.as_bytes()),
            Some("CodeSystem")
        );
        assert_eq!(
            parsed.deferred_tx[0].meta.url_str(body.as_bytes()),
            Some("urn:cs1")
        );
        assert_eq!(
            parsed.deferred_tx[0].meta.id_str(body.as_bytes()),
            Some("cs1")
        );
        assert!(!parsed.deferred_tx[0].meta.same_url_supplement);
        assert_eq!(parsed.deferred_tx[1].param_index, 6);
        assert!(parsed.deferred_tx[1].meta.same_url_supplement);

        // 3) Duplicate keys inside a deferred tx-resource (both <=16 and >16 keys) trigger Fallback.
        let dup_small = br#"{"resourceType":"Parameters","parameter":[{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:a","url":"urn:b"}}]}"#;
        assert_eq!(
            parse_operation(
                dup_small,
                ParseOpts {
                    defer_tx: true,
                    upload_bytes: 32 * 1024,
                    need_digest: false,
                    check_known: None,
                },
            )
            .err(),
            Some(ParseError::Fallback)
        );
        let mut many_keys: Vec<String> = (0..25).map(|i| format!("\"k{i}\":{i}")).collect();
        many_keys.push(r#""\u006b5":99"#.into());
        let dup_many = format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"tx-resource","resource":{{{}}}}}]}}"#,
            many_keys.join(",")
        );
        assert_eq!(
            parse_operation(
                dup_many.as_bytes(),
                ParseOpts {
                    defer_tx: true,
                    upload_bytes: 32 * 1024,
                    need_digest: false,
                    check_known: None,
                },
            )
            .err(),
            Some(ParseError::Fallback)
        );

        // 4) Depth-101 concept inside tx-resource stays in `value["parameter"]` (not deferred).
        let mut deep_concept = r#"{"code":"leaf"}"#.to_owned();
        for _ in 0..100 {
            deep_concept = format!(r#"{{"code":"n","concept":[{deep_concept}]}}"#);
        }
        let deep_body = format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:deep","concept":[{deep_concept}]}}}}]}}"#
        );
        let parsed_deep = parse_operation(
            deep_body.as_bytes(),
            ParseOpts {
                defer_tx: true,
                upload_bytes: 32 * 1024,
                need_digest: false,
                check_known: None,
            },
        )
        .unwrap();
        assert!(parsed_deep.deferred_tx.is_empty());
        assert_eq!(parsed_deep.value["parameter"].as_array().unwrap().len(), 1);

        // 5) Exceeding MAX_DEPTH (512) reports exact byte offset matching `json_deep::too_deep`.
        let max = crate::json_deep::MAX_DEPTH;
        let too_deep_body = format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"tx-resource","resource":{{"x":{}{}}}}}]}}"#,
            "[".repeat(max),
            "]".repeat(max)
        );
        let expected_at = crate::json_deep::too_deep(too_deep_body.as_bytes()).unwrap();
        assert_eq!(
            parse_operation(
                too_deep_body.as_bytes(),
                ParseOpts {
                    defer_tx: true,
                    upload_bytes: 32 * 1024,
                    need_digest: false,
                    check_known: None,
                },
            )
            .err(),
            Some(ParseError::TooDeep(expected_at))
        );
    }
}
