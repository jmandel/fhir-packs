//! Packages kept by the digest of their content.
//!
//! A store is a folder that the application names. Each package is one file, `sha256/DIGEST.tgz`, whose name
//! says what its content has to be. Nothing in it says what a package is called: that is what a
//! [`Lock`](super::Lock) is for.
//!
//! Any number of processes can use and fill a store at the same time, without locks:
//!
//! - Files with the same name have the same content, so it does not matter who writes first or last.
//! - A file is written under a name of its own and then renamed, so that nobody sees half of one.
//! - Whoever reads a file compares it with its name, and uses the bytes that were compared. A file that was
//!   damaged later is therefore never used. Adding the package again repairs it.
//!
//! Beside a large package there is a second file, `prepared/DIGEST`, from which it is opened faster and with less
//! memory; see the module `prepared`. It is made when the package is first used, if the store can be written to, and can be
//! deleted at any time.
//!
//! A process that is killed can leave a file that begins with a dot. Nobody reads those; they can be deleted.
//!
//! Own texts: Java has no store, no lock and no prepared packages, and does not check what it unpacks.

use super::prepared::{self, Found};
use super::archive::Sizes;
use super::{Package, Reader};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct Store {
    folder: PathBuf,
    pub(super) say: Say,
}

/// A package in a store.
#[derive(Debug, Clone)]
pub struct Stored {
    pub digest: String,
    /// In bytes, with its prepared form.
    pub size: u64,
    /// When it was last used, as far as that was noted.
    pub used: std::time::SystemTime,
}

/// Tells the application what went wrong without an effect on results, and each thing once.
#[derive(Debug, Clone, Default)]
pub(super) struct Say {
    to: Option<fn(&str)>,
    /// Whether only the first is of interest, whatever it is.
    is_single: bool,
    pub said: Arc<Mutex<HashSet<String>>>,
}

impl Say {
    pub fn first(to: fn(&str)) -> Say {
        Say { to: Some(to), is_single: true, ..Say::default() }
    }

    pub fn once(&self, text: &str) {
        let mut said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        if (said.is_empty() || !self.is_single) && said.insert(text.into()) {
            if let Some(to) = self.to {
                to(text);
            }
        }
    }
}

/// The SHA-256 of some content, in hexadecimal digits.
pub fn digest(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Store {
    /// The folder is made when the first package is added.
    pub fn new(folder: impl Into<PathBuf>) -> Store {
        Store { folder: folder.into(), say: Say::default() }
    }

    /// Hands over warnings about files that only make things faster: that one is damaged, or could not be written.
    pub fn warning(self, to: fn(&str)) -> Store {
        Store { say: Say { to: Some(to), ..self.say }, ..self }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn file(&self, digest: &str) -> PathBuf {
        self.folder.join("sha256").join(format!("{digest}.tgz"))
    }

    /// The content with this digest, or `None` if it is not here. A damaged file is an error.
    pub fn get(&self, wanted: &str) -> Result<Option<Vec<u8>>, String> {
        // It becomes part of a path.
        if !is_digest(wanted) {
            return Err(format!("'{wanted}' is not a SHA-256 digest"));
        }
        let file = self.file(wanted);
        let data = match std::fs::read(&file) {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        match digest(&data) {
            found if found == wanted => Ok(Some(data)),
            found => Err(format!("{} is damaged: the digest of its content is {found}", file.display())),
        }
    }

    /// Whether there is a file for this content. It is only compared with its name when it is read.
    pub fn has(&self, digest: &str) -> bool {
        is_digest(digest) && self.file(digest).is_file()
    }

    fn prepared_file(&self, digest: &str) -> PathBuf {
        self.folder.join("prepared").join(digest)
    }

    /// The package with this digest, if it has a prepared form that can be used.
    pub(crate) fn prepared(&self, digest: &str) -> Option<Package> {
        // It stands for a package that is there.
        if !self.has(digest) {
            return None;
        }
        let path = self.prepared_file(digest);
        match prepared::open(&path, digest, self.original(digest), &self.say) {
            Found::Package(package) => Some(*package),
            Found::Nothing => None,
            Found::Damaged(problem) => {
                self.say.once(&format!("{} is damaged: {problem}. The package itself is used", path.display()));
                None
            }
        }
    }

    /// Reads the package with this content and digest. A large one gets its prepared form, if the store can be written to.
    pub(crate) fn unpack(&self, digest: &str, data: &[u8], sizes: Sizes) -> Result<Package, String> {
        let folder = self.folder.join("prepared");
        let read = |reader| Ok(Package::read_archive(data, Reader { sizes, ..reader }));
        let problem = match prepared::make(folder.clone(), digest, false, read, self.original(digest), &self.say) {
            Ok(package) => return package,
            Err(problem) => problem,
        };
        // That is how some stores are meant to be.
        if !matches!(problem.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) {
            self.say.once(&format!("{} cannot be written: {problem}. Packages are unpacked each time", folder.display()));
        }
        Package::from_tgz_within(data, sizes)
    }

    /// About the memory that the package with this digest takes when it is opened, without opening it. Before a large one
    /// has its prepared form, this is as if its texts were kept in memory. Nothing may depend on it: no digest is checked.
    pub fn expected_size(&self, digest: &str) -> Option<usize> {
        if !is_digest(digest) {
            return None;
        }
        prepared::expected_size(&self.prepared_file(digest)).or_else(|| {
            let mut file = std::fs::File::open(self.file(digest)).ok()?;
            file.seek(SeekFrom::End(-4)).ok()?;
            // The size without compression.
            let mut size = [0; 4];
            file.read_exact(&mut size).ok()?;
            Some(Package::size_of(u32::from_le_bytes(size) as usize))
        })
    }

    /// Reads the package itself, into memory.
    fn original(&self, digest: &str) -> prepared::Original {
        let (store, digest) = (self.clone(), digest.to_string());
        Box::new(move || Package::from_tgz(&store.get(&digest)?.ok_or("the package is not in the store any more")?))
    }

    fn derived_file(&self, kind: &str, digest: &str) -> PathBuf {
        self.folder.join(kind).join(format!("{digest}.txt"))
    }

    /// Something that was worked out from the content with this digest, and kept.
    pub fn derived(&self, kind: &str, digest: &str) -> Option<String> {
        std::fs::read_to_string(is_digest(digest).then(|| self.derived_file(kind, digest))?).ok()
    }

    /// Keeps something that was worked out, if the store can be written to. Nothing depends on it.
    pub fn keep_derived(&self, kind: &str, digest: &str, text: &str) {
        let file = self.derived_file(kind, digest);
        let name = format!(".{digest}.{:016x}", RandomState::new().hash_one(std::process::id()));
        let temporary = file.with_file_name(name);
        let write = || {
            std::fs::create_dir_all(self.folder.join(kind))?;
            std::fs::write(&temporary, text)?;
            std::fs::rename(&temporary, &file)
        };
        if write().is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }

    /// All packages, with what belongs to them.
    pub fn files(&self) -> Vec<Stored> {
        let size = |path: &Path| std::fs::metadata(path).map_or(0, |m| m.len());
        let read = |f: std::fs::DirEntry| {
            let digest = f.file_name().to_str()?.strip_suffix(".tgz").filter(|d| is_digest(d))?.to_string();
            let about = f.metadata().ok()?;
            Some(Stored { size: about.len() + size(&self.prepared_file(&digest)), used: about.modified().ok()?, digest })
        };
        std::fs::read_dir(self.folder.join("sha256")).into_iter().flatten().flatten().filter_map(read).collect()
    }

    /// Notes that a package is used, by the time of its file, but not more often than every few minutes.
    pub fn note_used(&self, digest: &str) {
        let note = || {
            let file = self.file(digest);
            let last = std::fs::metadata(&file)?.modified()?;
            if last.elapsed().is_ok_and(|t| t.as_secs() > 300) {
                std::fs::File::options().write(true).open(&file)?.set_modified(std::time::SystemTime::now())?;
            }
            Ok::<_, std::io::Error>(())
        };
        // Otherwise it is only deleted too early, and fetched again.
        let _ = note();
    }

    /// Deletes a package and its prepared form. Whoever has it open goes on with it.
    pub fn delete(&self, digest: &str) {
        if is_digest(digest) {
            let _ = std::fs::remove_file(self.file(digest));
            let _ = std::fs::remove_file(self.prepared_file(digest));
        }
    }

    /// Adds content, and returns its digest.
    pub fn put(&self, data: &[u8]) -> Result<String, String> {
        let digest = digest(data);
        if let Ok(Some(_)) = self.get(&digest) {
            return Ok(digest);
        }
        let file = self.file(&digest);
        let folder = self.folder.join("sha256");
        let temporary = folder.join(format!(".{digest}.{:016x}", RandomState::new().hash_one(std::process::id())));
        let write = || {
            std::fs::create_dir_all(&folder)?;
            let mut f = std::fs::File::create_new(&temporary)?;
            f.write_all(data)?;
            f.sync_all()?;
            std::fs::rename(&temporary, &file)
        };
        match write() {
            Ok(()) => Ok(digest),
            Err(e) => {
                let _ = std::fs::remove_file(&temporary);
                Err(format!("{}: {e}", file.display()))
            }
        }
    }
}
