//! The prepared form of a package: a copy of what this program reads from it, in a file from which each text can be read
//! alone. With it, a package is there at once, and its texts take no memory until they are asked for.
//!
//! The texts are those of the package, byte for byte, each compressed by itself. After them comes the index: all that
//! [`Package`] finds out by looking at every text, and what has to be known of each type. Whoever has the file therefore goes on exactly like somebody who
//! has unpacked the package.
//!
//! The file is never the source, and can be deleted at any time:
//!
//! - It is used only if it is from this [`VERSION`] of the code that makes it, for a package with this digest.
//! - The digest of the index is checked when the file is opened, and that of a text each time that it is read. What is
//!   damaged is not used: the package itself takes its place.
//! - That protects from accidents, and not from somebody who writes a file with digests that fit. Whoever can do that
//!   to a store could as well change its lock or the program.
//!
//! Layout: the texts, the index, and an end of fixed length that says where the index is.
//!
//! Own texts: Java has no store, no lock and no prepared packages, and does not check what it unpacks.

use super::store::Say;
use super::{AllTraits, Entry, Invariants, Package, PackageInfo, Stored};
use crate::definitions::{Outline, SdKind, Traits};
use flate2::{write::DeflateEncoder, Compression, Decompress, FlushDecompress, Status};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// A package whose texts are smaller than this gets no such file: it is unpacked in about 5 ms, or less.
pub(super) const LEAST: usize = 1 << 20;
const LEVEL: u32 = 1;
const MAGIC: &[u8; 8] = b"fhirtext";
/// Place, length and digest of the index, and `MAGIC`.
const END: usize = 8 + 8 + 32 + 8;
/// How much more an index takes in memory than in the file.
const INDEX_FACTOR: usize = 3;

/// A digest of all source of the library, which `build.rs` takes, so that no file is used that other code has made.
pub const VERSION: u128 = match u128::from_str_radix(env!("SOURCE_DIGEST"), 16) {
    Ok(digest) => digest,
    Err(_) => panic!("build.rs gives the digest"),
};

type Sum = [u8; 32];

fn sum(data: &[u8]) -> Sum {
    Sha256::digest(data).into()
}

/// Where a text is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    at: u64,
    /// The length in the file, and without compression.
    packed: u32,
    pub plain: u32,
    sum: Sum,
    /// It is a structure that has nothing that its release does not know.
    pub is_known: bool,
}

// ---- making one

/// A text on its way to the file.
pub(super) struct Text {
    pub name: String,
    pub data: Vec<u8>,
    pub is_structure: bool,
}

/// Texts that wait to be written, and their bytes, unless one alone has more. While they are, the next ones are unpacked.
const WAITING: usize = 32;
const BYTES_WAITING: usize = 32 << 20;

/// Where texts wait. It never has much more than that, whatever a package has.
pub(super) struct Sender {
    texts: SyncSender<Text>,
    waiting: Arc<Waiting>,
}

#[derive(Default)]
struct Waiting {
    /// `None` when nobody writes any more.
    bytes: Mutex<Option<usize>>,
    changed: Condvar,
}

impl Waiting {
    fn change(&self, change: impl FnOnce(&mut Option<usize>)) {
        change(&mut self.bytes.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.notify_all();
    }
}

impl Sender {
    /// Waits until there is room for this text. An error means that it cannot be written.
    pub(super) fn send(&self, text: Text) -> Result<(), String> {
        let size = text.data.len();
        let bytes = self.waiting.bytes.lock().unwrap_or_else(|e| e.into_inner());
        let is_full = |b: &mut Option<usize>| b.is_some_and(|b| b > 0 && b + size > BYTES_WAITING);
        let mut bytes = self.waiting.changed.wait_while(bytes, is_full).unwrap_or_else(|e| e.into_inner());
        let is_written = bytes.as_mut().is_some_and(|b| {
            *b += size;
            true
        });
        drop(bytes);
        let failed = || "the file with the texts cannot be written".to_string();
        if is_written { self.texts.send(text).map_err(|_| failed()) } else { Err(failed()) }
    }
}

/// Tells who waits when the writer ends, also by a panic.
struct Writing(Arc<Waiting>);

impl Drop for Writing {
    fn drop(&mut self) {
        self.0.change(|b| *b = None);
    }
}

struct Maker {
    folder: PathBuf,
    digest: String,
    is_private: bool,
    file: Option<(PathBuf, BufWriter<File>)>,
    at: u64,
    places: HashMap<String, Stored>,
    /// The structures that may give their content a name in JSON.
    json_named: HashSet<String>,
    /// One for all texts: its tables are large, and not every C library gives large blocks out as fast as they are asked for.
    encoder: DeflateEncoder<Vec<u8>>,
}

/// Reads a package and, if it is large, puts its texts into a file in this folder. The outer error says why that could not
/// be done, and the inner one what is wrong with the package. `read` gets a reader that it has to use. If `is_private`, only
/// this user can read the file.
pub(super) fn make(
    folder: PathBuf,
    digest: &str,
    is_private: bool,
    read: impl FnOnce(super::Reader) -> std::io::Result<Result<Package, String>>,
    original: Original,
    say: &Say,
) -> std::io::Result<Result<Package, String>> {
    let mut maker = Maker::new(folder, digest, is_private);
    let (sender, texts) = sync_channel(WAITING);
    let waiting = Arc::new(Waiting { bytes: Mutex::new(Some(0)), ..Waiting::default() });
    let sender = Sender { texts: sender, waiting: waiting.clone() };
    crate::budget::check_none();
    let (read, written) = std::thread::scope(|scope| {
        let maker = &mut maker;
        let writer = scope.spawn(move || {
            let writing = Writing(waiting);
            texts.into_iter().try_for_each(|text| {
                let size = text.data.len();
                maker.add(text)?;
                writing.0.change(|b| *b = b.map(|b| b - size));
                Ok::<_, std::io::Error>(())
            })
        });
        // This drops the sender, so that the writer ends.
        let read = read(super::Reader { writer: Some(sender), ..super::Reader::default() });
        (read, writer.join().expect("does not panic"))
    });
    written?;
    match read? {
        Err(problem) => Ok(Err(problem)),
        Ok(package) if maker.file.is_none() => Ok(Ok(package.complete())),
        Ok(package) => maker.finish(package, original, say).map(Ok),
    }
}

impl Maker {
    fn new(folder: PathBuf, digest: &str, is_private: bool) -> Maker {
        let encoder = DeflateEncoder::new(Vec::new(), Compression::new(LEVEL));
        Maker { folder, digest: digest.into(), is_private, file: None, at: 0, places: HashMap::new(), json_named: HashSet::new(), encoder }
    }

    fn add(&mut self, text: Text) -> std::io::Result<()> {
        if text.is_structure && super::mentions_json_name(&text.data) {
            self.json_named.insert(text.name.clone());
        }
        let place = self.write(&text.data)?;
        self.places.insert(text.name, Stored::Kept(place));
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> std::io::Result<Place> {
        if self.file.is_none() {
            std::fs::create_dir_all(&self.folder)?;
            let name = format!(".{}.{:016x}", self.digest, RandomState::new().hash_one(std::process::id()));
            let path = self.folder.join(name);
            let mut options = File::options();
            if self.is_private {
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            }
            let file = options.write(true).create_new(true).open(&path)?;
            self.file = Some((path, BufWriter::with_capacity(1 << 18, file)));
        }
        let too_large = |_| std::io::Error::new(ErrorKind::FileTooLarge, "a file of the package is too large");
        *self.encoder.get_mut() = Vec::with_capacity(data.len() / 4 + 64);
        self.encoder.write_all(data)?;
        let packed = self.encoder.reset(Vec::new())?;
        let place = Place {
            at: self.at,
            packed: u32::try_from(packed.len()).map_err(too_large)?,
            plain: u32::try_from(data.len()).map_err(too_large)?,
            sum: sum(&packed),
            is_known: false,
        };
        self.out(&packed)?;
        Ok(place)
    }

    fn out(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.at += data.len() as u64;
        self.file.as_mut().expect("has been started").1.write_all(data)
    }

    /// Writes the index, and puts the file in its place.
    fn finish(mut self, package: Package, original: Original, say: &Say) -> std::io::Result<Package> {
        let (temporary, file) = self.file.as_mut().expect("has been started");
        file.flush()?;
        let path = self.folder.join(&self.digest);
        let texts = Texts::new(&path, File::open(temporary)?, original, say);
        let files = std::mem::take(&mut self.places);
        let json_named = std::mem::take(&mut self.json_named).into();
        let mut package = Package { files, texts: Some(texts), json_named, ..package }.complete();
        let (outlines, invariants, traits, known) = package.outline_types();
        for file in known {
            if let Some(Stored::Kept(place)) = package.files.get_mut(&file) {
                place.is_known = true;
            }
        }
        package.outlines = outlines;
        package.kept_invariants = Some(self.write(&write_invariants(&invariants))?);
        package.kept_traits = Some(self.write(&write_traits(&traits))?);
        let index = write_index(&package, &self.digest);
        let end = [&self.at.to_le_bytes()[..], &(index.len() as u64).to_le_bytes(), &sum(&index), MAGIC].concat();
        self.out(&index)?;
        self.out(&end)?;
        let (temporary, file) = self.file.as_mut().expect("has been started");
        file.flush()?;
        std::fs::rename(temporary, path)?;
        self.file = None;
        // What was made while reading lies scattered between all that is free again by now. This way the package also is what everybody gets
        // who opens the file later.
        let texts = package.texts.take();
        drop(package);
        let package = read_index(&index, &self.digest).ok_or(ErrorKind::InvalidData)?;
        Ok(Package { texts, ..package })
    }
}

/// Leaves no half of a file.
impl Drop for Maker {
    fn drop(&mut self) {
        if let Some((path, file)) = self.file.take() {
            drop(file.into_parts());
            let _ = std::fs::remove_file(path);
        }
    }
}

// ---- the index

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn number(&mut self, n: usize) {
        self.0.extend((n as u64).to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.0.extend((text.len() as u32).to_le_bytes());
        self.0.extend(text.as_bytes());
    }

    fn optional(&mut self, text: Option<&String>) {
        match text {
            Some(t) => self.text(t),
            None => self.0.extend(u32::MAX.to_le_bytes()),
        }
    }

    fn texts<'t>(&mut self, all: impl ExactSizeIterator<Item = &'t String>) {
        self.number(all.len());
        all.for_each(|t| self.text(t));
    }

    fn entries(&mut self, all: &[Entry]) {
        self.number(all.len());
        for e in all {
            // All fields are named, so that a new one is not forgotten.
            let Entry { file, resource_type, id, url, version, supplements, content, derivation, identifiers } = e;
            self.text(file);
            self.text(resource_type);
            [id, url, version, supplements, content, derivation, identifiers].into_iter().for_each(|t| self.optional(t.as_ref()));
        }
    }

    fn flag(&mut self, flag: bool) {
        self.0.push(flag.into());
    }

    fn place(&mut self, Place { at, packed, plain, sum, is_known }: &Place) {
        self.0.extend(at.to_le_bytes());
        self.0.extend(packed.to_le_bytes());
        self.0.extend(plain.to_le_bytes());
        self.0.extend(sum);
        self.flag(*is_known);
    }

    fn outline(&mut self, outline: Option<&Outline>) {
        self.flag(outline.is_some());
        let Some(outline) = outline else { return };
        let Outline { url, version, name, type_name, has_type, base, kind, constraint, has_derivation, is_specialization, is_abstract, has_null_version } = outline;
        [url, name, type_name].into_iter().for_each(|t| self.text(t));
        [version, base].into_iter().for_each(|t| self.optional(t.as_ref()));
        self.0.push(KINDS.iter().position(|k| k == kind).expect("all are there") as u8);
        [has_type, constraint, has_derivation, is_specialization, is_abstract, has_null_version].into_iter().for_each(|f| self.flag(*f));
    }
}

impl Package {
    /// Prepare an outline before package-local pins are applied. Use the same
    /// codec as the native package cache so all Outline fields are preserved.
    pub fn prepare_outline(&self, file: &str) -> Result<Vec<u8>, String> {
        let sd = crate::definitions::StructureDefinition::read(self.definition(file)?, None);
        let mut writer = Writer::default();
        writer.outline(Some(&sd.outline()));
        Ok(writer.0)
    }

    /// Install only trusted, exact-source matches. A selected slice can have
    /// different pins from the complete package used to prepare the outline.
    pub fn install_outline(&mut self, file: &str, bytes: &[u8]) -> Option<()> {
        let mut reader = Reader(bytes);
        let mut outline = reader.outline()??;
        if !reader.0.is_empty() {
            return None;
        }
        if self.is_pinned && crate::version::is_core_package(&self.info.id) {
            let pins = self.pins.get_or_init(|| super::pin::Pins::new(&self.entries));
            if let Some(base) = &mut Arc::make_mut(&mut outline).base {
                if let Some(version) = pins.version("StructureDefinition", base) {
                    base.push('|');
                    base.push_str(version);
                }
            }
        }
        self.outlines.insert(file.to_owned(), Some(outline));
        Some(())
    }
}

/// The kinds of structure, by their number in the file.
const KINDS: [SdKind; 4] = [SdKind::Primitive, SdKind::Complex, SdKind::Resource, SdKind::Logical];

struct Reader<'d>(&'d [u8]);

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn short(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn number(&mut self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(self.array()?)).ok()
    }

    fn optional(&mut self) -> Option<Option<String>> {
        match self.short()? {
            u32::MAX => Some(None),
            length => Some(Some(std::str::from_utf8(self.take(length as usize)?).ok()?.to_string())),
        }
    }

    fn text(&mut self) -> Option<String> {
        self.optional()?
    }

    fn many<T>(&mut self, read: impl Fn(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        (0..self.number()?).map(|_| read(self)).collect()
    }

    fn entries(&mut self) -> Option<Vec<Entry>> {
        self.many(|r| {
            Some(Entry {
                file: r.text()?,
                resource_type: r.text()?,
                id: r.optional()?,
                url: r.optional()?,
                version: r.optional()?,
                supplements: r.optional()?,
                content: r.optional()?,
                derivation: r.optional()?,
                identifiers: r.optional()?,
            })
        })
    }
}

impl Reader<'_> {
    fn flag(&mut self) -> Option<bool> {
        match self.array()? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }

    fn place(&mut self) -> Option<Place> {
        Some(Place { at: u64::from_le_bytes(self.array()?), packed: self.short()?, plain: self.short()?, sum: self.array()?, is_known: self.flag()? })
    }

    fn outline(&mut self) -> Option<Option<Arc<Outline>>> {
        if !self.flag()? {
            return Some(None);
        }
        Some(Some(Arc::new(Outline {
            url: self.text()?,
            name: self.text()?,
            type_name: self.text()?,
            version: self.optional()?,
            base: self.optional()?,
            kind: *KINDS.get(usize::from(self.array::<1>()?[0]))?,
            has_type: self.flag()?,
            constraint: self.flag()?,
            has_derivation: self.flag()?,
            is_specialization: self.flag()?,
            is_abstract: self.flag()?,
            has_null_version: self.flag()?,
        })))
    }
}

/// Apart from the index, because only those who check definitions need them.
fn write_invariants(all: &Invariants) -> Vec<u8> {
    let mut w = Writer::default();
    w.number(all.len());
    for (file, invariants) in all {
        w.text(file);
        w.number(invariants.len());
        for (key, expression) in invariants {
            w.text(key);
            w.optional(expression.as_ref());
        }
    }
    w.0
}

fn read_invariants(data: &[u8]) -> Option<Invariants> {
    let mut r = Reader(data);
    let all = r.many(|r| Some((r.text()?, r.many(|r| Some((r.text()?, r.optional()?)))?)))?;
    r.0.is_empty().then(|| all.into_iter().collect())
}

/// Apart from the index for the same reason.
fn write_traits(all: &AllTraits) -> Vec<u8> {
    let mut w = Writer::default();
    w.number(all.len());
    for (file, traits) in all {
        w.text(file);
        w.flag(traits.is_some());
        if let Some(Traits { base, type_name, identifiers }) = traits {
            w.optional(base.as_ref());
            w.text(type_name);
            w.texts(identifiers.iter());
        }
    }
    w.0
}

fn read_traits(data: &[u8]) -> Option<HashMap<String, Option<Arc<Traits>>>> {
    let mut r = Reader(data);
    let traits = |r: &mut Reader| {
        if !r.flag()? {
            return Some(None);
        }
        Some(Some(Arc::new(Traits { base: r.optional()?, type_name: r.text()?, identifiers: r.many(Reader::text)? })))
    };
    let all = r.many(|r| Some((r.text()?, traits(r)?)))?;
    r.0.is_empty().then(|| all.into_iter().collect())
}

fn write_index(package: &Package, digest: &str) -> Vec<u8> {
    let mut w = Writer(VERSION.to_le_bytes().to_vec());
    w.text(digest);
    let PackageInfo { id, version, title, date, canonical, web, fhir_version, fhir_versions, dependencies } = &package.info;
    [id, version, fhir_version].into_iter().for_each(|t| w.text(t));
    [title, date, canonical, web].into_iter().for_each(|t| w.optional(t.as_ref()));
    w.texts(fhir_versions.iter());
    w.texts(dependencies.iter());
    w.entries(&package.entries);
    w.entries(&package.others);
    // In the order of the entries, so that the same package gives the same file.
    w.number(package.outlines.len());
    for (file, outline) in package.entries.iter().filter_map(|e| Some((&e.file, package.outlines.get(&e.file)?))) {
        w.text(file);
        w.outline(outline.as_deref());
    }
    // Sorted for the same reason.
    let mut named: Vec<&String> = package.json_named.get().into_iter().flatten().collect();
    named.sort();
    w.texts(named.into_iter());
    let mut files: Vec<(&String, &Stored)> = package.files.iter().collect();
    files.sort_by_key(|f| f.0);
    w.number(files.len());
    for (name, stored) in files {
        let Stored::Kept(place) = stored else { unreachable!("all texts are in the file") };
        w.text(name);
        w.place(place);
    }
    w.place(package.kept_invariants.as_ref().expect("they were written"));
    w.place(package.kept_traits.as_ref().expect("they were written"));
    w.0
}

/// The package, without its texts, if this is the index for it that this code makes.
fn read_index(data: &[u8], digest: &str) -> Option<Package> {
    let mut r = Reader(data);
    if u128::from_le_bytes(r.array()?) != VERSION || r.text()? != digest {
        return None;
    }
    let (id, version, fhir_version) = (r.text()?, r.text()?, r.text()?);
    let (title, date, canonical, web) = (r.optional()?, r.optional()?, r.optional()?, r.optional()?);
    let (fhir_versions, dependencies) = (r.many(Reader::text)?, r.many(Reader::text)?);
    let info = PackageInfo { id, version, title, date, canonical, web, fhir_version, fhir_versions, dependencies };
    let (entries, others) = (r.entries()?, r.entries()?);
    let outlines = r.many(|r| Some((r.text()?, r.outline()?)))?.into_iter().collect();
    let json_named: HashSet<String> = r.many(Reader::text)?.into_iter().collect();
    let files = r.many(|r| Some((r.text()?, Stored::Kept(r.place()?))))?;
    let (kept_invariants, kept_traits) = (Some(r.place()?), Some(r.place()?));
    let files: HashMap<String, Stored> = files.into_iter().collect();
    let size = AtomicUsize::new(data.len() * INDEX_FACTOR);
    r.0.is_empty().then(|| Package { info, entries, others, files, outlines, kept_invariants, kept_traits, json_named: json_named.into(), is_pinned: true, size, ..Package::default() })
}

// ---- using one

#[cfg(unix)]
fn read_at(file: &File, data: &mut [u8], at: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, data, at)
}

#[cfg(windows)]
fn read_at(file: &File, mut data: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !data.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, data, at)? {
            0 => return Err(ErrorKind::UnexpectedEof.into()),
            n => {
                data = &mut data[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn read_at(_file: &File, _into: &mut [u8], _at: u64) -> std::io::Result<()> {
    Err(std::io::Error::new(ErrorKind::Unsupported, "positional file reads are unsupported on this target"))
}

fn read_checked(file: &File, at: u64, length: usize, wanted: &Sum) -> Result<Vec<u8>, String> {
    let mut data = vec![0; length];
    read_at(file, &mut data, at).map_err(|e| e.to_string())?;
    if sum(&data) == *wanted { Ok(data) } else { Err("the digest is another one".into()) }
}

/// Place, length and digest of the index.
fn read_end(file: &File) -> Result<(u64, usize, Sum), String> {
    const CUT: &str = "it is not complete";
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let mut end = [0; END];
    read_at(file, &mut end, size.checked_sub(END as u64).ok_or(CUT)?).map_err(|e| e.to_string())?;
    let mut r = Reader(&end);
    let read = |r: &mut Reader| Some((u64::from_le_bytes(r.array()?), r.number()?, r.array()?));
    let (at, length, sum) = read(&mut r).ok_or(CUT)?;
    // Nothing is read or reserved that the file does not have.
    let is_whole = r.0 == MAGIC && at.checked_add(length as u64).and_then(|n| n.checked_add(END as u64)) == Some(size);
    if is_whole { Ok((at, length, sum)) } else { Err(CUT.into()) }
}

/// Reads the package itself.
pub(super) type Original = Box<dyn Fn() -> Result<Package, String> + Send + Sync>;

/// The texts of a package that is open. A file that is replaced or deleted meanwhile stays as it is for whoever has it
/// open.
pub(super) struct Texts {
    path: PathBuf,
    file: File,
    original: Original,
    say: Say,
    is_removed: OnceLock<()>,
    /// The package itself, if the file turned out to be damaged.
    instead: OnceLock<Result<Package, String>>,
}

impl Texts {
    fn new(path: &Path, file: File, original: Original, say: &Say) -> Arc<Texts> {
        Arc::new(Texts { path: path.into(), file, original, say: say.clone(), is_removed: OnceLock::new(), instead: OnceLock::new() })
    }

    fn read(&self, place: &Place) -> Result<Vec<u8>, String> {
        let packed = read_checked(&self.file, place.at, place.packed as usize, &place.sum)?;
        let mut data = Vec::with_capacity(place.plain as usize);
        match Decompress::new(false).decompress_vec(&packed, &mut data, FlushDecompress::Finish) {
            Ok(Status::StreamEnd) if data.len() == place.plain as usize => Ok(data),
            Ok(_) => Err("it has another length".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn is_damaged(&self, at: &str, problem: &str) {
        self.is_removed.get_or_init(|| {
            self.say.once(&format!("{} is damaged at {at}: {problem}. The package itself is used", self.path.display()));
            // So that whoever needs the package next makes a new one. Later there may be one, which is good.
            let _ = std::fs::remove_file(&self.path);
        });
    }

    /// The invariants of types, or nothing if they are damaged.
    pub fn invariants(&self, place: &Place) -> Option<Invariants> {
        let read = self.read(place).and_then(|data| read_invariants(&data).ok_or("it is not complete".into()));
        read.inspect_err(|problem| self.is_damaged("the invariants of types", problem)).ok()
    }

    /// What structures can be found by, or nothing if that is damaged.
    pub fn traits(&self, place: &Place) -> Option<HashMap<String, Option<Arc<Traits>>>> {
        let read = self.read(place).and_then(|data| read_traits(&data).ok_or("it is not complete".into()));
        read.inspect_err(|problem| self.is_damaged("the list of structures", problem)).ok()
    }

    /// A text of the package.
    ///
    /// # Panics
    ///
    /// If it can be read neither here nor from the package. To go on would mean to say that a definition does not exist.
    pub fn get(&self, name: &str, place: &Place) -> Vec<u8> {
        let problem = match self.read(place) {
            Ok(data) => return data,
            Err(e) => e,
        };
        let instead = self.instead.get_or_init(|| {
            self.is_damaged(name, &problem);
            (self.original)()
        });
        let text = instead.as_ref().map_err(String::clone).and_then(|p| p.data(name).ok_or("it is not there".into()));
        match text {
            Ok(text) => text.into_owned(),
            Err(e) => panic!("{name} can be read neither from {} ({problem}) nor from the package: {e}", self.path.display()),
        }
    }
}

/// What a file is good for.
pub(super) enum Found {
    Nothing,
    Damaged(String),
    Package(Box<Package>),
}

pub(super) fn open(path: &Path, digest: &str, original: Original, say: &Say) -> Found {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Found::Nothing,
        Err(e) => return Found::Damaged(e.to_string()),
    };
    let index = read_end(&file).and_then(|(at, length, sum)| read_checked(&file, at, length, &sum));
    match index {
        Err(e) => Found::Damaged(e),
        Ok(index) => match read_index(&index, digest) {
            // From another version.
            None => Found::Nothing,
            Some(package) => {
                Found::Package(Box::new(Package { texts: Some(Texts::new(path, file, original, say)), ..package }))
            }
        },
    }
}

/// About the memory that the package of this file takes when it is opened. The index is not checked.
pub(super) fn expected_size(path: &Path) -> Option<usize> {
    let (_, length, _) = read_end(&File::open(path).ok()?).ok()?;
    Some(length * INDEX_FACTOR)
}

#[cfg(test)]
#[path = "../../build.rs"]
#[allow(dead_code)]
mod build;

#[cfg(test)]
pub(super) mod tests {
    use super::super::archive::Sizes;
    use super::*;
    use crate::definitions::StructureDefinition;
    use crate::json::Node;
    use crate::package::{digest, Store};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    /// A package with texts of about this size, and all that the index notes.
    pub fn package(size: usize) -> Vec<u8> {
        package_for("4.0.1", size)
    }

    fn package_for(fhir: &str, size: usize) -> Vec<u8> {
        let concepts: Vec<String> = (0..size / 40).map(|i| format!(r#"{{"code":"c{i}","display":"{}"}}"#, i * 7919 % 10007)).collect();
        let concepts = concepts.join(",");
        let files = [
            ("package/package.json", format!(r#"{{"name":"a.b","version":"1.0.0","title":"T","canonical":"http://a.org","fhirVersions":["{fhir}"],"dependencies":{{"x.y":"1.0.0"}}}}"#)),
            ("package/named.json", r#"{"resourceType":"StructureDefinition","id":"n","url":"http://a.org/n","derivation":"specialization","x":"json-name"}"#.into()),
            ("package/Patient-x.json", r#"{"resourceType":"Patient","url":"http://a.org/p"}"#.into()),
            ("package/codes.json", format!(r#"{{"resourceType":"CodeSystem","id":"c","url":"http://a.org/c","version":"2","content":"complete","identifier":[{{"value":"urn:oid:1.2"}}],"concept":[{concepts}]}}"#)),
            ("package/plain.json", r#"{"resourceType":"StructureDefinition","id":"p","url":"http://a.org/pé","version":"1"}"#.into()),
            ("package/type.json", r#"{"resourceType":"StructureDefinition","id":"t","url":"http://a.org/t","name":"T","type":"http://a.org/t","kind":"logical","derivation":"specialization","baseDefinition":"http://a.org/n","snapshot":{"element":[{"path":"t","constraint":[{"key":"t-1","expression":"a"},{"key":"t-2"}]},{"path":"t.x","constraint":[{"key":"t-1","expression":"b"},{"key":"t-3","expression":"c"}]}]}}"#.into()),
            ("package/profile.json", r#"{"resourceType":"StructureDefinition","id":"q","url":"http://a.org/q","name":"Q","identifier":[{"value":"urn:oid:1.9"},{"value":"q"}],"type":"T","kind":"resource","derivation":"constraint","baseDefinition":"http://a.org/t"}"#.into()),
            ("package/other/xver-paths-5.0.json", r#"{"a":["b"]}"#.into()),
            ("package/more.json", r#"{"resourceType":"ValueSet","id":"v","url":"http://a.org/v","supplements":"x","codeSystem":{"system":"http://a.org/inline","version":"3","concept":[{"code":"a"}]}}"#.to_string()),
        ];
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    pub struct Folder(pub PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Folder {
        /// A folder for a store with this package.
        fn new(name: &str, data: &[u8]) -> (Folder, String) {
            let folder = std::env::temp_dir().join(format!("fhir-validator-prepared-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let digest = Store::new(&folder).put(data).unwrap();
            (Folder(folder), digest)
        }

        fn path(&self, digest: &str) -> PathBuf {
            self.0.join("prepared").join(digest)
        }

        fn prepared(&self) -> Vec<String> {
            let all = std::fs::read_dir(self.0.join("prepared")).into_iter().flatten().flatten();
            all.map(|f| f.file_name().to_string_lossy().into_owned()).collect()
        }

        /// What a process does that needs the package. Also gives the number of warnings.
        fn open(&self, digest: &str) -> (Package, Store) {
            let store = Store::new(&self.0);
            let read = || store.unpack(digest, &store.get(digest).unwrap().unwrap(), Sizes::default()).unwrap();
            (store.prepared(digest).unwrap_or_else(read), store)
        }
    }

    fn warnings(store: &Store) -> usize {
        store.say.said.lock().unwrap().len()
    }

    fn check(found: &Package, data: &[u8]) {
        check_all(found, &Package::from_tgz(data).unwrap());
    }

    /// Everything that can be asked of a package.
    pub fn check_all(found: &Package, wanted: &Package) {
        assert_eq!((&found.info, &found.entries, &found.others), (&wanted.info, &wanted.entries, &wanted.others));
        assert_eq!(found.is_pinned, wanted.is_pinned);
        let info = Arc::new(wanted.info.clone());
        for e in wanted.entries.iter().filter(|e| e.resource_type == "StructureDefinition") {
            assert_eq!(found.outline(&e.file, &info), wanted.outline(&e.file, &info), "{}", e.file);
            let traits = wanted.structure(&e.file, Some(&info)).map(|sd| Arc::new(sd.traits()));
            assert_eq!((found.traits(&e.file, &info), wanted.traits(&e.file, &info)), (traits.clone(), traits), "{}", e.file);
        }
        for (file, invariants) in wanted.outline_types().1 {
            assert!(found.invariants(&file).is_none_or(|i| i == invariants) && wanted.invariants(&file).is_none(), "{file}");
        }
        let mut names: Vec<_> = [wanted, found].map(|p| p.files.keys().cloned().collect::<std::collections::BTreeSet<_>>()).into();
        assert_eq!(names.pop(), names.first().cloned());
        for name in wanted.files.keys() {
            assert!(found.data(name) == wanted.data(name), "{name}");
            assert_eq!(found.definition(name), wanted.definition(name), "{name}");
            assert_eq!(found.may_have_json_name(name), wanted.may_have_json_name(name), "{name}");
            assert_eq!(found.may_identify(name, "urn:oid:1.2"), wanted.may_identify(name, "urn:oid:1.2"), "{name}");
        }
        assert!(found.data("none.json").is_none());
    }

    /// However many texts there are, only so many bytes of them are in memory. If they cannot be written, nobody waits.
    #[test]
    fn texts_wait_within_a_limit() {
        let (texts, received) = sync_channel(WAITING);
        let waiting = Arc::new(Waiting { bytes: Mutex::new(Some(0)), ..Waiting::default() });
        let writing = Writing(waiting.clone());
        let sender = Sender { texts, waiting };
        let text = |size: usize| Text { name: String::new(), data: vec![0; size], is_structure: false };
        let most = BYTES_WAITING;
        // One alone may be larger.
        sender.send(text(most + 1)).unwrap();
        std::thread::scope(|scope| {
            let next = scope.spawn(|| [sender.send(text(most / 2)), sender.send(text(most / 2)), sender.send(text(1))]);
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(received.try_iter().map(|t| t.data.len()).collect::<Vec<_>>(), [most + 1]);
            writing.0.change(|b| *b = b.map(|b| b - most - 1));
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(received.try_iter().map(|t| t.data.len()).collect::<Vec<_>>(), [most / 2, most / 2]);
            drop(writing);
            let ended = next.join().unwrap();
            assert!(ended[0].is_ok() && ended[1].is_ok() && ended[2].is_err());
        });
        assert!(sender.send(text(1)).is_err());
    }

    #[test]
    fn gives_what_the_package_has() {
        gives_all("same", &package(2 * LEAST));
    }

    #[test]
    fn has_the_code_systems_inside_value_sets() {
        let data = package_for("1.0.2", 2 * LEAST);
        let wanted = Package::from_tgz(&data).unwrap();
        assert!(wanted.entries.iter().any(|e| e.url.as_deref() == Some("http://a.org/inline")));
        gives_all("inline", &data);
    }

    fn gives_all(name: &str, data: &[u8]) {
        let (folder, digest) = Folder::new(name, data);
        let (first, _) = folder.open(&digest);
        assert!(first.texts.is_some());
        let size = first.size();
        check(&first, data);
        let made = std::fs::read(folder.path(&digest)).unwrap();
        let (second, store) = folder.open(&digest);
        assert_eq!((second.size(), store.expected_size(&digest)), (size, Some(size)));
        check(&second, data);
        let wanted = Package::from_tgz(data).unwrap();
        for e in &wanted.entries {
            assert!(second.definition(&e.file) == wanted.definition(&e.file), "{}", e.file);
        }
        assert_eq!((folder.prepared(), warnings(&store)), (vec![digest.clone()], 0));
        let expression = |key: &str, text: &str| (key.to_string(), Some(text.to_string()));
        let invariants = [expression("t-1", "a"), ("t-2".into(), None), expression("t-3", "c")];
        for found in [&first, &second] {
            assert_eq!(found.invariants("type.json"), Some(&invariants[..]));
            assert!(found.invariants("plain.json").is_none());
            let is_known = |file: &str| matches!(found.files.get(file), Some(Stored::Kept(p)) if p.is_known);
            // One has an element that no release knows, or cannot be converted from DSTU2, and one is not a structure.
            assert_eq!(["type.json", "named.json", "more.json"].map(is_known), [true, false, false]);
        }
        // It can be deleted, also while somebody uses it, and is made again with the same bytes.
        std::fs::remove_file(folder.path(&digest)).unwrap();
        check(&second, data);
        check(&folder.open(&digest).0, data);
        assert!(std::fs::read(folder.path(&digest)).unwrap() == made);
    }

    #[test]
    fn small_packages_get_none() {
        let data = package(LEAST / 2);
        let (folder, digest) = Folder::new("small", &data);
        let (found, store) = folder.open(&digest);
        let (size, expected) = (found.size(), store.expected_size(&digest).unwrap());
        assert!(size <= expected && expected < size * 11 / 10 + 10_000, "{size} {expected}");
        check(&found, &data);
        assert!(folder.prepared().is_empty());
    }

    #[test]
    fn what_is_damaged_is_not_used() {
        let data = package(LEAST * 5 / 4);
        let (folder, digest) = Folder::new("damaged", &data);
        folder.open(&digest);
        let path = folder.path(&digest);
        let wanted = Package::from_tgz(&data).unwrap();
        let good = std::fs::read(&path).unwrap();
        let index = read_end(&File::open(&path).unwrap()).unwrap().0 as usize;
        let positions = (0..index).step_by(index / 15).chain((index..good.len()).step_by(61)).chain(good.len() - END..good.len());
        for at in positions {
            let mut bad = good.clone();
            bad[at] ^= 1 << (at % 8);
            std::fs::write(&path, bad).unwrap();
            let (found, store) = folder.open(&digest);
            check_all(&found, &wanted);
            assert_eq!(warnings(&store), 1, "at {at}");
            // Whoever comes next has a good one.
            check_all(&folder.open(&digest).0, &wanted);
            assert!(std::fs::read(&path).unwrap() == good, "at {at}");
        }
        for length in [0, 1, END - 1, END, index / 2, index, good.len() - END, good.len() - 1] {
            std::fs::write(&path, &good[..length]).unwrap();
            let (found, store) = folder.open(&digest);
            check_all(&found, &wanted);
            assert_eq!(warnings(&store), 1, "{length} bytes");
            assert!(std::fs::read(&path).unwrap() == good, "{length} bytes");
        }
    }

    /// The file with another index.
    fn with_index(good: &[u8], change: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
        let end = &good[good.len() - END..];
        let at = u64::from_le_bytes(end[..8].try_into().unwrap()) as usize;
        let mut index = good[at..good.len() - END].to_vec();
        change(&mut index);
        [&good[..at], &index, &end[..8], &(index.len() as u64).to_le_bytes(), &sum(&index), MAGIC].concat()
    }

    #[test]
    fn that_of_another_version_or_package_is_replaced() {
        let data = package(2 * LEAST);
        let (folder, digest) = Folder::new("version", &data);
        folder.open(&digest);
        let path = folder.path(&digest);
        let good = std::fs::read(&path).unwrap();
        assert!(with_index(&good, |_| {}) == good);
        // The version is first, then the digest of the package after its length.
        for at in [0, 15, 20] {
            std::fs::write(&path, with_index(&good, |index| index[at] = if index[at] == b'0' { b'1' } else { b'0' })).unwrap();
            assert!(Store::new(&folder.0).prepared(&digest).is_none());
            let (found, store) = folder.open(&digest);
            check(&found, &data);
            assert_eq!(warnings(&store), 0);
            assert!(std::fs::read(&path).unwrap() == good);
        }
    }

    #[test]
    fn may_be_replaced_while_it_is_used() {
        let data = package(2 * LEAST);
        let (folder, digest) = Folder::new("replaced", &data);
        folder.open(&digest);
        let path = folder.path(&digest);
        // As a program does that writes files with care.
        let (open, store) = folder.open(&digest);
        std::fs::write(folder.0.join("new"), "something else").unwrap();
        std::fs::rename(folder.0.join("new"), &path).unwrap();
        check(&open, &data);
        assert_eq!(warnings(&store), 0);
        // And as others do.
        folder.open(&digest);
        let (open, store) = folder.open(&digest);
        std::fs::write(&path, "x".repeat(3 * LEAST)).unwrap();
        check(&open, &data);
        assert_eq!(warnings(&store), 1);
        let (open, _) = folder.open(&digest);
        std::fs::write(&path, "").unwrap();
        check(&open, &data);
    }

    #[test]
    fn a_text_that_nobody_has_is_an_error() {
        let data = package(2 * LEAST);
        let (folder, digest) = Folder::new("lost", &data);
        folder.open(&digest);
        let (open, _) = folder.open(&digest);
        std::fs::write(folder.path(&digest), "").unwrap();
        std::fs::remove_file(folder.0.join("sha256").join(format!("{digest}.tgz"))).unwrap();
        for _ in 0..2 {
            let asked = catch_unwind(AssertUnwindSafe(|| open.shared_definition("codes.json")));
            let text = asked.unwrap_err().downcast::<String>().unwrap();
            assert!(text.contains("codes.json") && text.contains("not in the store any more"), "{text}");
        }
        // What the package never had is still nothing.
        assert!(open.shared_definition("none.json").is_none());
        // Without the package its prepared form does not count.
        assert!(Store::new(&folder.0).prepared(&digest).is_none());
    }

    #[test]
    fn works_without_a_place_to_write() {
        let data = package(2 * LEAST);
        let (folder, digest) = Folder::new("full", &data);
        std::fs::write(folder.0.join("prepared"), "not a folder").unwrap();
        let (found, store) = folder.open(&digest);
        check(&found, &data);
        assert!(found.texts.is_none());
        assert_eq!(warnings(&store), 1);
        // If it ends in the middle, nothing is left of it.
        std::fs::remove_file(folder.0.join("prepared")).unwrap();
        let mut maker = Maker::new(folder.0.join("prepared"), &digest, false);
        maker.add(Text { name: "a".into(), data: b"text".into(), is_structure: false }).unwrap();
        assert_eq!(folder.prepared().len(), 1);
        drop(maker);
        assert!(folder.prepared().is_empty());
    }

    #[test]
    fn several_can_make_it_at_once() {
        let data = package(2 * LEAST);
        let (folder, name) = Folder::new("several", &data);
        assert_eq!(name, digest(&data));
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| check(&folder.open(&name).0, &data));
            }
        });
        assert_eq!(folder.prepared(), [name]);
    }

    #[test]
    fn has_the_outlines_of_types() {
        let (folder, digest) = Folder::new("outlines", &package(2 * LEAST));
        for _ in 0..2 {
            let (found, _) = folder.open(&digest);
            let mut files: Vec<&String> = found.outlines.keys().collect();
            files.sort();
            assert_eq!(files, ["named.json", "plain.json", "type.json"]);
            let outline = found.outlines["type.json"].as_ref().unwrap();
            assert_eq!((outline.kind, outline.is_specialization, outline.constraint), (SdKind::Logical, true, false));
            assert_eq!((outline.type_tail(), outline.base.as_deref()), ("t", Some("http://a.org/n")));
            // They were read for this, and not kept.
            assert!(found.structures.lock().unwrap().is_empty());
            // What is read without the versions of the package has other bases.
            assert!(found.without_pins().outlines.is_empty());
        }
    }

    /// Definitions are read when somebody asks. Everybody gets the same ones, whoever was first.
    #[test]
    fn gives_the_same_definitions_in_any_order() {
        let data = package(2 * LEAST);
        let (folder, digest) = Folder::new("order", &data);
        let wanted = Package::from_tgz(&data).unwrap();
        let info = Arc::new(wanted.info.clone());
        let files: Vec<&String> = wanted.entries.iter().map(|e| &e.file).collect();
        for _ in 0..2 {
            let (found, _) = folder.open(&digest);
            let read = |start: usize| {
                let ask = |i: usize| {
                    let file = files[(start + i) % files.len()];
                    // One of them asks for the outline first, and another one last.
                    let before = (start % 2 == 0).then(|| found.outline(file, &info));
                    let (sd, node) = (found.structure(file, Some(&info)), found.shared_definition(file));
                    let outline = before.unwrap_or_else(|| found.outline(file, &info));
                    assert_eq!(outline, wanted.outline(file, &info), "{file}");
                    assert_eq!(node, wanted.shared_definition(file), "{file}");
                    assert_eq!(sd.as_ref().map(|s| &s.source), wanted.structure(file, Some(&info)).as_ref().map(|s| &s.source), "{file}");
                    (file, sd, node)
                };
                let mut all: Vec<_> = (0..files.len()).map(ask).collect();
                all.sort_by_key(|(file, ..)| *file);
                all
            };
            let all: Vec<_> = std::thread::scope(|s| {
                let threads: Vec<_> = (0..files.len()).map(|start| s.spawn(move || read(start))).collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            // Snapshots are kept by the address of the definition.
            let address = |(_, sd, node): &(&String, Option<Arc<StructureDefinition>>, Option<Arc<Node>>)| (sd.as_ref().map(Arc::as_ptr), node.as_ref().map(Arc::as_ptr));
            for other in &all[1..] {
                assert_eq!(all[0].iter().map(address).collect::<Vec<_>>(), other.iter().map(address).collect::<Vec<_>>());
            }
        }
    }

    /// The version is a digest of every file that the library is made of, and no file is used that has another one.
    #[test]
    fn a_change_anywhere_in_the_source_is_another_version() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(build::digest(root), VERSION, "the source has changed since it was built");
        assert_eq!(format!("{:032x}", build::digest_with_programs(root)), env!("PROGRAM_DIGEST"), "the programs have changed since they were built");
        let files = build::files(root);
        let has = |path: &Path| files.iter().any(|(_, p)| p.canonicalize().unwrap() == path.canonicalize().unwrap());
        // Modules are files below `src`. What they include can be anywhere.
        let mut included = 0;
        for (name, path) in files.iter().filter(|(name, _)| name.ends_with(".rs") && name != "build.rs") {
            let text = std::fs::read_to_string(path).unwrap();
            for part in text.split("include").skip(1) {
                let Some(end) = ["!(\"", "_str!(\"", "_bytes!(\""].iter().find_map(|start| part.strip_prefix(start)) else { continue };
                let file = end.split('"').next().unwrap();
                assert!(has(&path.with_file_name(file)), "{name} includes {file}");
                included += 1;
            }
        }
        assert!(included > 10, "{included}");

        let (folder, digest) = Folder::new("source", &package(2 * LEAST));
        let copy = folder.0.join("copy");
        for (name, path) in &files {
            let to = copy.join(name);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(path, to).unwrap();
        }
        assert_eq!(build::digest(&copy), VERSION);
        // Programs do not count, and everything else does: a constant far down, a table, another name, a new file.
        std::fs::create_dir_all(copy.join("src/bin/new")).unwrap();
        std::fs::write(copy.join("src/bin/new/main.rs"), "fn main() {}").unwrap();
        assert_eq!(build::digest(&copy), VERSION);
        let replace = |name: &str, old: &str, new: &str| {
            let text = std::fs::read_to_string(copy.join(name)).unwrap();
            assert!(text.contains(old), "{name}");
            std::fs::write(copy.join(name), text.replacen(old, new, 1)).unwrap();
        };
        let mut versions = vec![VERSION];
        let mut is_new = || {
            let version = build::digest(&copy);
            assert!(!versions.contains(&version));
            versions.push(version);
        };
        replace("src/json.rs", "const MAX_DEPTH: usize = 500;", "const MAX_DEPTH: usize = 501;");
        is_new();
        replace("resources/enumerations.txt", "a", "b");
        is_new();
        std::fs::rename(copy.join("src/utf8.rs"), copy.join("src/utf9.rs")).unwrap();
        is_new();
        std::fs::write(copy.join("src/convert/new.rs"), "").unwrap();
        is_new();

        // A file from any of them is not used, and is made again.
        folder.open(&digest);
        let path = folder.path(&digest);
        let good = std::fs::read(&path).unwrap();
        for version in &versions {
            std::fs::write(&path, with_index(&good, |index| index[..16].copy_from_slice(&version.to_le_bytes()))).unwrap();
            assert_eq!(Store::new(&folder.0).prepared(&digest).is_some(), *version == VERSION);
            folder.open(&digest);
            assert!(std::fs::read(&path).unwrap() == good);
        }
    }
}
