//! What the names of packages stand for, by the digest of their content.
//!
//! Many names of packages move: `hl7.terminology` is its latest version, `1.x.x` the latest that fits, and
//! `current` whatever was built last. A lock says once and for all which package each of them is. It is a small
//! JSON file that can be read, compared and kept with a project:
//!
//! ```json
//! {
//!   "format": "fhir-validator-lock/1",
//!   "names": { "a.guide#1.x.x": "a.guide#1.2.0" },
//!   "packages": {
//!     "a.guide#1.2.0": { "sha256": "...", "canonical": "http://a.org/guide", "url": "https://..." }
//!   }
//! }
//! ```
//!
//! Several processes may change one file: see [`Lock::save`].
//!
//! `url` is where the package came from, if it was downloaded. Since the digest is known, it does not matter who
//! sends it later. `"fetched": true` says that a package was fetched for the content of somebody; see `docs/PACKAGES.md`. `urls`, if there, has the canonical URLs of packages that were asked for but not used.
//!
//! Own texts: Java has no store, no lock and no prepared packages, and does not check what it unpacks.

use super::store::is_digest;
use crate::json::{self, escape, Node};
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const FORMAT: &str = "fhir-validator-lock/1";
/// Writers of a lock file wait for each other this long. Each needs a few milliseconds.
const PATIENCE: Duration = Duration::from_secs(30);

/// One package in a [`Lock`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Locked {
    pub digest: String,
    /// The id in its manifest, if it goes by another name.
    pub id: Option<String>,
    pub canonical: Option<String>,
    pub url: Option<String>,
    /// It came for the content of somebody, and must not change what others get.
    pub fetched: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lock {
    /// What was asked for, if that is not `id#version` of a package below.
    pub(crate) names: BTreeMap<String, String>,
    /// By `id#version`. The version is `current` for a current build, as in Java's package cache.
    pub(crate) packages: BTreeMap<String, Locked>,
    /// By id.
    pub(crate) urls: BTreeMap<String, String>,
}

fn texts(n: &Node, name: &str) -> Result<BTreeMap<String, String>, String> {
    let Some(n) = n.get(name) else { return Ok(BTreeMap::new()) };
    let read = |p: &json::Property| Some((p.name.clone(), p.value.as_str()?.to_string()));
    let all = n.as_object().and_then(|o| o.props.iter().map(read).collect::<Option<_>>());
    all.ok_or_else(|| format!("'{name}' has to be an object with texts"))
}

fn entry(name: &str, value: &str) -> String {
    format!("\"{}\": \"{}\"", escape(name), escape(value))
}

/// Keeps other writers of a file away until it is dropped. The operating system does this, and ends it when the
/// process ends, however that happens, so nothing can be left behind.
fn only_writer(file: &Path) -> Result<File, String> {
    // On Unix the folder will do. Elsewhere it takes a file, which stays, but does not mean anything.
    let place = match file.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(folder) => folder,
        None => Path::new("."),
    };
    #[cfg(unix)]
    let opened = File::open(place);
    #[cfg(not(unix))]
    let opened = File::create(place.join(format!(".{}.writers", file.file_name().unwrap_or_default().to_string_lossy())));
    let opened = opened.map_err(|e| format!("{}: {e}", place.display()))?;
    let start = Instant::now();
    loop {
        match opened.try_lock() {
            Ok(()) => return Ok(opened),
            Err(TryLockError::WouldBlock) if start.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(10)),
            Err(TryLockError::WouldBlock) => return Err(format!("{}: another process is writing it", file.display())),
            // Without this it would not be safe to go on.
            Err(TryLockError::Error(e)) => return Err(format!("{}: cannot keep other writers away: {e}", file.display())),
        }
    }
}

/// Keeps what is in the file and not in `own`. What `own` has is newer, unless another process changed the same
/// entry since `read`.
fn merge<V: Clone + PartialEq + Debug>(
    own: &mut BTreeMap<String, V>,
    read: &BTreeMap<String, V>,
    now: &BTreeMap<String, V>,
) -> Result<(), String> {
    for (name, value) in now {
        match own.get(name) {
            None => {
                own.insert(name.clone(), value.clone());
            }
            Some(v) if v == value || read.get(name) == Some(value) => {}
            Some(v) => return Err(format!("{name} is {value:?} there and {v:?} here")),
        }
    }
    Ok(())
}

impl Lock {
    pub fn read(source: &str) -> Result<Lock, String> {
        Lock::read_node(&json::parse_object_as_content(source)?)
    }

    pub fn read_node(n: &Node) -> Result<Lock, String> {
        if n.str_at("format") != Some(FORMAT) {
            return Err(format!("This is not a lock file of a known format ({FORMAT})"));
        }
        let mut lock = Lock { names: texts(n, "names")?, urls: texts(n, "urls")?, ..Lock::default() };
        for p in n.get("packages").and_then(Node::as_object).ok_or("'packages' is missing")?.props.iter() {
            let text = |name: &str| p.value.str_at(name).map(str::to_string);
            let digest = text("sha256").filter(|d| is_digest(d)).ok_or_else(|| format!("{} has no valid sha256", p.name))?;
            let fetched = p.value.get("fetched").and_then(Node::as_bool) == Some(true);
            let locked = Locked { digest, id: text("id"), canonical: text("canonical"), url: text("url"), fetched };
            lock.packages.insert(p.name.clone(), locked);
        }
        match lock.names.values().find(|v| !lock.packages.contains_key(*v)) {
            Some(v) => Err(format!("There is a name for {v}, which is not among the packages")),
            None => Ok(lock),
        }
    }

    pub fn read_file(file: &Path) -> Result<Lock, String> {
        let text = std::fs::read_to_string(file).map_err(|e| e.to_string());
        text.and_then(|t| Lock::read(&t)).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// What a file has that is to be written later: nothing if it does not exist.
    pub fn before(file: &Path) -> Result<Lock, String> {
        match file.try_exists() {
            Ok(false) => Ok(Lock::default()),
            _ => Lock::read_file(file),
        }
    }

    /// Puts what this lock has into a file, and keeps the rest of the file. `read` is what the file had when this
    /// lock was begun.
    ///
    /// Several processes can do this at once, and none loses what another wrote. If another process has changed
    /// something since `read` that is different here, the file stays as it is, and the error says so. Whoever
    /// reads the file gets the old or the new one, never a part.
    pub fn save(&self, file: &Path, read: &Lock) -> Result<Lock, String> {
        let _writer = only_writer(file)?;
        let now = Lock::before(file)?;
        let mut lock = self.clone();
        let merged = merge(&mut lock.packages, &read.packages, &now.packages)
            .and_then(|()| merge(&mut lock.names, &read.names, &now.names));
        merged.map_err(|e| format!("{} was not written, since another process changed it meanwhile: {e}. Run this again", file.display()))?;
        for (id, url) in &now.urls {
            lock.urls.entry(id.clone()).or_insert_with(|| url.clone());
        }
        lock.write(file)?;
        Ok(lock)
    }

    /// Puts exactly this lock into a file, unless somebody else has changed it since `read`.
    pub fn replace(&self, file: &Path, read: &Lock) -> Result<(), String> {
        let _writer = only_writer(file)?;
        if Lock::before(file)? != *read {
            return Err(format!("{} was not written, since another process changed it meanwhile. Run this again", file.display()));
        }
        self.write(file)
    }

    /// Only for the one that may write.
    fn write(&self, file: &Path) -> Result<(), String> {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        // One name is enough, as there is only one writer. What a killed one left is written over.
        let temporary = file.with_file_name(format!(".{name}.new"));
        let write = || {
            let mut f = File::create(&temporary)?;
            f.write_all(self.text().as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&temporary, file)
        };
        write().map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The text of the file. It is the same for the same content.
    pub fn text(&self) -> String {
        let block = |name: &str, entries: Vec<String>| format!("  \"{name}\": {{\n    {}\n  }}", entries.join(",\n    "));
        let texts = |m: &BTreeMap<String, String>| m.iter().map(|(n, v)| entry(n, v)).collect::<Vec<_>>();
        let package = |(vid, p): (&String, &Locked)| {
            let more = [("id", &p.id), ("canonical", &p.canonical), ("url", &p.url)];
            let more = more.iter().filter_map(|(n, v)| Some(entry(n, v.as_ref()?)));
            let all: Vec<String> = std::iter::once(entry("sha256", &p.digest)).chain(more).chain(p.fetched.then(|| "\"fetched\": true".into())).collect();
            format!("\"{}\": {{\n      {}\n    }}", escape(vid), all.join(",\n      "))
        };
        let mut blocks = vec![format!("  {}", entry("format", FORMAT))];
        blocks.extend((!self.names.is_empty()).then(|| block("names", texts(&self.names))));
        blocks.push(block("packages", self.packages.iter().map(package).collect()));
        blocks.extend((!self.urls.is_empty()).then(|| block("urls", texts(&self.urls))));
        format!("{{\n{}\n}}\n", blocks.join(",\n"))
    }

    /// Adds a package, by `id#version`.
    pub fn add(&mut self, vid: &str, package: Locked) {
        self.packages.insert(vid.into(), package);
    }

    /// What a name stands for: the package's `id#version`, and how to find it.
    pub fn get(&self, name: &str) -> Option<(&str, &Locked)> {
        let vid = self.names.get(name).map_or(name, String::as_str);
        self.packages.get_key_value(vid).map(|(vid, p)| (vid.as_str(), p))
    }

    pub fn packages(&self) -> impl Iterator<Item = (&str, &Locked)> {
        self.packages.iter().map(|(vid, p)| (vid.as_str(), p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_read_as_it_was_written() {
        let locked = |c: char| Locked { digest: c.to_string().repeat(64), canonical: Some("http://a.org/\"x".into()), ..Locked::default() };
        let mut lock = Lock::default();
        lock.packages.insert("a.b#1.2.0".into(), Locked { fetched: true, ..locked('a') });
        assert_eq!(Lock::read(&lock.text()).unwrap(), lock);
        lock.packages.insert("a.c#current".into(), Locked { id: Some("A.c".into()), url: Some("https://x".into()), ..locked('b') });
        lock.names.insert("a.b#1.x.x".into(), "a.b#1.2.0".into());
        lock.urls.insert("a.d".into(), "http://a.org/d".into());
        let again = Lock::read(&lock.text()).unwrap();
        assert_eq!(again, lock);
        assert_eq!(again.get("a.b#1.x.x").unwrap().0, "a.b#1.2.0");
        assert_eq!(again.get("a.c#current").unwrap().1.digest, "b".repeat(64));
        assert!(again.get("a.b").is_none() && again.get("a.b#1.2.x").is_none());
    }

    #[test]
    fn keeps_what_others_wrote() {
        let lock = |entries: &[(&str, &str, char)]| {
            let mut lock = Lock::default();
            for (name, vid, digest) in entries {
                lock.packages.insert(vid.to_string(), Locked { digest: digest.to_string().repeat(64), ..Locked::default() });
                lock.names.insert(name.to_string(), vid.to_string());
            }
            lock
        };
        let file = std::env::temp_dir().join(format!("fhir-validator-lock-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let first = lock(&[("a", "a#1.0.0", 'a'), ("b", "b#1.0.0", 'b')]);
        first.save(&file, &Lock::default()).unwrap();
        // Two that began with the same file: one adds something, the other also finds a later version.
        lock(&[("c", "c#1.0.0", 'c')]).save(&file, &first).unwrap();
        lock(&[("a", "a#1.1.0", 'f'), ("d", "d#1.0.0", 'd')]).save(&file, &first).unwrap();
        let all = Lock::read_file(&file).unwrap();
        assert_eq!(all.names.keys().collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        assert_eq!((all.names["a"].as_str(), all.packages.len()), ("a#1.1.0", 5));
        // One that contradicts it changes nothing.
        let e = lock(&[("c", "c#2.0.0", 'e')]).save(&file, &first).unwrap_err();
        assert!(e.contains("another process changed it") && e.contains("c#2.0.0"), "{e}");
        assert_eq!(Lock::read_file(&file).unwrap(), all);
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn refuses_what_it_cannot_rely_on() {
        let lock = |more: &str| Lock::read(&format!("{{\"format\":\"{FORMAT}\"{more}}}"));
        assert!(lock(r#","packages":{}"#).is_ok());
        assert!(lock("").is_err());
        assert!(lock(r#","packages":{"a.b#1.0.0":{"sha256":"../../x"}}"#).is_err());
        assert!(lock(r#","packages":{},"names":{"a.b":"a.b#1.0.0"}"#).unwrap_err().contains("a.b#1.0.0"));
        assert!(Lock::read(r#"{"format":"fhir-validator-lock/2","packages":{}}"#).is_err());
    }
}
