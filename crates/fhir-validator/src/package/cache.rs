//! Prepared forms of packages from a plain folder, such as Java's `~/.fhir/packages`, which nobody may write to.
//!
//! A [`Store`](super::Store) keeps them beside its packages. For a folder they are kept elsewhere, in a place that the
//! application names. It never decides which package is used: that was found in the folder before. All that it is asked
//! for is the prepared form of the package with exactly this content, and what it has is checked as in a store.
//!
//! The names are `VERSION/DIGEST`: of the code that made the file, and of the content. For a `.tgz` that is the SHA-256 of
//! the file, and for an unpacked package that of the names and digests of all files that count. All of them are read for
//! it at each start, because their times and sizes do not prove that they are the same as before.
//!
//! Any number of processes can use it at the same time, and it can be deleted at any time. What nobody has used for
//! [`KEPT`] goes away, and so does what has not been used for longest when there is more than [`LARGEST`].
//!
//! Own texts: Java has no store, no lock and no prepared packages, and does not check what it unpacks.

use super::store::{digest, Say};
use super::{prepared, Package, Reader};
use prepared::Found;
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata};
use std::hash::{BuildHasher, RandomState};
use std::io::{Error, ErrorKind, Read, Result as IoResult};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long something is kept that nobody uses.
const KEPT: Duration = Duration::from_secs(30 * DAY.as_secs());
/// How many bytes are kept, but for what was used within a day.
const LARGEST: u64 = 2 << 30;
/// Its time says when it was last looked through.
const CLEANED: &str = "cleaned";
/// For threads that read definitions, as deep as these may be.
const STACK: usize = 64 << 20;
/// Threads that read the files of an unpacked package.
const READERS: usize = 4;

#[derive(Debug, Clone)]
pub struct Cache {
    folder: PathBuf,
    say: Say,
    missing: Arc<Mutex<Missing>>,
}

/// Packages that were read and have no prepared form yet.
#[derive(Debug, Default)]
struct Missing {
    all: Vec<Source>,
    /// By a thread of their own, which may be at work.
    is_made_at_once: bool,
    is_at_work: bool,
}

/// Where a package with this digest was.
#[derive(Debug, Clone, PartialEq)]
struct Source {
    name: String,
    path: PathBuf,
    is_folder: bool,
}

impl Source {
    /// Reads the package again. An error if it is another one by now.
    fn read(&self, reader: Reader) -> IoResult<Result<Package, String>> {
        let changed = || Error::new(ErrorKind::InvalidData, format!("{} has changed", self.path.display()));
        if !self.is_folder {
            let data = fs::read(&self.path)?;
            return if digest(&data) == self.name { Ok(Package::read_archive(&data[..], reader)) } else { Err(changed()) };
        }
        let files = Package::files_in(&self.path)?;
        let sums = Mutex::new(Vec::with_capacity(files.len()));
        let package = Package::read_files(&files, reader, |data| sums.lock().unwrap().push(Sha256::digest(data).into()));
        match package {
            // This is of what was read, and not of what was there a moment before.
            Ok(_) if folder_digest(&files, &sums.into_inner().unwrap()) != self.name => Err(changed()),
            package => Ok(package),
        }
    }

    /// For texts that cannot be read from the prepared form.
    fn original(&self) -> prepared::Original {
        let source = self.clone();
        Box::new(move || source.read(Reader::default()).map_err(|e| e.to_string())?.map(Package::complete))
    }
}

/// The files of an unpacked package that count, in the order in which they are read, with their names in the package.
pub(super) type Files = Vec<(String, PathBuf)>;

impl Cache {
    /// A cache in this folder, which is made if it is not there. An error if it cannot be used: it can be written to by
    /// others, or not at all. `warning` is called once at most, if something goes wrong later.
    pub fn new(folder: &Path, warning: fn(&str)) -> Result<Cache, String> {
        let problem = |e: Error| format!("{}: {e}", folder.display());
        private_folder(folder).and_then(|()| check_owner(folder)).map_err(problem)?;
        let cache = Cache { folder: folder.into(), say: Say::first(warning), missing: Arc::default() };
        cache.clean(SystemTime::now());
        Ok(cache)
    }

    /// Where the files are that this version of the program makes.
    fn current(&self) -> PathBuf {
        self.folder.join(format!("{:032x}", prepared::VERSION))
    }

    /// Reads a package from the content of this file.
    pub(crate) fn read_file(&self, path: &Path, data: &[u8]) -> Result<Package, String> {
        let source = Source { name: digest(data), path: path.into(), is_folder: false };
        self.read(source, || Package::from_tgz(data))
    }

    /// Reads a package that is unpacked in this folder.
    pub(crate) fn read_folder(&self, folder: &Path) -> Result<Package, String> {
        let plain = || Package::read_folder(folder);
        // Whatever is wrong, it is said as it is without a cache.
        let digest = Package::files_in(folder).and_then(|files| Ok(folder_digest(&files, &sums_of(&files)?)));
        let Ok(name) = digest else { return plain() };
        self.read(Source { name, path: folder.into(), is_folder: true }, plain)
    }

    fn read(&self, source: Source, plain: impl Fn() -> Result<Package, String>) -> Result<Package, String> {
        let path = self.current().join(&source.name);
        match prepared::open(&path, &source.name, source.original(), &self.say) {
            Found::Package(package) => {
                note_use(&path);
                return Ok(*package);
            }
            Found::Nothing => {}
            Found::Damaged(problem) => {
                self.say.once(&format!("{} is damaged: {problem}. It is made again", path.display()));
                let _ = fs::remove_file(&path);
            }
        }
        let package = plain()?;
        if package.is_unprepared {
            let mut missing = self.missing.lock().unwrap_or_else(|e| e.into_inner());
            if !missing.all.contains(&source) {
                missing.all.push(source);
            }
            if missing.is_made_at_once && !missing.is_at_work {
                missing.is_at_work = true;
                self.start();
            }
        }
        Ok(package)
    }

    /// Whether packages were read that have no prepared form yet.
    pub fn is_incomplete(&self) -> bool {
        !self.missing.lock().unwrap_or_else(|e| e.into_inner()).all.is_empty()
    }

    /// Makes the prepared forms of the packages that were read and have none. That takes longer than reading them, so it is for
    /// the time when the results are there. It may be ended at any time: a file has its name only once it is complete.
    pub fn complete(&self, threads: usize) {
        std::thread::scope(|scope| {
            for _ in 1..threads {
                // If there cannot be more threads, one does it.
                let _ = std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, || self.make_missing());
            }
            let _ = std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, || self.make_missing());
        });
    }

    /// From now on, one thread makes what is missing while others work, also for packages that are read later.
    pub fn complete_in_background(&self) {
        let mut missing = self.missing.lock().unwrap_or_else(|e| e.into_inner());
        missing.is_made_at_once = true;
        if !missing.all.is_empty() && !missing.is_at_work {
            missing.is_at_work = true;
            self.start();
        }
    }

    fn start(&self) {
        let cache = self.clone();
        // Without a thread they are made by another process.
        let _ = std::thread::Builder::new().stack_size(STACK).spawn(move || cache.make_missing());
    }

    fn make_missing(&self) {
        loop {
            let next = {
                let mut missing = self.missing.lock().unwrap_or_else(|e| e.into_inner());
                let next = missing.all.pop();
                missing.is_at_work &= next.is_some();
                next
            };
            let Some(source) = next else { return };
            let folder = self.current();
            // Another process may have been faster.
            if folder.join(&source.name).exists() {
                continue;
            }
            let make = || {
                private_folder(&folder)?;
                prepared::make(folder.clone(), &source.name, true, |reader| source.read(reader), source.original(), &self.say).map(drop)
            };
            // The results are there already, and nothing here may take them back.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)) {
                // If the package has changed since, whoever reads it next makes the right one.
                Ok(Ok(())) | Err(_) => {}
                Ok(Err(e)) if e.kind() == ErrorKind::InvalidData => {}
                Ok(Err(e)) => self.say.once(&format!("{} cannot be written: {e}. Packages are read each time", self.folder.display())),
            }
        }
    }

    /// Once a day, deletes what is not used.
    fn clean(&self, now: SystemTime) {
        let marker = self.folder.join(CLEANED);
        let age = |m: &Metadata| m.modified().ok().and_then(|t| now.duration_since(t).ok()).unwrap_or_default();
        if fs::metadata(&marker).is_ok_and(|m| age(&m) < DAY) || File::create(&marker).and_then(|f| f.set_modified(now)).is_err() {
            return;
        }
        let list = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten().collect::<Vec<_>>();
        let mut found = Vec::new();
        // The folder may have been one of something else, so only files with names of ours count.
        for version in list(&self.folder).into_iter().filter(|f| is_name(f, 32) && f.file_type().is_ok_and(|t| t.is_dir())) {
            for file in list(&version.path()).into_iter().filter(|f| is_name(f, 64)) {
                let Ok(metadata) = file.metadata() else { continue };
                // What begins with a dot was never finished.
                let kept = if file.file_name().as_encoded_bytes().starts_with(b".") { DAY } else { KEPT };
                match age(&metadata) {
                    unused if unused > kept => drop(fs::remove_file(file.path())),
                    unused => found.push((unused, metadata.len(), file.path())),
                }
            }
            // This works only if it is empty.
            if version.path() != self.current() {
                let _ = fs::remove_dir(version.path());
            }
        }
        found.sort();
        let mut size = 0;
        for (unused, length, path) in found {
            size += length;
            if size > LARGEST && unused > DAY {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Whether this is a digest of so many digits, or something unfinished that begins with a dot and a digest.
fn is_name(file: &fs::DirEntry, digits: usize) -> bool {
    let name = file.file_name();
    let name = name.as_encoded_bytes();
    let (name, is_whole) = name.strip_prefix(b".").map_or((name, true), |n| (n, false));
    let is_digit = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    name.get(..digits).is_some_and(|n| n.iter().all(is_digit)) && (name.len() == digits || !is_whole)
}

/// Marks a file as used today. The system does not note that for files that are read, or not everywhere.
fn note_use(path: &Path) {
    let now = SystemTime::now();
    let is_old = |m: Metadata| m.modified().is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > DAY));
    if fs::metadata(path).is_ok_and(is_old) {
        let _ = File::options().write(true).open(path).and_then(|f| f.set_modified(now));
    }
}

fn private_folder(folder: &Path) -> IoResult<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)
}

/// Whether nobody else can write to this folder, and it can be written to at all.
fn check_owner(folder: &Path) -> IoResult<()> {
    let path = folder.join(format!(".{:016x}", RandomState::new().hash_one(std::process::id())));
    let own = File::create_new(&path)?.metadata();
    fs::remove_file(&path)?;
    let (own, folder) = (own?, fs::metadata(folder)?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if own.uid() != folder.uid() || folder.mode() & 0o022 != 0 {
            return Err(Error::new(ErrorKind::PermissionDenied, "others can write to it"));
        }
    }
    let _ = (own, folder);
    Ok(())
}

/// The digest of a file. For ten thousand small ones it counts how often the system is asked: here to open and to close it, and
/// for its content and its end.
fn sum_of(path: &Path, buffer: &mut [u8]) -> IoResult<[u8; 32]> {
    let (mut file, mut sum) = (File::open(path)?, Sha256::new());
    loop {
        match file.read(buffer) {
            Ok(0) => return Ok(sum.finalize().into()),
            Ok(n) => sum.update(&buffer[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// The digests of files, read by several threads.
fn sums_of(files: &Files) -> IoResult<Vec<[u8; 32]>> {
    /// Each takes so many at a time.
    const SOME: usize = 16;
    let next = AtomicUsize::new(0);
    let read = || -> IoResult<Vec<(usize, [u8; 32])>> {
        let (mut sums, mut buffer) = (Vec::new(), vec![0; 256 << 10]);
        loop {
            let from = next.fetch_add(SOME, Ordering::Relaxed);
            let Some(some) = files.get(from..files.len().min(from + SOME)).filter(|s| !s.is_empty()) else { return Ok(sums) };
            for (i, (_, path)) in some.iter().enumerate() {
                sums.push((from + i, sum_of(path, &mut buffer)?));
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(READERS).min(files.len() / 64 + 1);
    crate::budget::check_none();
    let all = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(read)).collect();
        let mut all = read()?;
        for other in others {
            all.extend(other.join().expect("does not panic")?);
        }
        Ok::<_, Error>(all)
    });
    let mut all = all?;
    all.sort_unstable_by_key(|(i, _)| *i);
    Ok(all.into_iter().map(|(_, sum)| sum).collect())
}

fn folder_digest(files: &Files, sums: &[[u8; 32]]) -> String {
    let mut all = Sha256::new();
    // No archive begins like this, so it cannot be the digest of one.
    all.update(b"unpacked package\n");
    all.update((files.len() as u64).to_le_bytes());
    for ((name, _), sum) in files.iter().zip(sums) {
        all.update((name.len() as u64).to_le_bytes());
        all.update(name);
        all.update(sum);
    }
    all.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::super::prepared::tests::{check_all, package, Folder};
    use super::super::prepared::LEAST;
    use super::*;

    fn silent(text: &str) {
        panic!("{text}");
    }

    fn quiet(_: &str) {}

    /// An empty place, and a package beside it as Java unpacks it.
    fn unpacked(name: &str, data: &[u8]) -> (Folder, PathBuf, PathBuf) {
        let root = Folder(std::env::temp_dir().join(format!("fhir-validator-cache-{name}-{}", std::process::id())));
        let _ = fs::remove_dir_all(&root.0);
        let folder = root.0.join("packages/a.b#1.0.0");
        tar::Archive::new(flate2::read::GzDecoder::new(data)).unpack(&folder).unwrap();
        fs::write(folder.join("package/index.html"), "not read").unwrap();
        let place = root.0.join("cache");
        (root, folder, place)
    }

    /// What a process does.
    fn run(cache: &Cache, folder: &Path) -> Package {
        let package = cache.read_folder(folder).unwrap();
        cache.complete(2);
        assert!(!cache.is_incomplete());
        package
    }

    fn kept(place: &Path) -> Vec<PathBuf> {
        let list = |f: &Path| fs::read_dir(f).into_iter().flatten().flatten().map(|f| f.path()).collect::<Vec<_>>();
        let mut all: Vec<PathBuf> = list(place).iter().filter(|p| p.is_dir()).flat_map(|p| list(p)).collect();
        all.sort();
        all
    }

    /// Names, content and times.
    fn state(folder: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
        let files = Package::files_in(folder).unwrap();
        files.into_iter().map(|(_, p)| (p.clone(), fs::read(&p).unwrap(), fs::metadata(&p).unwrap().modified().unwrap())).collect()
    }

    #[test]
    fn gives_what_the_folder_and_the_file_have() {
        let data = package(2 * LEAST);
        let (root, folder, place) = unpacked("same", &data);
        let (wanted, before) = (Package::read_folder(&folder).unwrap(), state(&folder));
        for round in 0..3 {
            let cache = Cache::new(&place, silent).unwrap();
            let found = run(&cache, &folder);
            assert_eq!(found.texts.is_some(), round > 0);
            check_all(&found, &wanted);
            let file = root.0.join("a.tgz");
            fs::write(&file, &data).unwrap();
            check_all(&cache.read_file(&file, &data).unwrap(), &Package::from_tgz(&data).unwrap());
            cache.complete(round + 1);
            assert_eq!(kept(&place).len(), 2, "{round}");
        }
        assert!(state(&folder) == before);
        // It can be deleted while a package from it is in use.
        let found = run(&Cache::new(&place, silent).unwrap(), &folder);
        fs::remove_dir_all(&place).unwrap();
        check_all(&found, &wanted);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            run(&Cache::new(&place, silent).unwrap(), &folder);
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&place), mode(&kept(&place)[0])), (0o700, 0o600));
        }
    }

    /// Also if neither the size nor the time says so.
    #[test]
    fn any_other_content_is_another_package() {
        let (_root, folder, place) = unpacked("changed", &package(LEAST * 3 / 2));
        let cache = Cache::new(&place, silent).unwrap();
        run(&cache, &folder);
        let file = folder.join("package/plain.json");
        let time = fs::metadata(&file).unwrap().modified().unwrap();
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("\"p\"", "\"q\"")).unwrap();
        File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        let found = run(&cache, &folder);
        check_all(&found, &Package::read_folder(&folder).unwrap());
        assert!(found.entries.iter().any(|e| e.file == "plain.json" && e.id.as_deref() == Some("q")));
        assert_eq!(kept(&place).len(), 2);
        // Another name is, too, and one file less. What is not read does not count.
        fs::rename(&file, folder.join("package/plane.json")).unwrap();
        check_all(&run(&cache, &folder), &Package::read_folder(&folder).unwrap());
        fs::remove_file(folder.join("package/plane.json")).unwrap();
        check_all(&run(&cache, &folder), &Package::read_folder(&folder).unwrap());
        assert_eq!(kept(&place).len(), 4);
        fs::write(folder.join("package/index.html"), "something else").unwrap();
        run(&cache, &folder);
        assert_eq!(kept(&place).len(), 4);
    }

    /// A guide that is being written has the same name and version all the time.
    #[test]
    fn two_packages_with_the_same_name_stay_apart() {
        let (root, first, place) = unpacked("twins", &package(LEAST * 3 / 2));
        let second = root.0.join("others/a.b#1.0.0");
        let copy = |from: &Path, to: &Path| {
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(from, to).unwrap();
        };
        Package::files_in(&first).unwrap().iter().for_each(|(name, path)| copy(path, &second.join(name)));
        let file = second.join("package/plain.json");
        fs::write(&file, fs::read_to_string(&file).unwrap().replace("\"p\"", "\"q\"")).unwrap();
        let wanted = [&first, &second].map(|f| Package::read_folder(f).unwrap());
        assert!(wanted[0].data("plain.json") != wanted[1].data("plain.json"));
        for _ in 0..3 {
            for (folder, wanted) in [&first, &second].into_iter().zip(&wanted) {
                check_all(&run(&Cache::new(&place, silent).unwrap(), folder), wanted);
            }
        }
        assert_eq!(kept(&place).len(), 2);
    }

    #[test]
    fn a_package_that_changes_before_it_is_kept_is_not() {
        let data = package(LEAST * 3 / 2);
        let (root, folder, place) = unpacked("meanwhile", &data);
        let file = root.0.join("a.tgz");
        fs::write(&file, &data).unwrap();
        let cache = Cache::new(&place, silent).unwrap();
        let wanted = Package::read_folder(&folder).unwrap();
        let found = [cache.read_folder(&folder).unwrap(), cache.read_file(&file, &data).unwrap()];
        fs::write(folder.join("package/plain.json"), "{}").unwrap();
        fs::write(&file, package(LEAST * 2)).unwrap();
        cache.complete(1);
        assert!(kept(&place).is_empty());
        check_all(&found[0], &wanted);
        check_all(&found[1], &Package::from_tgz(&data).unwrap());
    }

    #[test]
    fn a_server_makes_them_while_it_works() {
        let (_root, folder, place) = unpacked("server", &package(LEAST * 3 / 2));
        let wait = |count: usize| {
            let start = std::time::Instant::now();
            while kept(&place).iter().filter(|p| !p.file_name().unwrap().as_encoded_bytes().starts_with(b".")).count() < count {
                assert!(start.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let cache = Cache::new(&place, silent).unwrap();
        cache.read_folder(&folder).unwrap();
        assert!(kept(&place).is_empty());
        cache.complete_in_background();
        wait(1);
        // And one that is loaded later.
        fs::write(folder.join("package/plain.json"), "{}").unwrap();
        cache.read_folder(&folder).unwrap();
        wait(2);
    }

    #[test]
    fn what_is_damaged_is_made_again() {
        let (_root, folder, place) = unpacked("damaged", &package(LEAST * 5 / 4));
        let wanted = Package::read_folder(&folder).unwrap();
        run(&Cache::new(&place, silent).unwrap(), &folder);
        let path = kept(&place).remove(0);
        let good = fs::read(&path).unwrap();
        for at in (0..good.len()).step_by(good.len() / 40).chain([good.len() - 1]) {
            let mut bad = good.clone();
            bad[at] ^= 1;
            fs::write(&path, bad).unwrap();
            let cache = Cache::new(&place, quiet).unwrap();
            check_all(&run(&cache, &folder), &wanted);
            assert_eq!(cache.say.said.lock().unwrap().len(), 1, "{at}");
            run(&Cache::new(&place, quiet).unwrap(), &folder);
        }
        assert!(fs::read(&path).unwrap() == good);
        // Damaged, and the folder is not what it was: that is no reason to say something wrong.
        let found = run(&Cache::new(&place, quiet).unwrap(), &folder);
        let mut bad = good.clone();
        bad[..good.len() / 2].fill(0);
        fs::write(&path, bad).unwrap();
        fs::write(folder.join("package/plain.json"), "{}").unwrap();
        let read = || wanted.files.keys().for_each(|name| assert!(found.data(name) == wanted.data(name)));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).is_err());
    }

    #[test]
    fn a_place_that_does_not_work_is_not_needed() {
        let (root, folder, place) = unpacked("closed", &package(2 * LEAST));
        fs::write(&place, "a file").unwrap();
        assert!(Cache::new(&place, silent).is_err());
        assert!(Cache::new(&place.join("below"), silent).is_err());
        fs::remove_file(&place).unwrap();
        // It stops to work later.
        let cache = Cache::new(&place, quiet).unwrap();
        fs::write(cache.current(), "a file").unwrap();
        check_all(&run(&cache, &folder), &Package::read_folder(&folder).unwrap());
        assert_eq!(cache.say.said.lock().unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Others could have put something there.
            let open = root.0.join("open");
            fs::create_dir(&open).unwrap();
            for (mode, works) in [(0o777, false), (0o775, false), (0o755, true), (0o700, true)] {
                fs::set_permissions(&open, fs::Permissions::from_mode(mode)).unwrap();
                assert_eq!(Cache::new(&open, silent).is_ok(), works, "{mode:o}");
            }
        }
    }

    #[test]
    fn what_nobody_uses_goes_away() {
        let (_root, folder, place) = unpacked("old", &package(2 * LEAST));
        let cache = Cache::new(&place, silent).unwrap();
        run(&cache, &folder);
        let used = kept(&place).remove(0);
        let now = SystemTime::now();
        let make = |path: PathBuf, days: u32, size: u64| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let file = File::create(&path).unwrap();
            file.set_len(size).unwrap();
            file.set_modified(now - days * DAY).unwrap();
            path
        };
        let earlier = place.join("0".repeat(32));
        let own = |digit: &str| cache.current().join(digit.repeat(64));
        let started = |digit: &str| cache.current().join(format!(".{}-1", digit.repeat(64)));
        let all = [
            (make(own("1"), 31, 1), false),
            (make(own("2"), 1, 1), true),
            (make(started("3"), 2, 1), false),
            (make(started("4"), 0, 1), true),
            (make(earlier.join("5".repeat(64)), 31, 1), false),
            // This has no blocks on the disk. With it there is too much, so it goes, and what was not used for longer.
            (make(own("6"), 3, LARGEST), false),
            (make(own("7"), 7, 1), false),
            // Files of others.
            (make(cache.current().join("letter"), 99, 1), true),
            (make(place.join("letters").join("8".repeat(64)), 99, 1), true),
            (make(place.join("9".repeat(64)), 99, 1), true),
        ];
        // Not more than once a day.
        cache.clean(now);
        assert!(all.iter().all(|(p, _)| p.exists()));
        File::options().write(true).open(place.join(CLEANED)).unwrap().set_modified(now - 2 * DAY).unwrap();
        cache.clean(now);
        for (path, stays) in &all {
            assert_eq!(path.exists(), *stays, "{}", path.display());
        }
        assert!(used.exists() && !earlier.exists());
        // Use counts, and not when it was made.
        File::options().write(true).open(&used).unwrap().set_modified(now - 29 * DAY).unwrap();
        run(&Cache::new(&place, silent).unwrap(), &folder);
        assert!(fs::metadata(&used).unwrap().modified().unwrap() > now - DAY);
    }
}
