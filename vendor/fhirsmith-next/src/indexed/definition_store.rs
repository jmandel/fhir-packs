//! Deferred ValueSet definition storage, file-backed expansion rows, JSON compaction, and digests.
use super::Indexed;
use crate::{TxError, list};
use serde_json::Value;
use std::sync::Arc;

/// The cheap part of a package file's stat needed when expansion rows stay in the file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FileStamp(u64, Option<std::time::SystemTime>);

impl From<&std::fs::Metadata> for FileStamp {
    fn from(meta: &std::fs::Metadata) -> Self {
        Self(meta.len(), meta.modified().ok())
    }
}

/// The file a resource was read from, as it was when read: its expansion rows are read
/// from it again for a read of the whole resource (`StoredContains::File`).
#[derive(Clone)]
pub struct SourceFile {
    pub path: std::path::PathBuf,
    stamp: FileStamp,
}
impl SourceFile {
    pub fn of(path: &std::path::Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        Ok(Self::from_stamp(path, FileStamp::from(&meta)))
    }

    pub(super) fn from_stamp(path: &std::path::Path, stamp: FileStamp) -> Self {
        Self {
            path: path.to_owned(),
            stamp,
        }
    }
    pub fn bytes(&self) -> u64 {
        self.stamp.0
    }
    /// The file's `expansion.contains`, when the file is still as it was read.
    fn contains(&self) -> Result<Value, String> {
        let unchanged =
            std::fs::metadata(&self.path).is_ok_and(|now| FileStamp::from(&now) == self.stamp);
        if !unchanged {
            return Err(format!(
                "{}: changed since the server read it; restart the server to serve its expansion rows",
                self.path.display()
            ));
        }
        let bytes =
            std::fs::read(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
        let mut whole: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(whole["expansion"]["contains"].take())
    }
}

/// The least a supplied ValueSet's compose takes as a tree (`packed::value_bytes`) for its
/// upload index to keep it as text (`Indexed::upload`): about 15,000 listed codes. A
/// smaller one stays a tree (counted as such by the upload store), as it is parsed again
/// whenever the parsed definitions kept (`DEFINITIONS`) have let it go.
pub(super) const DEFERRED_COMPOSE_BYTES: usize = 4 << 20;
/// The least text of a definition that is kept parsed by when it was last used, not when it
/// was parsed (`Indexed::parsed_definition`).
const RECENTLY_USED_DEFINITION_BYTES: usize = 64 << 10;
/// How much definition text (`Indexed::definition`) the definitions kept parsed may
/// have together.
pub(super) const DEFINITION_TEXT_BYTES: usize = 16 << 20;
static DEFINITIONS: std::sync::LazyLock<
    std::sync::Mutex<crate::cache::ByteBoundedLru<usize, Arc<Value>>>,
> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(crate::cache::ByteBoundedLru::new(
        usize::MAX,
        DEFINITION_TEXT_BYTES,
    ))
});

/// The `system` (non-empty) and `version` (when a string) of each include of a
/// resource's compose, in order.
pub(crate) fn include_systems(resource: &Value) -> Vec<(String, Option<String>)> {
    list(&resource["compose"], "include")
        .iter()
        .filter_map(|include| {
            let system = include["system"].as_str().filter(|s| !s.is_empty())?;
            Some((
                system.to_owned(),
                include["version"].as_str().map(str::to_owned),
            ))
        })
        .collect()
}

/// An installed ValueSet's resource with its compose, as JSON text: in memory, or in the
/// value-set store of its package (`crate::package_store::ValueSets`), by row.
pub(super) enum Definition {
    Text(Box<str>),
    Stored(Arc<crate::package_store::ValueSets>, i64),
}
impl Definition {
    fn try_text(&self) -> Result<std::borrow::Cow<'_, str>, TxError> {
        match self {
            Self::Text(text) => Ok(std::borrow::Cow::Borrowed(text)),
            Self::Stored(store, row) => store.try_definition(*row).map(std::borrow::Cow::Owned),
        }
    }
}

/// What a value-set store keeps of an installed ValueSet (`Indexed::value_set_row`).
#[derive(Clone)]
pub struct ValueSetRow {
    pub metadata: Value,
    pub definition: Option<String>,
    pub imports: Vec<String>,
    pub costly: bool,
    pub include_systems: Vec<(String, Option<String>)>,
    /// The position of `expansion.contains` among the expansion's keys, when the rows were
    /// left in the file.
    pub contains_at: Option<usize>,
}

/// Where the expansion rows of an installed ValueSet are kept, with their position
/// among the expansion's keys.
pub(super) enum StoredContains {
    /// As JSON text (a resource that was not the whole content of a file).
    Text(usize, Box<str>),
    /// In the file the resource was read from.
    File(usize, SourceFile),
    Leaf(usize, Arc<dyn Fn() -> Result<Value, String> + Send + Sync>),
}

pub(super) fn detach_stored_contains(
    resource: &mut Value,
    file: Option<&SourceFile>,
) -> Option<StoredContains> {
    if resource["resourceType"] != "ValueSet" || !resource["compose"].is_object() {
        return None;
    }
    let expansion = resource.get_mut("expansion")?.as_object_mut()?;
    let position = expansion.keys().position(|key| key == "contains")?;
    let rows = expansion.shift_remove("contains")?;
    Some(match file {
        Some(file) => StoredContains::File(position, file.clone()),
        None => StoredContains::Text(position, rows.to_string().into()),
    })
}

/// `v` rebuilt with no spare capacity: every object and array holds exactly its entries.
/// Parsing and building grow them by doubling; an installed resource and its facts are
/// kept for the life of the catalog, so the spare room is given back once (the value is
/// the same, in the same order).
pub(super) fn compact(v: &mut Value) {
    let mut stack = vec![v];
    while let Some(cur) = stack.pop() {
        match cur {
            Value::Array(items) => {
                items.shrink_to_fit();
                for item in items.iter_mut() {
                    stack.push(item);
                }
            }
            Value::Object(fields) => {
                let old = std::mem::take(fields);
                let mut new = serde_json::Map::with_capacity(old.len());
                for (key, value) in old {
                    new.insert(key, value);
                }
                *fields = new;
                for (_, value) in fields.iter_mut() {
                    stack.push(value);
                }
            }
            _ => {}
        }
    }
}

/// The SHA-256 digest and length of a JSON value's compact text (`serde_json::to_vec`),
/// streamed through a small stack buffer to avoid heap-allocating the serialized bytes.
pub fn json_digest(value: &Value) -> ([u8; 32], usize) {
    use sha2::Digest;
    use std::io::Write;
    struct HashWriter {
        hasher: sha2::Sha256,
        buf: [u8; 4096],
        used: usize,
        len: usize,
    }
    impl HashWriter {
        #[inline]
        fn flush_buf(&mut self) {
            if self.used > 0 {
                self.hasher.update(&self.buf[..self.used]);
                self.used = 0;
            }
        }
    }
    impl Write for HashWriter {
        #[inline]
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.len += data.len();
            if data.len() >= self.buf.len() {
                self.flush_buf();
                self.hasher.update(data);
                return Ok(data.len());
            }
            if self.used + data.len() > self.buf.len() {
                self.flush_buf();
            }
            self.buf[self.used..self.used + data.len()].copy_from_slice(data);
            self.used += data.len();
            Ok(data.len())
        }
        #[inline]
        fn flush(&mut self) -> std::io::Result<()> {
            self.flush_buf();
            Ok(())
        }
    }
    let mut writer = HashWriter {
        hasher: sha2::Sha256::new(),
        buf: [0u8; 4096],
        used: 0,
        len: 0,
    };
    serde_json::to_writer(&mut writer, value).expect("JSON is serializable");
    writer.flush_buf();
    (writer.hasher.finalize().into(), writer.len)
}

impl Indexed {
    pub(crate) fn leaf_contains(
        &mut self,
        at: usize,
        read: impl Fn() -> Result<Value, String> + Send + Sync + 'static,
    ) {
        self.stored_contains = Some(StoredContains::Leaf(at, Arc::new(read)));
    }
    /// Record a pre-computed `json_digest` for this upload/indexed resource.
    pub(crate) fn set_content_digest(&self, digest: [u8; 32]) {
        let _ = self.content_digest.set(digest);
    }

    /// Exact SHA-256 digest of the whole resource's compact JSON (`json_digest`).
    /// O(1) when already populated at upload/index time; lazily computed and cached once otherwise.
    pub(crate) fn content_digest(&self) -> [u8; 32] {
        *self.content_digest.get_or_init(|| {
            if self.stored_contains.is_none()
                && let Some(Definition::Text(text)) = &self.definition
            {
                use sha2::Digest;
                return sha2::Sha256::digest(text.as_bytes()).into();
            }
            self.with_whole_resource(|whole| json_digest(whole).0)
        })
    }
    /// parsed JSON takes several times the memory of its text. Notes first what the
    /// catalog needs of every compose at load (`Indexed::new`: `compose_imports`,
    /// `costly_compose`).
    pub(super) fn defer_compose(&mut self) {
        if !self.resource["compose"].is_object() {
            return;
        }
        self.definition = Some(Definition::Text(self.resource.to_string().into()));
        if let Some(fields) = self.resource.as_object_mut() {
            fields.shift_remove("compose");
        }
        compact(&mut self.resource);
    }
    /// What a value-set store keeps of this installed ValueSet read from the whole of a
    /// file: None for another resource, or one whose definition or rows are not as
    /// `installed_from_file` leaves them for a package file.
    pub fn value_set_row(&self) -> Option<ValueSetRow> {
        if self.resource["resourceType"] != "ValueSet"
            || self
                .concept_index
                .get()
                .is_some_and(|c| !c.listed_displays.is_empty())
            || matches!(self.stored_contains, Some(StoredContains::Text(..)))
        {
            return None;
        }
        let definition = match &self.definition {
            None => None,
            Some(Definition::Text(text)) => Some(text.to_string()),
            Some(Definition::Stored(..)) => return None,
        };
        Some(ValueSetRow {
            metadata: self.resource.clone(),
            definition,
            imports: self.compose_imports.clone(),
            costly: self.costly_compose,
            include_systems: self.include_systems.clone(),
            contains_at: match &self.stored_contains {
                Some(StoredContains::File(at, _)) => Some(*at),
                _ => None,
            },
        })
    }
    /// An installed ValueSet whose definition is row `row` of `store` (`value_set_row`),
    /// read from the file `file`.
    pub fn stored_value_set_row(
        row: crate::package_store::StoredValueSetRow,
        store: &Arc<crate::package_store::ValueSets>,
        id: i64,
        file: &std::path::Path,
        checked: Option<FileStamp>,
    ) -> Result<Self, String> {
        let mut index = Self::with_resource(row.metadata);
        index.summarized = row.summary;
        index.compose_imports = row.imports;
        index.costly_compose = row.costly;
        index.include_systems = row.include_systems;
        index.definition = row
            .defined
            .then(|| Definition::Stored(Arc::clone(store), id));
        if let Some(at) = row.contains_at {
            index.stored_contains = Some(StoredContains::File(
                at,
                match checked {
                    Some(stamp) => SourceFile::from_stamp(file, stamp),
                    None => SourceFile::of(file).map_err(|e| format!("{}: {e}", file.display()))?,
                },
            ));
        }
        Ok(index)
    }
    /// The whole metadata of the resource: `resource`, but for a value set whose store
    /// keeps only a summary in memory (`package_store::value_set_summary`), read from the
    /// store.
    pub(crate) fn metadata(&self) -> std::borrow::Cow<'_, Value> {
        if self.summarized
            && let Some(Definition::Stored(store, row)) = &self.definition
        {
            match store.metadata(*row) {
                Ok(metadata) => return std::borrow::Cow::Owned(metadata),
                Err(e) => eprintln!("{}", e.message),
            }
        }
        std::borrow::Cow::Borrowed(&self.resource)
    }
    /// The resource with its concepts and compose: for a supplement held in a store (whose
    /// `resource` has no concepts), read back from the store; for an installed ValueSet,
    /// parsed from its `definition`.
    pub fn resource_with_concepts(&self) -> std::borrow::Cow<'_, Value> {
        if let Some(definition) = self.parsed_definition() {
            return std::borrow::Cow::Owned(Arc::unwrap_or_clone(definition));
        }
        if let Some(packed) = &self.packed {
            let mut whole = self.resource.clone();
            if let Some(members) = whole.as_object_mut() {
                let at = packed.resource_at.min(members.len());
                members.shift_insert(at, "concept".into(), Value::Array(packed.concepts()));
            }
            return std::borrow::Cow::Owned(whole);
        }
        if let Some(stored) = &self.stored {
            return std::borrow::Cow::Owned(stored.source().unwrap_or_else(|e| {
                eprintln!("{}", e.message);
                self.resource.clone()
            }));
        }
        match &self.disk {
            Some(db) => std::borrow::Cow::Owned(db.source().unwrap_or_else(|e| {
                eprintln!("{}", e.message);
                self.resource.clone()
            })),
            None => std::borrow::Cow::Borrowed(&self.resource),
        }
    }
    /// The text `resource_with_concepts` parses, for a code system held in a store (as
    /// imported); None for another resource.
    pub(crate) fn stored_source_text(&self) -> Option<String> {
        if self.definition.is_some() || self.stored_contains.is_some() {
            return None;
        }
        self.stored.as_ref()?.source_text().ok()
    }
    /// An installed ValueSet's parsed `definition`, propagating store/parse errors.
    pub(crate) fn try_parsed_definition(&self) -> Result<Option<Arc<Value>>, TxError> {
        let Some(stored) = self.definition.as_ref() else {
            return Ok(None);
        };
        let mut parsed = self.parsed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(definition) = parsed.upgrade() {
            // (a large one used again is kept the longest: it takes milliseconds to parse)
            if let Definition::Text(text) = stored
                && text.len() >= RECENTLY_USED_DEFINITION_BYTES
            {
                let mut kept = DEFINITIONS.lock().unwrap_or_else(|e| e.into_inner());
                let key = Arc::as_ptr(&definition) as usize;
                let _ = kept.get(&key);
            }
            return Ok(Some(definition));
        }
        let text = stored.try_text()?;
        if crate::json_deep::too_deep(text.as_bytes()).is_some() {
            return Err(TxError::new(
                500,
                "exception",
                "ValueSet definition exceeds maximum JSON nesting depth",
            ));
        }
        let value = crate::json_deep::from_str(&text).map_err(|e| {
            TxError::new(
                500,
                "exception",
                format!("Corrupt ValueSet definition JSON: {e}"),
            )
        })?;
        let definition = Arc::new(value);
        *parsed = Arc::downgrade(&definition);
        drop(parsed);
        let mut kept = DEFINITIONS.lock().unwrap_or_else(|e| e.into_inner());
        let key = Arc::as_ptr(&definition) as usize;
        // Oversized definitions (> DEFINITION_TEXT_BYTES) are skipped by ByteBoundedLru
        // without evicting existing cached definitions.
        let _ = kept.insert(key, Arc::clone(&definition), text.len());
        Ok(Some(definition))
    }
    /// An installed ValueSet's parsed `definition`: the one parsed last, while the most
    /// recently used definitions, up to `DEFINITION_TEXT_BYTES` of their text, are kept
    /// parsed (a large compose takes milliseconds to parse); `None` for other resources
    /// or when the backing definition cannot be read or parsed.
    pub(crate) fn parsed_definition(&self) -> Option<Arc<Value>> {
        match self.try_parsed_definition() {
            Ok(definition) => definition,
            Err(e) => {
                eprintln!("{}", e.message);
                None
            }
        }
    }
    /// The JSON text of `resource_with_concepts`, as a search that matches a resource's
    /// text reads it.
    pub(crate) fn definition_text(&self) -> std::borrow::Cow<'_, str> {
        match &self.definition {
            Some(definition) => match definition.try_text() {
                Ok(text) => text,
                Err(e) => {
                    eprintln!("{}", e.message);
                    std::borrow::Cow::Borrowed("{}")
                }
            },
            None => serde_json::to_string(&*self.resource_with_concepts())
                .unwrap_or_default()
                .into(),
        }
    }
    /// Put the stored expansion rows back into a copy of this resource that
    /// still has its expansion.
    pub(crate) fn restore_stored_contains(&self, copy: &mut Value) {
        if let Some(expansion) = copy.get_mut("expansion")
            && let Err(message) = self.restore_expansion_rows(expansion)
        {
            eprintln!("{message}");
        }
    }

    /// Only materialize detached rows after compose resolution selects the stored
    /// expansion. Keep the (potentially very large) compose shared with the catalog.
    pub(crate) fn detached_expansion(&self, expansion: &Value) -> Result<Option<Value>, TxError> {
        if self.stored_contains.is_none() {
            return Ok(None);
        }
        let mut copy = expansion.clone();
        self.restore_expansion_rows(&mut copy).map_err(|message| {
            // Source errors can include the local package path.
            eprintln!("{message}");
            TxError::new(500, "exception", "Could not load stored expansion rows")
        })?;
        Ok(Some(copy))
    }

    fn restore_expansion_rows(&self, expansion: &mut Value) -> Result<(), String> {
        let Some(expansion) = expansion.as_object_mut() else {
            return Ok(());
        };
        let (position, rows) = match &self.stored_contains {
            None => return Ok(()),
            Some(StoredContains::Text(position, text)) => {
                if crate::json_deep::too_deep(text.as_bytes()).is_some() {
                    return Err("Stored expansion rows exceed maximum JSON nesting depth".into());
                }
                let rows = crate::json_deep::from_str(text)
                    .map_err(|e| format!("Corrupt stored expansion rows JSON: {e}"))?;
                (position, rows)
            }
            Some(StoredContains::Leaf(position, read)) => (position, read()?),
            Some(StoredContains::File(position, file)) => (position, file.contains()?),
        };
        expansion.shift_insert((*position).min(expansion.len()), "contains".into(), rows);
        Ok(())
    }
    /// The resource as the package holds it.
    /// `f` of `whole_resource`, without copying an installed ValueSet's parsed definition.
    pub(crate) fn with_whole_resource<R>(&self, f: impl FnOnce(&Value) -> R) -> R {
        if self.stored_contains.is_none()
            && let Some(definition) = self.parsed_definition()
        {
            return f(&definition);
        }
        f(&self.whole_resource())
    }
    pub(crate) fn whole_resource(&self) -> std::borrow::Cow<'_, Value> {
        if self.stored_contains.is_none() {
            return self.resource_with_concepts();
        }
        let mut copy = self.resource_with_concepts().into_owned();
        self.restore_stored_contains(&mut copy);
        std::borrow::Cow::Owned(copy)
    }
}
