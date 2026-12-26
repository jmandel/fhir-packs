//! What names stood for, and when: states of a lock that changes while a server runs.
//!
//! An edition begins when all names were asked for, and then only grows. It is one file, `DATE-PROCESS.jsonl`, to which lines are added.
//! The first has the whole lock, and each later one what came to it, so that all states can be had again by the digest of their lock.
//! A line that is not complete, because the program was killed, is as if it was not there.

use super::digest_of;
use crate::json::{self, escape, Node};
use crate::package::Lock;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FORMAT: &str = "fhir-validator-edition/1";

/// The folder with all editions, and the file that this process adds to.
pub struct Editions {
    folder: PathBuf,
    /// The digest of the lock that everything began with.
    seed: String,
    file: Option<PathBuf>,
}

/// The last state of an edition.
#[derive(Debug)]
pub struct Edition {
    pub lock: Lock,
    /// When its names were asked for.
    pub refreshed: SystemTime,
}

/// A time as `2026-12-23T22:38:01Z`.
pub fn utc(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (year, month, day) = crate::validator::civil((seconds / 86400) as i64);
    let rest = seconds % 86400;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

fn from_utc(text: &str) -> Option<SystemTime> {
    let numbers: Vec<i64> = text.strip_suffix('Z')?.split(['-', 'T', ':']).map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let [year, month, day, hours, minutes, seconds] = numbers[..] else { return None };
    // No date is more than 31 days after this guess, which is never too late.
    let guess = (year - 1970) * 365 + (month - 1) * 28;
    let days = (guess..guess + 366).find(|d| crate::validator::civil(*d) == (year, month, day))?;
    let all = days * 86400 + hours * 3600 + minutes * 60 + seconds;
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(all).ok()?))
}

/// A lock in one line. Its texts have no line breaks that are not escaped.
fn in_line(lock: &Lock) -> String {
    lock.text().lines().map(str::trim).collect()
}

/// What is in a lock and not in an earlier one, as a lock of its own.
fn added(before: &Lock, after: &Lock) -> Lock {
    let mut new = after.clone();
    new.names.retain(|n, v| before.names.get(n) != Some(v));
    let named: Vec<String> = new.names.values().cloned().collect();
    new.packages.retain(|vid, p| before.packages.get(vid) != Some(p) || named.contains(vid));
    new.urls.retain(|id, u| before.urls.get(id) != Some(u));
    new
}

/// All states in a file, the first one first, with their digests.
fn read(text: &str) -> Option<(String, Vec<(String, Edition)>)> {
    let mut lines = text.split_inclusive('\n').filter(|l| l.ends_with('\n')).map_while(|l| json::parse(l).ok());
    let state = |n: &Node, before: Option<&Edition>| {
        let date = from_utc(n.str_at("date")?)?;
        let (lock, refreshed) = match (n.get("lock"), before) {
            (Some(l), None) => (Lock::read_node(l).ok()?, date),
            (Some(l), Some(b)) => {
                let (mut lock, new) = (b.lock.clone(), Lock::read_node(l).ok()?);
                lock.names.extend(new.names);
                lock.packages.extend(new.packages);
                lock.urls.extend(new.urls);
                (lock, b.refreshed)
            }
            (None, before) => (before?.lock.clone(), date),
        };
        Some((digest_of(&lock), Edition { lock, refreshed }))
    };
    let first = lines.next().filter(|n| n.str_at("format") == Some(FORMAT))?;
    let seed = first.str_at("seed")?.to_string();
    let mut all = vec![state(&first, None)?];
    for line in lines {
        all.push(state(&line, all.last().map(|(_, e)| e))?);
    }
    Some((seed, all))
}

impl Editions {
    pub fn new(folder: &Path, seed: &Lock) -> Editions {
        Editions { folder: folder.into(), seed: digest_of(seed), file: None }
    }

    /// The files, the latest first.
    fn files(&self) -> Vec<PathBuf> {
        let all = std::fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|f| f.path());
        let mut all: Vec<PathBuf> = all.filter(|f| f.extension().is_some_and(|e| e == "jsonl")).collect();
        all.sort();
        all.reverse();
        all
    }

    /// The last state of all that began with the same lock.
    pub fn last(&self) -> Option<Edition> {
        self.files().iter().find_map(|f| {
            let (seed, mut all) = read(&std::fs::read_to_string(f).ok()?)?;
            all.pop().filter(|_| seed == self.seed).map(|(_, e)| e)
        })
    }

    /// The state with this digest, whatever it began with.
    pub fn find(&self, digest: &str) -> Option<Edition> {
        let wanted = format!("\"sha256\":\"{digest}\"");
        self.files().iter().find_map(|f| {
            let text = std::fs::read_to_string(f).ok().filter(|t| t.contains(&wanted))?;
            read(&text)?.1.into_iter().find(|(d, _)| d == digest).map(|(_, e)| e)
        })
    }

    /// Writes down an edition that begins.
    pub fn begin(&mut self, lock: &Lock, date: SystemTime) -> Result<(), String> {
        let name = utc(date).replace(':', "-");
        self.file = Some(self.folder.join(format!("{name}-{}.jsonl", std::process::id())));
        let head = format!("\"format\":\"{FORMAT}\",\"date\":\"{}\",\"seed\":\"{}\"", utc(date), escape(&self.seed));
        self.write(&format!("{{{head},\"sha256\":\"{}\",\"lock\":{}}}\n", digest_of(lock), in_line(lock)))
    }

    /// Writes down what came to the edition. `refreshed` is when that began, if this process has not written to it yet.
    pub fn add(&mut self, before: &Lock, after: &Lock, refreshed: SystemTime) -> Result<(), String> {
        if self.file.is_none() {
            self.begin(before, refreshed)?;
        }
        let new = in_line(&added(before, after));
        self.write(&format!("{{\"date\":\"{}\",\"sha256\":\"{}\",\"lock\":{new}}}\n", utc(SystemTime::now()), digest_of(after)))
    }

    /// Writes down that all names were asked for again, and stand for the same.
    pub fn confirm(&mut self, lock: &Lock, date: SystemTime) -> Result<(), String> {
        if self.file.is_none() {
            return self.begin(lock, date);
        }
        self.write(&format!("{{\"date\":\"{}\",\"sha256\":\"{}\"}}\n", utc(date), digest_of(lock)))
    }

    fn write(&self, line: &str) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let write = || {
            std::fs::create_dir_all(&self.folder)?;
            std::fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())
        };
        write().map_err(|e| format!("{}: {e}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Locked;

    #[test]
    fn dates_are_read_as_they_were_written() {
        for (seconds, text) in [(0, "1970-01-01T00:00:00Z"), (951_825_599, "2000-02-29T11:59:59Z"), (1_798_759_081, "2026-12-31T23:18:01Z"), (4_102_444_799, "2099-12-31T23:59:59Z")] {
            let time = UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!((utc(time).as_str(), from_utc(text)), (text, Some(time)));
        }
        assert!(from_utc("2026-02-30T00:00:00Z").is_none() && from_utc("x").is_none());
    }

    #[test]
    fn every_state_can_be_had_again() {
        let folder = std::env::temp_dir().join(format!("fhir-validator-editions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let with = |lock: &Lock, vid: &str, name: Option<&str>| {
            let mut lock = lock.clone();
            lock.add(vid, Locked { digest: digest_of(&lock), fetched: true, ..Locked::default() });
            lock.names.extend(name.map(|n| (n.to_string(), vid.to_string())));
            lock
        };
        let seed = with(&Lock::default(), "core#1.0.0", None);
        let (a, b) = (with(&seed, "a#1.0.0", Some("a")), with(&with(&seed, "a#1.0.0", Some("a")), "b#1.0.0", None));
        let begun = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut editions = Editions::new(&folder, &seed);
        assert!(editions.last().is_none());
        editions.add(&seed, &a, begun).unwrap();
        editions.add(&a, &b, begun).unwrap();
        for lock in [&seed, &a, &b] {
            assert_eq!(&editions.find(&digest_of(lock)).unwrap().lock, lock);
        }
        assert_eq!(editions.last().map(|e| (e.lock, e.refreshed)), Some((b.clone(), begun)));
        let later = begun + Duration::from_secs(86400);
        editions.confirm(&b, later).unwrap();
        assert_eq!(Editions::new(&folder, &seed).last().map(|e| (e.lock, e.refreshed)), Some((b.clone(), later)));
        // What was only half written is as if it was not there.
        let file = editions.file.clone().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, &text[..text.rfind("\"sha256\"").unwrap()]).unwrap();
        assert_eq!(editions.last().map(|e| (e.lock, e.refreshed)), Some((b, begun)));
        // Another lock is another beginning.
        let other = Editions::new(&folder, &a);
        assert!(other.last().is_none() && other.find(&digest_of(&a)).is_some() && other.find(&"0".repeat(64)).is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
