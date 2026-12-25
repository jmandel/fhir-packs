//! `$closure` (POST [base]/$closure), as FHIRsmith answers it with `modules.tx.closure` on
//! (tx/workers/closure.js, tx/closure/closure-store.js).
//!
//! A closure table is named by the client and kept by the server across sessions and
//! restarts, the same table for `/r4` and `/r5`. A call with a name and nothing else
//! creates the table (`reset` = true replaces one), with its configuration: the
//! `tx-resource`, `useSupplement`, `system-version`, `check-system-version` and
//! `force-system-version` parameters, which are kept with the table and replayed on every
//! later call. A call with `concept`s adds them: each is related to every concept of the
//! same code system already in the table, by subsumption, and the answer is the new entries.
//! A call with `version` answers every entry added after that version (resync), and one with
//! `dispose` = true deletes the table. The client's cache (`cache-id`) is never used.
//!
//! What is kept (an SQLite database, `Settings::database`): each table's name, version,
//! creation and last use, the configuration parameters in order, its concepts (system, code,
//! display, the version that added them) and its entries (narrower concept, broader or
//! equivalent concept, the version that added them). Every limit of FHIRsmith's is kept
//! (`Settings`); tables nobody used for `retention_days` are dropped.
//!
//! One call on a table runs at a time (`Closure::lock`: at most `max_queue` calls wait, for
//! at most `lock_timeout` seconds); calls on different tables run at once. Each call's
//! writes are one transaction. This is a single server process: FHIRsmith's mode where
//! several processes share the tables (`server.cluster.sharedClosure`) is not built.
use crate::{Catalog, TxError, release::Release};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

const NARROWER: &str = "source-is-narrower-than-target";
const EQUIVALENT: &str = "equivalent";

/// The parameters that configure a table, accepted only when it is created.
const CONFIG_PARAMS: [&str; 5] = [
    "tx-resource",
    "useSupplement",
    "system-version",
    "check-system-version",
    "force-system-version",
];

/// The manifest's `closure` (FHIRsmith's `modules.tx.closure`, with its names in snake
/// case). A limit of 0 is no limit.
#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Off by default: `$closure` answers 501 and the capability statements do not list it.
    pub enabled: bool,
    /// The database, relative to the manifest; none: `closure.db` beside `session_db`.
    pub database: Option<PathBuf>,
    pub max_tables: u64,
    pub max_concepts_per_table: u64,
    pub max_concepts_per_request: u64,
    pub max_entries_per_table: u64,
    pub max_entries_per_request: u64,
    /// Bytes of a table's configuration (the JSON of its parameters, mostly tx-resource).
    pub max_config_size: u64,
    /// Calls queued on one table, counting the one running.
    pub max_queue: u64,
    /// Seconds a call waits for its table.
    pub lock_timeout: u64,
    /// Days a table nobody uses is kept; 0: kept until disposed of.
    pub retention_days: u64,
    /// Table names must be UUIDs (a public server: the name is the client's secret).
    pub require_uuid_names: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            database: None,
            max_tables: 1000,
            max_concepts_per_table: 10_000,
            max_concepts_per_request: 1000,
            max_entries_per_table: 250_000,
            max_entries_per_request: 50_000,
            max_config_size: 5 * 1024 * 1024,
            max_queue: 10,
            lock_timeout: 60,
            retention_days: 0,
            require_uuid_names: false,
        }
    }
}

/// A limit as a count (0: none).
fn limit(value: u64) -> u64 {
    if value == 0 { u64::MAX } else { value }
}

fn issue(status: u16, code: &str, tx: &str, id: &str, text: String) -> TxError {
    TxError::new(status, code, text).with_terminology(tx, id)
}

/// Client text in a message: no control characters, at most 100 characters
/// (closure.js safeText).
fn safe_text(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    let units: Vec<u16> = clean.encode_utf16().collect();
    if units.len() > 100 {
        format!("{}...", String::from_utf16_lossy(&units[..100]))
    } else {
        clean
    }
}

/// A parameter's value as FHIRsmith reads it (worker.js getParameterValue).
fn parameter_value(p: &Value) -> Option<&Value> {
    if let Some(r) = p.get("resource") {
        return Some(r);
    }
    [
        "valueString",
        "valueCode",
        "valueUri",
        "valueCanonical",
        "valueUrl",
        "valueBoolean",
        "valueInteger",
        "valueDecimal",
        "valueId",
        "valueDateTime",
        "valueDate",
        "valueTime",
        "valueCoding",
        "valueCodeableConcept",
        "valueIdentifier",
        "valueQuantity",
    ]
    .iter()
    .find_map(|k| p.get(*k))
}

/// A value as JavaScript's `String()` writes it (iterative, single buffer to avoid
/// O(depth * N) copying and deep stack recursion on nested arrays).
fn js_string(v: &Value) -> String {
    use std::fmt::Write as _;
    enum Work<'a> {
        Val(&'a Value),
        Comma,
    }
    let mut out = String::new();
    let mut stack = vec![Work::Val(v)];
    while let Some(item) = stack.pop() {
        match item {
            Work::Comma => out.push(','),
            Work::Val(cur) => match cur {
                Value::String(s) => out.push_str(s),
                Value::Number(n) => match n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e21)
                {
                    Some(f) => {
                        let _ = write!(out, "{f}");
                    }
                    None => {
                        let _ = write!(out, "{n}");
                    }
                },
                Value::Object(_) => out.push_str("[object Object]"),
                Value::Array(a) => {
                    for (i, child) in a.iter().enumerate().rev() {
                        stack.push(Work::Val(child));
                        if i > 0 {
                            stack.push(Work::Comma);
                        }
                    }
                }
                Value::Null => out.push_str("null"),
                Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            },
        }
    }
    out
}

/// JavaScript's `<` on strings (UTF-16 code units).
fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A `$closure` request, read: what is checked before the table is waited for.
pub struct Call {
    pub name: String,
    concepts: Vec<Value>,
    config: Vec<Value>,
    version: Option<Value>,
    reset: bool,
    dispose: bool,
    /// the request's `displayLanguage` and HTTP languages (`__Accept-Language`,
    /// `__Content-Language`): the displays of the concepts it adds are in them
    languages: Vec<Value>,
}

struct Table {
    id: i64,
    version: i64,
}

/// A concept as the response shows it.
struct Shown {
    system: String,
    code: String,
    display: Option<String>,
}

/// The `$closure` tables: the store and the locks of the tables in use.
pub struct Closure {
    settings: Settings,
    path: PathBuf,
    /// connections not in use (a file database)
    idle: Mutex<Vec<Connection>>,
    /// an in-memory database (tests): its one connection
    memory: Option<Mutex<Connection>>,
    locks: Arc<Locks>,
}

/// The tables in use: each one's lock and how many calls hold or wait for it.
#[derive(Default)]
struct Locks(Mutex<HashMap<String, Queue>>);

/// A table's lock, and how many calls hold or wait for it.
type Queue = (Arc<tokio::sync::Mutex<()>>, u64);

/// A call's place in a table's queue; leaving it (also by giving up) frees the place.
struct Ticket {
    locks: Arc<Locks>,
    name: String,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut map = self.locks.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&self.name) {
            entry.1 -= 1;
            if entry.1 == 0 {
                map.remove(&self.name);
            }
        }
    }
}

/// The use of one table, until dropped.
pub struct TableGuard {
    _held: tokio::sync::OwnedMutexGuard<()>,
    _ticket: Ticket,
}

impl Locks {
    /// A place in the queue of `name`, unless `max` calls hold it already.
    fn enter(
        self: &Arc<Self>,
        name: &str,
        max: u64,
    ) -> Option<(Ticket, Arc<tokio::sync::Mutex<()>>)> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(name.to_owned()).or_default();
        if entry.1 >= max {
            return None;
        }
        entry.1 += 1;
        let lock = entry.0.clone();
        drop(map);
        Some((
            Ticket {
                locks: self.clone(),
                name: name.to_owned(),
            },
            lock,
        ))
    }
}

const SCHEMA: &str = "
    PRAGMA journal_mode = WAL;
    CREATE TABLE IF NOT EXISTS closure_table(
        id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, version INTEGER NOT NULL,
        created INTEGER NOT NULL, last_used INTEGER NOT NULL,
        concept_count INTEGER NOT NULL, entry_count INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS closure_table_used ON closure_table(last_used);
    CREATE TABLE IF NOT EXISTS closure_param(
        table_id INTEGER NOT NULL, seq INTEGER NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL,
        PRIMARY KEY(table_id, seq)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS closure_concept(
        id INTEGER PRIMARY KEY, table_id INTEGER NOT NULL, system TEXT NOT NULL,
        code TEXT NOT NULL, display TEXT, added_version INTEGER NOT NULL,
        UNIQUE(table_id, system, code));
    CREATE TABLE IF NOT EXISTS closure_entry(
        table_id INTEGER NOT NULL, source_id INTEGER NOT NULL, target_id INTEGER NOT NULL,
        equivalent INTEGER NOT NULL, added_version INTEGER NOT NULL,
        PRIMARY KEY(table_id, source_id, target_id)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS closure_entry_version ON closure_entry(table_id, added_version);";

fn storage(error: rusqlite::Error) -> TxError {
    eprintln!("Closure store failed: {error}");
    TxError::new(500, "exception", "Unable to access the closure tables")
}

impl Closure {
    /// Opens (or creates) the database at `path` (`:memory:`: one in memory).
    pub fn open(settings: Settings, path: &Path) -> rusqlite::Result<Self> {
        let connection = Self::connect(path)?;
        connection.execute_batch(SCHEMA)?;
        let (idle, memory) = if path == Path::new(":memory:") {
            (vec![], Some(Mutex::new(connection)))
        } else {
            (vec![connection], None)
        };
        Ok(Self {
            settings,
            path: path.to_owned(),
            idle: Mutex::new(idle),
            memory,
            locks: Arc::default(),
        })
    }

    fn connect(path: &Path) -> rusqlite::Result<Connection> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(10))?;
        // a commit is not flushed to disk on its own, only at the write-ahead log's
        // checkpoints: as FHIRsmith's (better-sqlite3 is built with WAL synchronous = NORMAL).
        // A crash of the process loses nothing; a power cut may lose the last calls' writes,
        // never the database.
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.set_prepared_statement_cache_capacity(32);
        Ok(connection)
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `f` on a connection of the store.
    fn with<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, TxError> {
        if let Some(memory) = &self.memory {
            let mut connection = memory.lock().unwrap_or_else(|e| e.into_inner());
            return f(&mut connection).map_err(storage);
        }
        let taken = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let mut connection = match taken {
            Some(connection) => connection,
            None => Self::connect(&self.path).map_err(storage)?,
        };
        let result = f(&mut connection).map_err(storage);
        self.idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(connection);
        result
    }

    /// Waits for the use of table `name`: refused (429) at once when `max_queue` calls hold or
    /// wait for it, or after `lock_timeout` seconds. Calls get the table in the order they
    /// came; one that gives up (or whose client goes away: the future is dropped) leaves the
    /// queue.
    pub async fn lock(&self, name: &str) -> Result<TableGuard, TxError> {
        let busy = || {
            issue(
                429,
                "too-costly",
                "too-costly",
                "CLOSURE_TABLE_BUSY",
                format!(
                    "The closure table '{name}' is busy with other requests. Try again shortly"
                ),
            )
        };
        let (ticket, lock) = self
            .locks
            .enter(name, limit(self.settings.max_queue))
            .ok_or_else(busy)?;
        let held = match self.settings.lock_timeout {
            0 => lock.lock_owned().await,
            seconds => tokio::time::timeout(Duration::from_secs(seconds), lock.lock_owned())
                .await
                .map_err(|_| busy())?,
        };
        Ok(TableGuard {
            _held: held,
            _ticket: ticket,
        })
    }

    /// Reads a request's parameters and makes the checks FHIRsmith makes before it waits
    /// for the table (closure.js closure, readName).
    pub fn read(&self, payload: &Value) -> Result<Call, TxError> {
        let list: Vec<&Value> = payload["parameter"]
            .as_array()
            .map(|a| a.iter().filter(|p| p["name"] != "cache-id").collect())
            .unwrap_or_default();
        let name = list
            .iter()
            .find(|p| p["name"] == "name")
            .and_then(|p| parameter_value(p))
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                issue(
                    400,
                    "required",
                    "invalid-data",
                    "CLOSURE_NAME_REQUIRED",
                    "$closure requires a 'name' parameter naming the closure table".into(),
                )
            })?;
        if name
            .chars()
            .any(|c| c.is_whitespace() || c == '\u{feff}' || c.is_control())
            || name.encode_utf16().count() > 64
        {
            return Err(issue(
                400,
                "invalid",
                "invalid-data",
                "CLOSURE_NAME_INVALID",
                format!(
                    "The closure table name '{}' is not valid: it must not contain white space, and must be no more than 64 characters long",
                    safe_text(name)
                ),
            ));
        }
        if self.settings.require_uuid_names && !is_uuid(name) {
            return Err(issue(
                400,
                "invalid",
                "invalid-data",
                "CLOSURE_NAME_NOT_UUID",
                format!(
                    "The closure table name '{name}' is not valid: this server requires closure table names to be UUIDs"
                ),
            ));
        }
        let mut call = Call {
            name: name.to_owned(),
            concepts: vec![],
            config: vec![],
            version: None,
            reset: false,
            dispose: false,
            languages: vec![],
        };
        let flag = |p: &Value| p["valueBoolean"] == true || p["valueString"] == "true";
        for p in list {
            match p["name"].as_str().unwrap_or_default() {
                "concept" => call.concepts.push(p.clone()),
                n if CONFIG_PARAMS.contains(&n) => call.config.push(p.clone()),
                "version" => call.version = Some(p.clone()),
                "reset" => call.reset = flag(p),
                "dispose" => call.dispose = flag(p),
                // displayLanguage and the language headers: the displays of the concepts added
                // are in them (closure.js languageParams)
                n if n == "displayLanguage" || n.starts_with("__") => {
                    call.languages.push(p.clone())
                }
                // (anything else is ignored, as everywhere in the server)
                _ => {}
            }
        }
        let invalid = |id: &str, text: &str| issue(400, "invalid", "invalid-data", id, text.into());
        if call.dispose {
            if !call.concepts.is_empty()
                || call.version.is_some()
                || call.reset
                || !call.config.is_empty()
            {
                return Err(invalid(
                    "CLOSURE_DISPOSE_NOT_ALONE",
                    "A $closure request that disposes of the closure table can only name the table: it cannot also add concepts, resynchronise, reset or configure it",
                ));
            }
            return Ok(call);
        }
        if !call.concepts.is_empty() && call.version.is_some() {
            return Err(invalid(
                "CLOSURE_CONCEPT_AND_VERSION",
                "A $closure request can add concepts or resynchronise from a version, but not both at once",
            ));
        }
        let most = limit(self.settings.max_concepts_per_request);
        if call.concepts.len() as u64 > most {
            return Err(issue(
                422,
                "too-costly",
                "too-costly",
                "CLOSURE_TOO_MANY_REQUEST_CONCEPTS",
                format!("A single $closure request can add at most {most} concepts on this server"),
            ));
        }
        let size: u64 = call
            .config
            .iter()
            .map(|p| serde_json::to_string(p).map_or(0, |t| t.encode_utf16().count() as u64))
            .sum();
        let most = limit(self.settings.max_config_size);
        if size > most {
            return Err(issue(
                422,
                "too-costly",
                "too-costly",
                "CLOSURE_CONFIG_TOO_LARGE",
                format!(
                    "The configuration supplied for this closure table (mostly the tx-resource parameters) is larger than this server will keep, which is {most} bytes"
                ),
            ));
        }
        Ok(call)
    }

    /// Answers a call, holding its table (`lock`).
    pub fn run(
        &self,
        catalog: &Arc<Catalog>,
        call: Call,
        release: Release,
        control: Option<(Instant, Arc<AtomicBool>)>,
    ) -> Result<Value, TxError> {
        let name = call.name.as_str();
        if call.dispose {
            self.drop_table(name)?;
            return Ok(concept_map(name, 0, &[], release));
        }
        let initialise = call.reset || (call.concepts.is_empty() && call.version.is_none());
        let mut table = self.table(name)?;
        if initialise {
            if call.version.is_some() {
                return Err(issue(400, "invalid", "invalid-data", "CLOSURE_RESET_AND_VERSION",
                    "A $closure request can reset the closure table or resynchronise from a version, but not both at once".into()));
            }
            if table.is_some() && !call.reset {
                return Err(issue(
                    409,
                    "duplicate",
                    "business-rule",
                    "CLOSURE_TABLE_EXISTS",
                    format!(
                        "The closure table '{name}' already exists. To discard its content and start again, include the parameter reset = true"
                    ),
                ));
            }
            let most = limit(self.settings.max_tables);
            if table.is_none()
                && self.with(|c| {
                    c.query_row("SELECT count(*) FROM closure_table", [], |r| {
                        r.get::<_, i64>(0)
                    })
                })? as u64
                    >= most
            {
                return Err(issue(
                    422,
                    "too-costly",
                    "too-costly",
                    "CLOSURE_TOO_MANY_TABLES",
                    format!(
                        "This server holds at most {most} closure tables, and has no room for another"
                    ),
                ));
            }
            let created = self.create_table(name, &call.config)?;
            if call.concepts.is_empty() {
                return Ok(concept_map(name, created.version, &[], release));
            }
            table = Some(created);
        } else if table.is_none() {
            return Err(issue(
                404,
                "not-found",
                "not-found",
                "CLOSURE_TABLE_UNKNOWN",
                format!(
                    "The closure table '{name}' does not exist on this server. Initialise it first, with a $closure request that names it and has no concepts"
                ),
            ));
        } else if let Some(p) = call.config.first() {
            return Err(issue(
                400,
                "invalid",
                "invalid-data",
                "CLOSURE_CONFIG_NOT_ALLOWED",
                format!(
                    "The parameter '{}' configures a closure table, so it can only be supplied when the table is initialised (or reset)",
                    p["name"].as_str().unwrap_or_default()
                ),
            ));
        }
        let table = table.expect("created or found");
        match &call.version {
            Some(version) => self.resync(&table, name, version, release),
            None => self.add(catalog, &table, &call, release, control),
        }
    }

    fn table(&self, name: &str) -> Result<Option<Table>, TxError> {
        self.with(|c| {
            c.prepare_cached("SELECT id, version FROM closure_table WHERE name = ?")?
                .query_row([name], |r| {
                    Ok(Table {
                        id: r.get(0)?,
                        version: r.get(1)?,
                    })
                })
                .optional()
        })
    }

    fn delete(tx: &rusqlite::Transaction, id: i64) -> rusqlite::Result<()> {
        for statement in [
            "DELETE FROM closure_entry WHERE table_id = ?",
            "DELETE FROM closure_concept WHERE table_id = ?",
            "DELETE FROM closure_param WHERE table_id = ?",
            "DELETE FROM closure_table WHERE id = ?",
        ] {
            tx.prepare_cached(statement)?.execute([id])?;
        }
        Ok(())
    }

    /// Deletes table `name`, if there is one.
    fn drop_table(&self, name: &str) -> Result<bool, TxError> {
        self.with(|c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let id: Option<i64> = tx
                .prepare_cached("SELECT id FROM closure_table WHERE name = ?")?
                .query_row([name], |r| r.get(0))
                .optional()?;
            if let Some(id) = id {
                Self::delete(&tx, id)?;
            }
            tx.commit()?;
            Ok(id.is_some())
        })
    }

    /// Creates table `name` with its configuration, replacing any of that name.
    fn create_table(&self, name: &str, config: &[Value]) -> Result<Table, TxError> {
        let now = now_ms();
        self.with(|c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let old: Option<i64> = tx
                .prepare_cached("SELECT id FROM closure_table WHERE name = ?")?
                .query_row([name], |r| r.get(0))
                .optional()?;
            if let Some(old) = old {
                Self::delete(&tx, old)?;
            }
            tx.prepare_cached("INSERT INTO closure_table(name, version, created, last_used, concept_count, entry_count) VALUES (?, 0, ?, ?, 0, 0)")?
                .execute(params![name, now, now])?;
            let id = tx.last_insert_rowid();
            for (seq, p) in config.iter().enumerate() {
                tx.prepare_cached("INSERT INTO closure_param VALUES (?, ?, ?, ?)")?.execute(params![
                    id,
                    seq as i64,
                    p["name"].as_str().unwrap_or_default(),
                    p.to_string()
                ])?;
            }
            tx.commit()?;
            Ok(Table { id, version: 0 })
        })
    }

    fn touch(&self, table: &Table) -> Result<(), TxError> {
        self.with(|c| {
            c.prepare_cached("UPDATE closure_table SET last_used = ? WHERE id = ?")?
                .execute(params![now_ms(), table.id])
                .map(|_| ())
        })
    }

    /// Every entry added after `version`, at the table's version (closure.js resync).
    fn resync(
        &self,
        table: &Table,
        name: &str,
        version: &Value,
        release: Release,
    ) -> Result<Value, TxError> {
        let raw = parameter_value(version).cloned().unwrap_or(Value::Null);
        let asked = match &raw {
            Value::Number(n) => n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64),
            other => {
                let text = js_string(other);
                (!text.is_empty() && text.len() <= 15 && text.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| text.parse().ok())
                    .flatten()
            }
        }
        .filter(|&v| v >= 0 && v <= table.version)
        .ok_or_else(|| {
            issue(400, "invalid", "invalid-data", "CLOSURE_VERSION_INVALID", format!(
                "The version '{}' is not valid for the closure table '{name}': it must be a whole number between 0 and the table's current version, {}",
                safe_text(&js_string(&raw)), table.version))
        })?;
        self.touch(table)?;
        let entries = self.with(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT s.system, s.code, s.display, t.system, t.code, t.display, e.equivalent
                   FROM closure_entry e
                   JOIN closure_concept s ON s.id = e.source_id
                   JOIN closure_concept t ON t.id = e.target_id
                  WHERE e.table_id = ? AND e.added_version > ?",
            )?;
            let rows = stmt.query_map(params![table.id, asked], |r| {
                Ok((
                    Shown {
                        system: r.get(0)?,
                        code: r.get(1)?,
                        display: r.get(2)?,
                    },
                    Shown {
                        system: r.get(3)?,
                        code: r.get(4)?,
                        display: r.get(5)?,
                    },
                    if r.get::<_, bool>(6)? {
                        EQUIVALENT
                    } else {
                        NARROWER
                    },
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        let shown: Vec<(&Shown, &Shown, &str)> =
            entries.iter().map(|(s, t, r)| (s, t, *r)).collect();
        Ok(concept_map(name, table.version, &shown, release))
    }

    /// Adds the call's concepts (closure.js add, workOutAdd): nothing is written unless every
    /// concept is known and every limit kept.
    fn add(
        &self,
        catalog: &Arc<Catalog>,
        table: &Table,
        call: &Call,
        release: Release,
        control: Option<(Instant, Arc<AtomicBool>)>,
    ) -> Result<Value, TxError> {
        let name = call.name.as_str();
        // the table's configuration, replayed, and the request's languages
        let (stored, existing) = self.with(|c| {
            let stored = c
                .prepare_cached("SELECT value FROM closure_param WHERE table_id = ? ORDER BY seq")?
                .query_map([table.id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let existing = c
                .prepare_cached("SELECT id, system, code, display FROM closure_concept WHERE table_id = ? ORDER BY id")?
                .query_map([table.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((stored, existing))
        })?;
        let mut parameter: Vec<Value> = stored
            .iter()
            .filter_map(|text| serde_json::from_str(text).ok())
            .collect();
        parameter.extend(call.languages.iter().cloned());
        let payload = json!({"resourceType": "Parameters", "parameter": parameter});
        catalog.refuse_special_in_params(&payload, false, |_| None)?;
        let mut view = catalog.view(vec![], &payload);
        view.release = release;
        if let Some((deadline, cancelled)) = control {
            view = view.with_control(deadline, cancelled);
        }
        let known: HashSet<(String, String)> = existing
            .iter()
            .map(|(_, s, c, _)| (s.clone(), c.clone()))
            .collect();
        let (fresh, versions) = crate::engine::closure::locate(&view, &call.concepts, &known)?;
        if fresh.is_empty() {
            self.touch(table)?;
            return Ok(concept_map(name, table.version, &[], release));
        }
        let most = limit(self.settings.max_concepts_per_table);
        if (existing.len() + fresh.len()) as u64 > most {
            return Err(issue(
                422,
                "too-costly",
                "too-costly",
                "CLOSURE_TOO_MANY_CONCEPTS",
                format!(
                    "The closure table '{name}' can hold at most {most} concepts on this server"
                ),
            ));
        }
        let all: Vec<(&str, &str)> = existing
            .iter()
            .map(|(_, s, c, _)| (s.as_str(), c.as_str()))
            .chain(fresh.iter().map(|c| (c.system.as_str(), c.code.as_str())))
            .collect();
        let relations = crate::engine::closure::relate(&view, &all, existing.len(), &versions)?;
        view.check()?;
        let entry_count: i64 = self.with(|c| {
            c.prepare_cached("SELECT entry_count FROM closure_table WHERE id = ?")?
                .query_row([table.id], |r| r.get(0))
        })?;
        let room = limit(self.settings.max_entries_per_request).min(
            limit(self.settings.max_entries_per_table).saturating_sub(entry_count.max(0) as u64),
        );
        if relations.len() as u64 > room {
            return Err(issue(
                422,
                "too-costly",
                "too-costly",
                "CLOSURE_TOO_MANY_ENTRIES",
                format!(
                    "Adding these concepts would put more entries into the closure table '{name}' than this server allows, in one request or in total"
                ),
            ));
        }
        // (source, target, equivalent) by position in `all`
        let entries: Vec<(usize, usize, bool)> = relations
            .iter()
            .map(|&(n, o, outcome)| match outcome {
                "subsumes" => (o, n, false),
                "equivalent" => (n, o, true),
                _ => (n, o, false),
            })
            .collect();
        let version = table.version + 1;
        let now = now_ms();
        let first = existing.len();
        self.with(|c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut ids: Vec<i64> = existing.iter().map(|(id, ..)| *id).collect();
            for f in &fresh {
                tx.prepare_cached("INSERT INTO closure_concept(table_id, system, code, display, added_version) VALUES (?, ?, ?, ?, ?)")?
                    .execute(params![table.id, f.system, f.code, f.display, version])?;
                ids.push(tx.last_insert_rowid());
            }
            let mut added = 0;
            for &(s, t, equivalent) in &entries {
                added += tx
                    .prepare_cached("INSERT OR IGNORE INTO closure_entry VALUES (?, ?, ?, ?, ?)")?
                    .execute(params![table.id, ids[s], ids[t], equivalent, version])?;
            }
            tx.prepare_cached("UPDATE closure_table SET version = ?, last_used = ?, concept_count = concept_count + ?, entry_count = entry_count + ? WHERE id = ?")?
                .execute(params![version, now, fresh.len() as i64, added as i64, table.id])?;
            tx.commit()
        })?;
        let shown_of = |n: usize| -> Shown {
            if n >= first {
                let f = &fresh[n - first];
                Shown {
                    system: f.system.clone(),
                    code: f.code.clone(),
                    display: f.display.clone(),
                }
            } else {
                let (_, s, c, d) = &existing[n];
                Shown {
                    system: s.clone(),
                    code: c.clone(),
                    display: d.clone(),
                }
            }
        };
        let rows: Vec<(Shown, Shown, &str)> = entries
            .iter()
            .map(|&(s, t, eq)| {
                (
                    shown_of(s),
                    shown_of(t),
                    if eq { EQUIVALENT } else { NARROWER },
                )
            })
            .collect();
        let shown: Vec<(&Shown, &Shown, &str)> = rows.iter().map(|(s, t, r)| (s, t, *r)).collect();
        Ok(concept_map(name, version, &shown, release))
    }

    /// Drops the tables nobody has used for `retention_days` (none when 0), each while no
    /// call holds it; returns their names.
    pub fn prune(&self) -> Result<Vec<String>, TxError> {
        if self.settings.retention_days == 0 {
            return Ok(vec![]);
        }
        let cutoff = now_ms() - (self.settings.retention_days as i64).saturating_mul(86_400_000);
        let stale: Vec<String> = self.with(|c| {
            c.prepare_cached("SELECT name FROM closure_table WHERE last_used < ?")?
                .query_map([cutoff], |r| r.get(0))?
                .collect()
        })?;
        let mut dropped = Vec::new();
        for name in stale {
            // (a table in use is not stale: it is looked at again on the next round)
            let Some((ticket, lock)) = self.locks.enter(&name, u64::MAX) else {
                continue;
            };
            let Ok(_held) = lock.try_lock_owned() else {
                continue;
            };
            let gone = self.with(|c| {
                let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let id: Option<i64> = tx
                    .prepare_cached(
                        "SELECT id FROM closure_table WHERE name = ? AND last_used < ?",
                    )?
                    .query_row(params![name, cutoff], |r| r.get(0))
                    .optional()?;
                if let Some(id) = id {
                    Self::delete(&tx, id)?;
                }
                tx.commit()?;
                Ok(id.is_some())
            })?;
            drop(ticket);
            if gone {
                dropped.push(name);
            }
        }
        Ok(dropped)
    }

    /// The tables, concepts and entries kept, and the database's size on disk (the file and
    /// its write-ahead log; null in memory), as FHIRsmith's home page reports them.
    pub fn totals(&self) -> Result<Value, TxError> {
        let (tables, concepts, entries): (i64, i64, i64) = self.with(|c| {
            c.query_row(
                "SELECT count(*), coalesce(sum(concept_count), 0), coalesce(sum(entry_count), 0) FROM closure_table",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })?;
        let bytes = self.memory.is_none().then(|| {
            let mut wal = self.path.clone().into_os_string();
            wal.push("-wal");
            [self.path.clone(), PathBuf::from(wal)]
                .iter()
                .filter_map(|p| std::fs::metadata(p).ok())
                .map(|m| m.len())
                .sum::<u64>()
        });
        Ok(json!({
            "tables": tables, "concepts": concepts, "entries": entries, "bytes": bytes,
            "retentionDays": (self.settings.retention_days > 0).then_some(self.settings.retention_days)
        }))
    }
}

fn is_uuid(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// The answer: a ConceptMap of the entries, one group per source and target system, the
/// groups by system, the elements by code and each element's targets by code
/// (closure.js buildConceptMap). R4 gives the relationship as the equivalence the R4
/// OperationDefinition names (`subsumes`: the target subsumes the source, or `equal`).
fn concept_map(
    name: &str,
    version: i64,
    entries: &[(&Shown, &Shown, &str)],
    release: Release,
) -> Value {
    let mut cm = json!({
        "resourceType": "ConceptMap",
        "version": version.to_string(),
        "title": format!("Closure table {name}"),
        "status": "active",
        "experimental": true,
        "date": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    });
    // source system -> target system -> source code -> (display, targets)
    type Element<'a> = (Option<&'a str>, Vec<(&'a Shown, &'a str)>);
    let mut groups: HashMap<&str, HashMap<&str, HashMap<&str, Element>>> = HashMap::new();
    for (source, target, relationship) in entries {
        groups
            .entry(&source.system)
            .or_default()
            .entry(&target.system)
            .or_default()
            .entry(&source.code)
            .or_insert_with(|| (source.display.as_deref(), vec![]))
            .1
            .push((target, relationship));
    }
    let mut group = Vec::new();
    let mut sources: Vec<_> = groups.into_iter().collect();
    sources.sort_by(|a, b| js_cmp(a.0, b.0));
    for (source, by_target) in sources {
        let mut targets: Vec<_> = by_target.into_iter().collect();
        targets.sort_by(|a, b| js_cmp(a.0, b.0));
        for (target, elements) in targets {
            let mut elements: Vec<_> = elements.into_iter().collect();
            elements.sort_by(|a, b| js_cmp(a.0, b.0));
            let element: Vec<Value> = elements
                .into_iter()
                .map(|(code, (display, mut to))| {
                    to.sort_by(|a, b| js_cmp(&a.0.code, &b.0.code));
                    let mut el = json!({"code": code});
                    if let Some(d) = display.filter(|d| !d.is_empty()) {
                        el["display"] = d.into();
                    }
                    el["target"] = to
                        .into_iter()
                        .map(|(t, relationship)| {
                            let mut v = json!({"code": t.code});
                            if let Some(d) = t.display.as_deref().filter(|d| !d.is_empty()) {
                                v["display"] = d.into();
                            }
                            match release {
                                Release::R3 | Release::R4 => {
                                    v["equivalence"] = if relationship == EQUIVALENT {
                                        "equal"
                                    } else {
                                        "subsumes"
                                    }
                                    .into();
                                }
                                Release::R5 | Release::R6 => {
                                    v["relationship"] = relationship.into()
                                }
                            }
                            v
                        })
                        .collect();
                    el
                })
                .collect();
            group.push(json!({"source": source, "target": target, "element": element}));
        }
    }
    if !group.is_empty() {
        cm["group"] = group.into();
    }
    cm
}
