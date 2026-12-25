//! Request traces: what the server did for one request, returned with the response when the
//! request asks with `_trace=true` or `_trace=cold` and the manifest enables traces
//! (`"trace": "request"`). Format `fhirsmith-expand-trace/0-draft.3`, the format of the
//! FHIRsmith sqlite-v2 engine's traces; what each span means for this server is in docs/trace.md.
//!
//! The tracer is thread-local: a request runs on one worker thread from decoding to
//! encoding, and every hook is a check of one thread-local flag when no trace is being
//! taken. Spans are RAII guards ([`span`]); SQLite statements and rows are counted by a
//! `sqlite3_trace_v2` callback installed on an edition's connection only while a traced
//! request holds it ([`hook_connection`]).
use crate::clock::Instant;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

pub const FORMAT: &str = "fhirsmith-expand-trace/0-draft.3";
pub const EXTENSION_URL: &str = "http://fhirsmith.org/fhir/StructureDefinition/expansion-trace";
/// The reuse layers a cold request bypasses (crate::reuse).
const BYPASSED: &[&str] = &[
    "codes of an enumerated value set found in an edition (listed_ordinals)",
    "concept sets of one native filter (filter_sets)",
    "compiled indexes of client-supplied resources (upload_index)",
];
const WARM: &[&str] = &[
    "SQLite page cache and the OS page cache of the memory-mapped edition files",
    "prepared statements of each pooled edition connection",
    "pooled edition connections (a first use opens the file: see 'check out')",
    "edition data loaded on first use and kept (rank vectors, name indexes)",
    "catalog indexes of installed packages built at start",
];
const MAX_SETS: usize = 8;
/// Spans kept per trace; later steps are counted in `summary.spansDropped` (their work
/// stays in the counters of the spans around them).
const MAX_SPANS: usize = 4000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    True,
    Cold,
}

impl Mode {
    /// `_trace` as JS reads it: `true` or `cold` (any case); anything else asks for nothing.
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "true" => Some(Self::True),
            "cold" => Some(Self::Cold),
            _ => None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::True => "true",
            Self::Cold => "cold",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    /// the request
    Op,
    /// one value set: the one asked for, and each import
    Vs,
    /// an include or exclude (or a run of them handled together)
    Part,
    /// compiling and resolving: definitions, codes, plans
    Sql,
    /// set work: stored sets read, set algebra, membership tests
    Set,
    /// reading facts and building output rows
    Rows,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Op => "op",
            Self::Vs => "vs",
            Self::Part => "part",
            Self::Sql => "sql",
            Self::Set => "set",
            Self::Rows => "rows",
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Counters {
    statements: u64,
    rows: u64,
    sets_loaded: u64,
    set_bytes: u64,
    set_load_us: f64,
}

struct SpanRec {
    parent: Option<usize>,
    label: String,
    kind: Kind,
    system: Option<String>,
    start_us: f64,
    dur_us: Option<f64>,
    at_open: Counters,
    closed: Counters,
    extra: Map<String, Value>,
    /// statements run in this span itself: source -> (statements, rows)
    reads: Vec<(usize, u64, u64)>,
    sets: Vec<Value>,
    sets_more: usize,
}

struct Source {
    db: usize,
    /// the statement on one line
    sql: String,
    /// as prepared
    raw: String,
}

struct Tracer {
    t0: Instant,
    started_at: String,
    mode: Mode,
    request: Map<String, Value>,
    versions: Vec<(String, String)>,
    spans: Vec<SpanRec>,
    stack: Vec<usize>,
    c: Counters,
    dbs: Vec<String>,
    sources: Vec<Source>,
    /// (db, statement pointer) -> source
    by_stmt: HashMap<(usize, usize), usize>,
    /// hooked connections (handle address) and their database label
    hooked: Vec<(usize, String)>,
    dropped: usize,
    rss_start: Option<u64>,
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static COLD: Cell<bool> = const { Cell::new(false) };
    /// set while the tracer itself runs a statement (naming a stored set)
    static PAUSED: Cell<bool> = const { Cell::new(false) };
    static TRACER: RefCell<Option<Tracer>> = const { RefCell::new(None) };
}

/// Whether this thread is taking a trace. The only cost of a hook when none is taken.
#[inline]
pub fn active() -> bool {
    ON.get()
}

/// Whether this thread's request asked for `_trace=cold`: every answer-reuse layer is
/// bypassed (neither read nor written).
#[inline]
pub fn cold() -> bool {
    COLD.get()
}

fn with<T>(f: impl FnOnce(&mut Tracer) -> T) -> Option<T> {
    TRACER.with(|t| t.try_borrow_mut().ok()?.as_mut().map(f))
}

fn us(t0: Instant) -> f64 {
    round(t0.elapsed().as_secs_f64() * 1e6)
}
fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Clears this thread's trace when dropped: whoever starts traces on a thread holds one
/// around the request, so no trace outlives it (an error, a panic).
pub struct Scope(());

pub fn scope() -> Scope {
    Scope(())
}

/// Starts the request's trace, from `t0` (when the worker took the request), with the root
/// span open. [`finish`] returns the trace.
pub fn begin(mode: Mode, t0: Instant, method: &str, path: &str, url: &str) {
    let mut request = Map::new();
    request.insert("method".into(), method.into());
    request.insert("path".into(), path.into());
    request.insert(
        "url".into(),
        url.chars().take(1000).collect::<String>().into(),
    );
    request.insert("trace".into(), mode.as_str().into());
    if mode == Mode::Cold {
        request.insert("cachesBypassed".into(), json!(BYPASSED));
    }
    request.insert("cachesWarm".into(), json!(WARM));
    let tracer = Tracer {
        t0,
        started_at: crate::clock::utc_now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        mode,
        request,
        versions: vec![],
        spans: vec![],
        stack: vec![],
        c: Counters::default(),
        dbs: vec![],
        sources: vec![],
        by_stmt: HashMap::new(),
        hooked: vec![],
        dropped: 0,
        rss_start: rss(),
    };
    TRACER.with(|t| *t.borrow_mut() = Some(tracer));
    ON.set(true);
    COLD.set(mode == Mode::Cold);
    // the root span closes at `finish`
    std::mem::forget(open(Kind::Op, None, format!("{method} {path}")));
}

impl Drop for Scope {
    fn drop(&mut self) {
        ON.set(false);
        COLD.set(false);
        PAUSED.set(false);
        TRACER.with(|t| {
            if let Ok(mut t) = t.try_borrow_mut() {
                *t = None
            }
        });
    }
}

/// An open span; closed when dropped. Inert when no trace is taken.
#[must_use]
pub struct Span(Option<usize>);

/// Opens a span under the innermost open one. `label` is only called when tracing.
#[inline]
pub fn span(kind: Kind, system: Option<&str>, label: impl FnOnce() -> String) -> Span {
    if !active() {
        return Span(None);
    }
    open(kind, system, label())
}

fn open(kind: Kind, system: Option<&str>, label: String) -> Span {
    Span(
        with(|t| {
            let n = t.spans.len();
            if n >= MAX_SPANS {
                t.dropped += 1;
                return None;
            }
            t.spans.push(SpanRec {
                parent: t.stack.last().copied(),
                label,
                kind,
                system: system.map(str::to_owned),
                start_us: us(t.t0),
                dur_us: None,
                at_open: t.c,
                closed: Counters::default(),
                extra: Map::new(),
                reads: vec![],
                sets: vec![],
                sets_more: 0,
            });
            t.stack.push(n);
            Some(n)
        })
        .flatten(),
    )
}

impl Span {
    /// Adds a field to this span.
    pub fn note(&self, key: &str, value: impl Into<Value>) {
        if let Some(n) = self.0 {
            let value = value.into();
            with(|t| t.spans[n].extra.insert(key.to_owned(), value));
        }
    }
    /// Renames this span (a step that turned out not to apply).
    pub fn relabel(&self, label: impl FnOnce() -> String) {
        if let Some(n) = self.0 {
            let label = label();
            with(|t| t.spans[n].label = label);
        }
    }
    /// The size of the set this step produced.
    pub fn card(&self, n: usize) {
        self.note("setCard", n);
    }
    pub fn is_on(&self) -> bool {
        self.0.is_some()
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(n) = self.0 else { return };
        let panicking = std::thread::panicking();
        with(|t| {
            let now = us(t.t0);
            let s = &mut t.spans[n];
            s.dur_us = Some(round(now - s.start_us));
            s.closed = t.c;
            if panicking {
                s.extra.insert("error".into(), "panicked".into());
            }
            if let Some(i) = t.stack.iter().rposition(|&x| x == n) {
                t.stack.remove(i);
            }
        });
    }
}

/// Adds a field to the innermost open span.
pub fn annotate(key: &str, value: impl FnOnce() -> Value) {
    if !active() {
        return;
    }
    let value = value();
    with(|t| {
        if let Some(&n) = t.stack.last() {
            t.spans[n].extra.insert(key.to_owned(), value);
        }
    });
}

/// Adds one to a counter field of the innermost open span (a repeated cheap step that is
/// not worth a span of its own each time).
pub fn count(key: &str) {
    if !active() {
        return;
    }
    with(|t| {
        if let Some(&n) = t.stack.last() {
            let e = t.spans[n].extra.entry(key.to_owned()).or_insert(json!(0));
            *e = (e.as_u64().unwrap_or(0) + 1).into();
        }
    });
}

/// A reuse layer was consulted for the innermost open span: `hit` answered it.
pub fn reuse(layer: &str, hit: bool) {
    if !active() || layer.is_empty() {
        return;
    }
    with(|t| {
        if let Some(&n) = t.stack.last() {
            let s = &mut t.spans[n];
            if hit || !s.extra.contains_key("cache") {
                s.extra
                    .insert("cache".into(), if hit { "hit" } else { "miss" }.into());
            }
            s.extra.insert("reuseLayer".into(), layer.into());
        }
    });
}

/// A code system version the request used.
pub fn version(system: &str, version: &str) {
    if !active() {
        return;
    }
    with(|t| {
        if !t.versions.iter().any(|(s, v)| s == system && v == version) {
            t.versions.push((system.to_owned(), version.to_owned()));
        }
    });
}

/// A stored set (an `ix_set` bitmap, or a stored order block) read and decoded.
pub fn set_read(key: impl FnOnce() -> String, card: usize, bytes: usize, took: Duration) {
    if !active() {
        return;
    }
    let key = paused(key);
    with(|t| {
        t.c.sets_loaded += 1;
        t.c.set_bytes += bytes as u64;
        t.c.set_load_us += took.as_secs_f64() * 1e6;
        if let Some(&n) = t.stack.last() {
            let s = &mut t.spans[n];
            if s.sets.len() < MAX_SETS {
                s.sets
                    .push(json!({"key": key, "card": card, "bytes": bytes}));
            } else {
                s.sets_more += 1;
            }
        }
    });
}

/// Runs `f` without counting its statements (the tracer's own reads).
pub fn paused<T>(f: impl FnOnce() -> T) -> T {
    let was = PAUSED.replace(true);
    let out = f();
    PAUSED.set(was);
    out
}

// ---- SQLite statements and rows ----

const TRACE_STMT: u32 = 0x01;
const TRACE_ROW: u32 = 0x04;

extern "C" fn on_sqlite(
    mask: std::os::raw::c_uint,
    ctx: *mut std::os::raw::c_void,
    p: *mut std::os::raw::c_void,
    _x: *mut std::os::raw::c_void,
) -> std::os::raw::c_int {
    if !ON.get() || PAUSED.get() || p.is_null() {
        return 0;
    }
    let db = ctx as usize;
    let stmt = p as usize;
    let row = mask & TRACE_ROW != 0;
    if !row && mask & TRACE_STMT == 0 {
        return 0;
    }
    // SAFETY: `p` is the statement SQLite is running (TRACE_STMT, TRACE_ROW); its text
    // lives as long as the statement.
    let text = || unsafe {
        let text = rusqlite::ffi::sqlite3_sql(p as *mut rusqlite::ffi::sqlite3_stmt);
        if text.is_null() {
            &[][..]
        } else {
            std::ffi::CStr::from_ptr(text).to_bytes()
        }
    };
    let _ = with(|t| {
        // A finalized statement's address can be reused by another, so a statement start
        // checks the text; its rows follow under the same statement.
        let known = t
            .by_stmt
            .get(&(db, stmt))
            .copied()
            .filter(|&s| row || t.sources[s].raw.as_bytes() == text());
        let src = match known {
            Some(s) => s,
            None => {
                let raw = String::from_utf8_lossy(text()).into_owned();
                let s = match t.sources.iter().position(|x| x.db == db && x.raw == raw) {
                    Some(s) => s,
                    None => {
                        t.sources.push(Source {
                            db,
                            sql: one_line(&raw),
                            raw,
                        });
                        t.sources.len() - 1
                    }
                };
                t.by_stmt.insert((db, stmt), s);
                s
            }
        };
        if row {
            t.c.rows += 1;
        } else {
            t.c.statements += 1;
        }
        if let Some(&n) = t.stack.last() {
            let reads = &mut t.spans[n].reads;
            match reads.iter_mut().find(|r| r.0 == src) {
                Some(r) if row => r.2 += 1,
                Some(r) => r.1 += 1,
                None => reads.push((src, u64::from(!row), u64::from(row))),
            }
        }
    });
    0
}

fn one_line(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len().min(170));
    let mut space = false;
    for ch in sql.chars() {
        if ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    out
}

fn shown(sql: &str) -> String {
    if sql.chars().count() > 160 {
        sql.chars().take(160).collect::<String>() + "…"
    } else {
        sql.to_owned()
    }
}

/// Counts the statements and rows of `db` into this request's trace until
/// [`unhook_connection`]. Returns whether a hook was installed.
pub fn hook_connection(db: &rusqlite::Connection, label: impl FnOnce() -> String) -> bool {
    if !active() {
        return false;
    }
    let label = label();
    // SAFETY: only the address is kept, to recognise the connection when it is released.
    let handle = unsafe { db.handle() } as usize;
    let Some(index) = with(|t| {
        t.hooked.push((handle, label.clone()));
        match t.dbs.iter().position(|d| *d == label) {
            Some(i) => i,
            None => {
                t.dbs.push(label);
                t.dbs.len() - 1
            }
        }
    }) else {
        return false;
    };
    // SAFETY: the callback reads only thread-local state and the statement it is given;
    // the context is an index, not a pointer.
    unsafe {
        rusqlite::ffi::sqlite3_trace_v2(
            db.handle(),
            TRACE_STMT | TRACE_ROW,
            Some(on_sqlite),
            index as *mut std::os::raw::c_void,
        ) == 0
    }
}

/// Ends the counting of a connection that [`hook_connection`] hooked: its statement shapes
/// are explained (while the trace is still open), then the callback is removed.
pub fn release_connection(db: &rusqlite::Connection) {
    let label = with(|t| {
        // SAFETY: only the address is compared.
        let handle = unsafe { db.handle() } as usize;
        t.hooked
            .iter()
            .find(|(h, _)| *h == handle)
            .map(|(_, l)| l.clone())
    })
    .flatten();
    if let Some(label) = label {
        explain_sources(db, &label);
    }
    unhook_connection(db);
}

pub fn unhook_connection(db: &rusqlite::Connection) {
    // SAFETY: a zero mask removes the callback.
    unsafe {
        rusqlite::ffi::sqlite3_trace_v2(db.handle(), 0, None, std::ptr::null_mut());
    }
}

/// How SQLite reaches each table of a statement, from `EXPLAIN QUERY PLAN` (read once per
/// statement shape and database for the life of the process). Called by an edition before
/// it is returned to the pool, for the statements it ran in this request.
pub fn explain_sources(db: &rusqlite::Connection, label: &str) {
    if !active() {
        return;
    }
    let todo: Vec<(String, String)> = with(|t| {
        let Some(index) = t.dbs.iter().position(|d| d == label) else {
            return vec![];
        };
        t.sources
            .iter()
            .filter(|s| s.db == index)
            .map(|s| (s.sql.clone(), s.raw.clone()))
            .collect()
    })
    .unwrap_or_default();
    for (sql, raw) in todo {
        let key = (label.to_owned(), sql);
        if PLANS.lock().unwrap().contains_key(&key) {
            continue;
        }
        let plan = paused(|| query_plan(db, &raw));
        PLANS.lock().unwrap().insert(key, plan);
    }
}

static PLANS: std::sync::LazyLock<std::sync::Mutex<HashMap<(String, String), Value>>> =
    std::sync::LazyLock::new(Default::default);

fn query_plan(db: &rusqlite::Connection, sql: &str) -> Value {
    let Ok(mut stmt) = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")) else {
        return Value::Null;
    };
    let count = stmt.parameter_count();
    let nulls = vec![rusqlite::types::Value::Null; count];
    let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(nulls), |r| r.get::<_, String>(3))
    else {
        return Value::Null;
    };
    let mut access = vec![];
    for detail in rows.flatten() {
        if let Some(a) = access_of(&detail) {
            access.push(a);
        }
    }
    Value::Array(access)
}

/// One `EXPLAIN QUERY PLAN` detail as {table, index}.
fn access_of(detail: &str) -> Option<Value> {
    let (verb, rest) = detail.split_once(' ')?;
    if !matches!(verb, "SCAN" | "SEARCH") {
        return None;
    }
    let table = rest.split_whitespace().next()?;
    let how = if rest.contains("VIRTUAL TABLE INDEX") {
        if table.starts_with("json_each") {
            "table-valued function".to_owned()
        } else {
            "full-text".to_owned()
        }
    } else if let Some(i) = rest
        .split("USING COVERING INDEX ")
        .nth(1)
        .or_else(|| rest.split("USING INDEX ").nth(1))
    {
        i.split_whitespace().next().unwrap_or(i).to_owned()
    } else if rest.contains("USING PRIMARY KEY") {
        "primary key".to_owned()
    } else if rest.contains("USING INTEGER PRIMARY KEY") {
        if rest.contains('<') || rest.contains('>') {
            "rowid range".to_owned()
        } else {
            "rowid".to_owned()
        }
    } else if verb == "SCAN" {
        "full scan".to_owned()
    } else {
        rest.to_owned()
    };
    Some(json!({"table": table, "index": how}))
}

fn rss() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

/// Ends the trace and returns it. `result` summarises the response.
pub fn finish(result: Value) -> Option<Value> {
    if !active() {
        return None;
    }
    let trace = with(|t| {
        // a span still open (an error returned through it) ends here
        let now = us(t.t0);
        for &n in &t.stack {
            let s = &mut t.spans[n];
            s.dur_us = Some(round(now - s.start_us));
            s.closed = t.c;
        }
        t.stack.clear();
        render(t, result, now)
    });
    ON.set(false);
    trace
}

fn render(t: &Tracer, result: Value, wall_us: f64) -> Value {
    let mut kids: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, s) in t.spans.iter().enumerate() {
        if let Some(p) = s.parent {
            kids.entry(p).or_default().push(i);
        }
    }
    let node = |i: usize| format!("n{}", i + 1);
    let reads = |r: &[(usize, u64, u64)]| {
        Value::Array(
            r.iter()
                .map(|(src, n, rows)| json!({"src": format!("q{}", src + 1), "n": n, "rows": rows}))
                .collect(),
        )
    };
    let mut spans = vec![];
    let mut extra_spans = vec![];
    for (i, s) in t.spans.iter().enumerate() {
        let d = |f: fn(&Counters) -> u64| f(&s.closed) - f(&s.at_open);
        let mut o = Map::new();
        o.insert("node".into(), node(i).into());
        o.insert("parent".into(), s.parent.map(node).into());
        o.insert("label".into(), s.label.clone().into());
        o.insert("kind".into(), s.kind.as_str().into());
        o.insert("system".into(), s.system.clone().into());
        o.insert("startUs".into(), s.start_us.into());
        o.insert("durUs".into(), s.dur_us.unwrap_or(0.0).into());
        o.insert("sqlStatements".into(), d(|c| c.statements).into());
        o.insert("sqlRows".into(), d(|c| c.rows).into());
        o.insert("setsLoaded".into(), d(|c| c.sets_loaded).into());
        o.insert("setBytes".into(), d(|c| c.set_bytes).into());
        o.insert(
            "setLoadUs".into(),
            round(s.closed.set_load_us - s.at_open.set_load_us).into(),
        );
        o.insert("heapDeltaBytes".into(), Value::Null);
        o.insert("cache".into(), Value::Null);
        for (k, v) in &s.extra {
            o.insert(k.clone(), v.clone());
        }
        let own_reads = !s.reads.is_empty() || !s.sets.is_empty();
        if let Some(ch) = kids.get(&i).filter(|_| own_reads) {
            // the span's own statements and sets move to an "other" child, so that every
            // statement is listed on exactly one span with no child spans
            let sum = |f: &dyn Fn(&SpanRec) -> f64| ch.iter().map(|&k| f(&t.spans[k])).sum::<f64>();
            let stmts: u64 = s.reads.iter().map(|r| r.1).sum();
            let rows: u64 = s.reads.iter().map(|r| r.2).sum();
            let child_dur = sum(&|k| k.dur_us.unwrap_or(0.0));
            let mut x = Map::new();
            x.insert("node".into(), format!("{}.other", node(i)).into());
            x.insert("parent".into(), node(i).into());
            x.insert("label".into(), "other (outside named steps)".into());
            x.insert("kind".into(), "rows".into());
            x.insert("system".into(), s.system.clone().into());
            x.insert("startUs".into(), s.start_us.into());
            x.insert(
                "durUs".into(),
                round((s.dur_us.unwrap_or(0.0) - child_dur).max(0.0)).into(),
            );
            x.insert("sqlStatements".into(), stmts.into());
            x.insert("sqlRows".into(), rows.into());
            x.insert("setsLoaded".into(), (s.sets.len() + s.sets_more).into());
            x.insert("setBytes".into(), 0.into());
            x.insert("setLoadUs".into(), 0.into());
            x.insert("heapDeltaBytes".into(), Value::Null);
            x.insert("cache".into(), Value::Null);
            x.insert("synthetic".into(), true.into());
            if !s.reads.is_empty() {
                x.insert("reads".into(), reads(&s.reads));
            }
            if !s.sets.is_empty() {
                x.insert("sets".into(), s.sets.clone().into());
            }
            if s.sets_more > 0 {
                x.insert("setsMore".into(), s.sets_more.into());
            }
            extra_spans.push(Value::Object(x));
        } else {
            if !s.reads.is_empty() {
                o.insert("reads".into(), reads(&s.reads));
            }
            if !s.sets.is_empty() {
                o.insert("sets".into(), s.sets.clone().into());
            }
            if s.sets_more > 0 {
                o.insert("setsMore".into(), s.sets_more.into());
            }
        }
        spans.push(Value::Object(o));
    }
    spans.extend(extra_spans);
    let mut by_kind = Map::new();
    let mut longest = 0.0f64;
    for s in t.spans.iter().filter(|s| s.parent.is_none()) {
        let d = s.dur_us.unwrap_or(0.0);
        let e = by_kind.entry(s.kind.as_str()).or_insert(json!(0.0));
        *e = round(e.as_f64().unwrap_or(0.0) + d).into();
        longest = longest.max(d);
    }
    let plans = PLANS.lock().unwrap();
    let sources: Map<String, Value> = t
        .sources
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let db = &t.dbs[s.db];
            let access = plans
                .get(&(db.clone(), s.sql.clone()))
                .cloned()
                .unwrap_or(Value::Null);
            (
                format!("q{}", i + 1),
                json!({"db": db, "access": access, "sql": shown(&s.sql)}),
            )
        })
        .collect();
    let rss_end = rss();
    json!({
        "traceFormat": FORMAT,
        "id": Value::Null,
        "startedAt": t.started_at,
        "engine": "fhirsmith-next (Rust)",
        "request": t.request,
        "versions": t.versions.iter().map(|(s, v)| json!({"system": s, "version": v})).collect::<Vec<_>>(),
        "spans": spans,
        "memory": [
            {"label": "start", "tUs": 0.0, "heapUsed": Value::Null, "rss": t.rss_start, "setBytesLive": Value::Null},
            {"label": "end", "tUs": wall_us, "heapUsed": Value::Null, "rss": rss_end, "setBytesLive": Value::Null},
        ],
        "sources": sources,
        "result": result,
        "summary": {
            "wallUs": wall_us,
            "sqlStatements": t.c.statements,
            "sqlRows": t.c.rows,
            "setsLoaded": t.c.sets_loaded,
            "setBytes": t.c.set_bytes,
            "setLoadUs": round(t.c.set_load_us),
            "topLevelUsByKind": by_kind,
            "longestSyncUs": longest,
            "spansDropped": t.dropped,
        },
        "mode": t.mode.as_str(),
    })
}

/// The response summary of a trace (`result`), as JS summarises it.
pub fn summarise(resource: &Value, status: u16) -> Value {
    let mut r = json!({"status": status});
    let kind = resource["resourceType"].as_str().unwrap_or("");
    r["resourceType"] = kind.into();
    match kind {
        "ValueSet" if resource.get("expansion").is_some() => {
            r["total"] = resource["expansion"]["total"].clone();
            r["returned"] = resource["expansion"]["contains"]
                .as_array()
                .map_or(0, Vec::len)
                .into();
        }
        "Parameters" => {
            if let Some(p) = resource["parameter"].as_array().and_then(|ps| {
                ps.iter()
                    .find(|p| p["name"] == "result" || p["name"] == "outcome")
            }) {
                r["result"] = p
                    .get("valueBoolean")
                    .or_else(|| p.get("valueCode"))
                    .cloned()
                    .unwrap_or(Value::Null);
            }
        }
        "OperationOutcome" => {
            r["issues"] = resource["issue"]
                .as_array()
                .map(|is| is.iter().map(|i| i["code"].clone()).collect::<Vec<_>>())
                .unwrap_or_default()
                .into();
        }
        _ => {}
    }
    r
}

/// Adds the trace to a response resource as JS does: an extension on `ValueSet.expansion`,
/// a `_trace` parameter of a Parameters resource, an extension on an OperationOutcome.
/// Other responses (a read, a search Bundle) carry none.
pub fn attach(resource: &mut Value, trace: &Value) {
    let text = trace.to_string();
    let ext = json!({"url": EXTENSION_URL, "valueString": text});
    let push = |target: &mut Value, key: &str, item: Value| {
        if let Some(obj) = target.as_object_mut() {
            match obj.get_mut(key).and_then(Value::as_array_mut) {
                Some(list) => list.push(item),
                None => {
                    obj.insert(key.to_owned(), Value::Array(vec![item]));
                }
            }
        }
    };
    match resource["resourceType"].as_str() {
        Some("ValueSet") if resource.get("expansion").is_some() => {
            push(&mut resource["expansion"], "extension", ext)
        }
        Some("Parameters") => push(
            resource,
            "parameter",
            json!({"name": "_trace", "valueString": text}),
        ),
        Some("OperationOutcome") => push(resource, "extension", ext),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_inert_and_spans_nest_when_on() {
        assert!(!active());
        {
            let s = span(Kind::Set, None, || unreachable!("label built while off"));
            s.note("x", 1);
        }
        assert!(finish(json!({})).is_none());
        let _scope = scope();
        begin(
            Mode::Cold,
            Instant::now(),
            "GET",
            "/ValueSet/$expand",
            "/r4/x",
        );
        assert!(active() && cold());
        {
            let outer = span(Kind::Vs, None, || "outer".into());
            {
                let inner = span(Kind::Set, Some("s"), || "inner".into());
                inner.card(3);
                reuse("filter_sets", true);
            }
            outer.note("codes", 2);
        }
        let t = finish(json!({"status": 200})).unwrap();
        assert!(!active());
        let spans = t["spans"].as_array().unwrap();
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0]["kind"], "op");
        assert_eq!(spans[0]["label"], "GET /ValueSet/$expand");
        assert_eq!(spans[1]["parent"], "n1");
        assert_eq!(spans[2]["parent"], "n2");
        assert_eq!(spans[2]["setCard"], 3);
        assert_eq!(spans[2]["cache"], "hit");
        assert_eq!(spans[1]["codes"], 2);
        assert_eq!(t["request"]["trace"], "cold");
        assert!(spans[2]["durUs"].as_f64().unwrap() <= spans[1]["durUs"].as_f64().unwrap());
    }

    #[test]
    fn statements_and_rows_are_counted_per_span_while_hooked() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES(1),(2),(3);")
            .unwrap();
        let _scope = scope();
        begin(Mode::True, Instant::now(), "POST", "/p", "/p");
        assert!(hook_connection(&db, || "test db".into()));
        {
            let _s = span(Kind::Rows, None, || "read".into());
            let n: i64 = db
                .query_row("SELECT count(*) FROM t WHERE x > ?", [0], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 3);
            let mut stmt = db.prepare("SELECT x FROM t").unwrap();
            assert_eq!(
                stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap().count(),
                3
            );
        }
        explain_sources(&db, "test db");
        unhook_connection(&db);
        let t = finish(json!({})).unwrap();
        assert_eq!(t["summary"]["sqlStatements"], 2);
        assert_eq!(t["summary"]["sqlRows"], 4);
        let s = &t["spans"][1];
        assert_eq!(s["sqlRows"], 4);
        assert_eq!(s["reads"].as_array().unwrap().len(), 2);
        let q1 = &t["sources"]["q1"];
        assert_eq!(q1["db"], "test db");
        assert_eq!(q1["access"][0]["index"], "full scan");
    }

    #[test]
    fn mode_and_attach() {
        assert_eq!(Mode::parse("COLD"), Some(Mode::Cold));
        assert_eq!(Mode::parse("false"), None);
        let mut vs = json!({"resourceType":"ValueSet","expansion":{"total":1}});
        attach(&mut vs, &json!({"a":1}));
        assert_eq!(vs["expansion"]["extension"][0]["url"], EXTENSION_URL);
        let mut p = json!({"resourceType":"Parameters","parameter":[]});
        attach(&mut p, &json!({}));
        assert_eq!(p["parameter"][0]["name"], "_trace");
    }
}
