//! `validate packages update`: asks again what the names in a lock stand for, and what is new. A server has another process do this,
//! and goes on with the result.
//!
//! Own texts: Java has no lock and no command that renews it.

use crate::arguments::Arguments;
use crate::console::Thrown;
use crate::engine::{self, Engine, DIRECTORY, EDITIONS};
use crate::options::Options;
use crate::sources::Content;
use crate::work::{self, Source};
use fhir_validator::element::Format;
use fhir_validator::library::directory::Directory;
use fhir_validator::library::editions::utc;
use fhir_validator::library::refresh::{Refresh, Refreshed};
use fhir_validator::library::stock::Stock;
use fhir_validator::library::Always;
use fhir_validator::memory;
use fhir_validator::online::Client;
use fhir_validator::package::{Lock, Store};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// After a refresh that failed, the next one is tried after this time.
const AGAIN: Duration = Duration::from_secs(60 * 60);
/// A refresh that takes longer is ended.
const MOST_TIME: Duration = Duration::from_secs(2 * 60 * 60);
/// So many messages that are different are written down for each example.
const SHOWN: usize = 5;

/// Runs the command.
pub fn run(args: &Arguments) -> Result<(), Thrown> {
    if args.parameters.len() > 1 {
        return Err("'packages update' takes no files. -examples DIR names files to try the new packages with".to_string().into());
    }
    let o = Options::read(args)?;
    if args.has("-memory") {
        memory::limit(o.memory << 20);
        // If the system or its container has no memory left, this process is to end and not the server beside it.
        #[cfg(target_os = "linux")]
        let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    }
    Ok(update(&o)?)
}

fn update(o: &Options) -> Result<(), String> {
    let (Some(file), Some(store)) = (&o.write_lock, &o.store) else {
        return Err("'packages update' needs a -store and -write-lock LOCK, the lock that it renews. With -lock OLD as well, it reads that one".into());
    };
    let there = Lock::before(file)?;
    let old = o.lock.as_deref().map_or(Ok(there.clone()), Lock::read_file)?;
    if old.packages().next().is_none() {
        return Err(format!("{} has no packages", o.lock.as_ref().unwrap_or(file).display()));
    }
    let refresh = Refresh {
        access: engine::network(o, Client::default().with_limit(o.package_size))?,
        store: Store::new(store),
        unpacked: o.unpacked,
        always: Always { load: o.load.clone(), time_zone: o.time_zone, ..Always::default() },
    };
    let Refreshed { lock, directory, mut notes } = refresh.run(&old)?;
    engine::prepare(&lock, store)?;
    let folder = store.join(EDITIONS);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    if let Some(examples) = &o.examples {
        notes.extend(try_examples(o, &folder, examples, &old, &lock)?);
    }
    write(&folder.join(DIRECTORY), &directory.text())?;
    lock.replace(file, &there)?;
    notes.iter().for_each(|n| println!("{n}"));
    println!("{} packages, {} of them new or different", lock.packages().count(), different(&old, &lock));
    Ok(())
}

fn different(old: &Lock, new: &Lock) -> usize {
    new.packages().filter(|(vid, p)| old.get(vid).is_none_or(|(_, o)| o.digest != p.digest)).count()
}

/// Whoever reads the file gets the old or the new one.
fn write(file: &Path, text: &str) -> Result<(), String> {
    let new = file.with_extension(format!("{}.new", std::process::id()));
    std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, file)).map_err(|e| format!("{}: {e}", file.display()))
}

/// Validates files with both locks. What is different is told, and what cannot be validated any more is an error.
fn try_examples(o: &Options, folder: &Path, examples: &Path, old: &Lock, new: &Lock) -> Result<Vec<String>, String> {
    let files = read_examples(examples)?;
    let results = |lock: &Lock| {
        let file = folder.join(format!(".try-{}.lock", std::process::id()));
        write(&file, &lock.text())?;
        let options = Options {
            lock: Some(file.clone()),
            write_lock: None,
            choose_guides: true,
            online: false,
            tx: None,
            tx_template: None,
            ecosystem: None,
            fetching: None,
            // Each has a large stack.
            threads: 1,
            guides: Vec::new(),
            ..o.clone()
        };
        let mut all = Vec::new();
        let done = Engine::of_library(options).and_then(|engine| {
            work::validate_all(&engine, &files, &mut |_, done| {
                all.push(done.result.map(|m| m.iter().map(|m| format!("{:?} {}: {}", m.severity, m.location.as_deref().unwrap_or(""), m.text)).collect::<Vec<_>>()));
                true
            })
        });
        let _ = std::fs::remove_file(&file);
        done.map(|()| all)
    };
    let (before, after) = (results(old)?, results(new)?);
    let mut notes = Vec::new();
    for (file, (before, after)) in files.iter().zip(before.iter().zip(&after)) {
        match (before, after) {
            (Ok(_), Err(e)) => return Err(format!("{} cannot be validated with the new packages: {e}", file.name)),
            (Ok(before), Ok(after)) if before != after => {
                let only = |a: &[String], b: &[String], sign| a.iter().filter(|m| !b.contains(m)).map(|m| format!("  {sign} {m}")).collect::<Vec<_>>();
                let mut all = only(before, after, "-");
                all.extend(only(after, before, "+"));
                let more = all.len().saturating_sub(SHOWN);
                all.truncate(SHOWN);
                notes.push(format!("{} has other messages:", file.name));
                notes.append(&mut all);
                notes.extend((more > 0).then(|| format!("  and {more} more")));
            }
            _ => {}
        }
    }
    Ok(notes)
}

/// The resources in a folder, in the order of their names.
pub fn read_examples(folder: &Path) -> Result<Vec<Source>, String> {
    let failed = |e: std::io::Error| format!("-examples {}: {e}", folder.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder).map_err(failed)?.flatten().map(|f| f.path()).collect();
    files.sort();
    let format = |f: &Path| match f.extension()?.to_str()? {
        "json" => Some(Format::Json),
        "xml" => Some(Format::Xml),
        _ => None,
    };
    let read = |f: &PathBuf| {
        let content = |format| Ok::<_, String>(Content { bytes: std::fs::read(f).map_err(failed)?, format });
        format(f).map(|format| Ok(Source { name: f.display().to_string(), content: Ok(content(format)?) }))
    };
    files.iter().filter_map(read).collect()
}

/// Has the library of a server renewed again and again, each time by another process, which takes its memory with it when it ends.
pub fn follow(stock: Arc<Stock>, o: Options, is_ending: fn() -> bool) {
    let Some(every) = o.server.as_ref().and_then(|s| s.follow) else { return };
    let mut failed: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if is_ending() {
            return;
        }
        // A clock that was set back is no reason to wait longer.
        let is_due = stock.now().refreshed.is_none_or(|t| t.elapsed().unwrap_or_default() >= every);
        if !is_due || failed.is_some_and(|t| t.elapsed() < every.min(AGAIN)) {
            continue;
        }
        failed = match renew(&stock, &o, is_ending) {
            Ok(()) => None,
            Err(e) => {
                eprintln!("The library was not renewed, and stays as it is: {e}");
                stock.failed(Some(SystemTime::now()));
                Some(Instant::now())
            }
        };
    }
}

fn renew(stock: &Stock, o: &Options, is_ending: fn() -> bool) -> Result<(), String> {
    let folder = o.store.as_deref().unwrap_or(Path::new("")).join(EDITIONS);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let date = SystemTime::now();
    let file = |what: &str| folder.join(format!(".{what}-{}.lock", std::process::id()));
    let (old, new) = (file("old"), file("new"));
    let _ = std::fs::remove_file(&new);
    write(&old, &stock.now().library().lock().text())?;
    let done = run_apart(o, &old, &new, is_ending).and_then(|()| {
        let known = folder.join(DIRECTORY);
        let text = std::fs::read_to_string(&known).map_err(|e| format!("{}: {e}", known.display()))?;
        stock.renew(Lock::read_file(&new)?, Directory::read(&text)?, date, &o.version)
    });
    for file in [old, new] {
        let _ = std::fs::remove_file(file);
    }
    done?;
    let state = stock.now();
    eprintln!("The library is of {} now, with the lock sha256:{}", utc(date), state.digest);
    Ok(())
}

/// Has another process make the next lock.
fn run_apart(o: &Options, old: &Path, new: &Path, is_ending: fn() -> bool) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command.args(["packages", "update", "-store"]).arg(o.store.as_deref().unwrap_or(Path::new(""))).arg("-lock").arg(old).arg("-write-lock").arg(new);
    let mebibytes = |n: u64| (n >> 20).to_string();
    command.arg("-package-size").arg(mebibytes(o.package_size)).arg("-unpacked-size").arg(mebibytes(o.unpacked.package));
    command.arg("-package-file-size").arg(mebibytes(o.unpacked.file));
    if let Some(load) = &o.load {
        command.arg("-load").arg(if load.is_empty() { "none".into() } else { load.join(",") });
    }
    if let Some(file) = &o.settings {
        command.arg("-fhir-settings").arg(file);
    }
    if o.unprotected {
        command.args(["-ssrf-protection-enabled", "false"]);
    }
    let memory = o.server.as_ref().map_or(0, |s| s.refresh_memory);
    command.arg("-memory").arg(memory.to_string());
    if let Some(folder) = &o.examples {
        command.arg("-examples").arg(folder);
    }
    let mut child = command.stdin(Stdio::null()).stdout(std::io::stderr()).spawn().map_err(|e| e.to_string())?;
    let begun = Instant::now();
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) if status.code().is_none() => {
                return Err(format!("'packages update' was ended ({status}). The system does that if the memory is used up"));
            }
            Some(status) => return Err(format!("'packages update' ended with {status}, and said why")),
            None if is_ending() || begun.elapsed() > MOST_TIME => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it was ended".into());
            }
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}
