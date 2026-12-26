//! What the commands do, and say, in the order of Java's (`ValidateCommand` and `ValidationEngineCommand`).
//!
//! Own texts: what the command line says besides Java's words.

use crate::arguments::{self, Arguments};
use crate::console::{self, banner, duration, memory, Console, Thrown, ERROR, FHIR};
use crate::engine::{self, Engine, Named};
use crate::jurisdiction;
use crate::options::{self, Options};
use crate::report::{self, Details, Outcome, Style};
use crate::sources::{self, is_url, Reader, Versions};
use crate::table::{self, Command};
use crate::work::{self, Done, Source};
use fhir_validator::compose::{compose, compose_r3, compose_r4, xml};
use fhir_validator::context::Context;
use fhir_validator::convert::{self, Release};
use fhir_validator::element::Format;
use fhir_validator::fhirpath::parser;
use fhir_validator::formats::web::{NoWeb, Web};
use fhir_validator::json::{self, Node};
use fhir_validator::library::{Choice, MAP};
use fhir_validator::message::{Severity, ValidationMessage};
use fhir_validator::online::fetcher::Internet;
use fhir_validator::online::packages::Packages;
use fhir_validator::operation_outcome::without_duplicates;
use fhir_validator::package::{Lock, Package};
use fhir_validator::terminology::parameters::Parameters;
use fhir_validator::validator::ends_java;
use fhir_validator::validator::requests::PathFailure;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Runs a command line. The result is whether the exit status is 0.
pub fn run(args: Vec<String>) -> bool {
    let start = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let (args, renamed) = arguments::modernize(args);
    let refuse = |e: &str| {
        eprintln!("{e}");
        false
    };
    let mut read = arguments::read(&args);
    match &read {
        Ok(a) if a.command == Command::Version => {
            println!("{}", banner());
            println!("Built from source {}", env!("PROGRAM_DIGEST"));
            println!("Profile {}", env!("PROGRAM_PROFILE"));
            return true;
        }
        Ok(a) if a.help || a.command == Command::Help => {
            print!("{}", options::HELP);
            return true;
        }
        Ok(Arguments { command: Command::Missing(name), .. }) => {
            let what = || table::MISSING.iter().find(|(n, _)| n == name).map_or("", |(_, w)| w);
            return refuse(&table::is_later(name).unwrap_or_else(|| format!("The command '{name}' is not available: it {}, which this program does not do", what())));
        }
        Ok(a) if a.command == Command::Server && a.has("-health") => {
            let run = || Options::read(a).and_then(|o| crate::server::run(o, |_| Err("this only asks another server".to_string().into())));
            return run().map_or_else(|e| refuse(&e.to_string()), |()| true);
        }
        _ => {}
    }
    if let Err(e) = read.as_mut().map_or(Ok(()), Options::prepare) {
        return refuse(&e.to_string());
    }
    // Then there is nothing but results on the standard output.
    let quiet = match &read {
        Ok(a) => a.last("-output-style") == Some("json-lines"),
        Err(_) => args.windows(2).any(|a| a[0] == "-output-style" && a[1] == "json-lines"),
    };
    let console = Console { quiet };
    console.say(banner());
    renamed.iter().for_each(|n| console.say(n));
    if let Some(right) = read.as_ref().err().and_then(|e| arguments::right_names(e)) {
        eprintln!("Note: {right}");
    }
    let read = match read {
        Ok(a) => a,
        Err(e) if quiet => return refuse(&e),
        Err(e) => {
            console.say(format!("Unable to parse command line arguments: {e}"));
            console.say("Encountered Illegal Argument");
            console.say(format!("java.lang.IllegalArgumentException: picocli.CommandLine${}: {e}", exception_of(&e)));
            return false;
        }
    };
    let run = Run { console, args: read, start, begun: Instant::now() };
    let folder = std::env::current_dir().map_or(String::new(), |d| d.display().to_string());
    let packages = ["-package-cache", "-store"].into_iter().find_map(|n| run.args.last(n)).unwrap_or("none");
    console.say(format!("  Paths:  Current = {folder}, Package Cache = {packages}"));
    let quoted = args.iter().map(|a| if a.contains(' ') { format!(" \"{a}\"") } else { format!(" {a}") });
    console.say(format!("  Params:{}", quoted.collect::<String>()));
    options::notes(&run.args).iter().for_each(|n| eprintln!("{n}"));
    match run.args.command {
        Command::Server => run.serve().map_or_else(|e| { console.say(e); false }, |()| true),
        Command::Fhirpath => run.fhirpath(),
        Command::Snapshot => run.snapshot(),
        Command::Packages => crate::update::run(&run.args).map_or_else(|e| { console.say(e); false }, |()| true),
        _ => run.validate(),
    }
}

struct Run {
    console: Console,
    args: Arguments,
    /// Since 1970.
    start: Duration,
    begun: Instant,
}

/// Everything that is needed to work on content.
struct Loaded {
    engine: Engine,
    web: Box<dyn Web>,
    took: Duration,
}

/// The times that Java shows at the end.
struct Times {
    loading: Duration,
    validation: Duration,
    count: usize,
}

impl Times {
    fn shown(&self) -> String {
        let validation = match self.count {
            0 => String::new(),
            1 => format!(", validation: {}", duration(self.validation)),
            n => format!(", validation: {} (#{n})", duration(self.validation)),
        };
        format!("Times: Loading: {}{validation}", duration(self.loading))
    }
}

/// How files are watched for changes.
struct Watch {
    /// When one has changed, all are validated again.
    all: bool,
    /// Between two looks at the files.
    delay: Duration,
    /// Before a changed file is read.
    settle: Duration,
}

/// The last result of a file.
struct Record {
    name: String,
    messages: Vec<ValidationMessage>,
    choice: Option<Choice>,
    is_new: bool,
}

/// The files that are new or have another time than when they were seen last.
fn changed(seen: &mut Vec<(String, Option<SystemTime>)>, names: Vec<String>) -> Vec<String> {
    let mut changed = Vec::new();
    for name in names {
        let time = if is_url(&name) { None } else { std::fs::metadata(&name).and_then(|m| m.modified()).ok() };
        match seen.iter_mut().find(|(n, _)| *n == name) {
            // What is on the web is always read again.
            Some((_, t)) if *t == time && !is_url(&name) => continue,
            Some((_, t)) => *t = time,
            None => seen.push((name.clone(), time)),
        }
        changed.push(name);
    }
    changed
}

/// How a command ends that has loaded everything.
enum End {
    Good,
    /// With a problem that was shown.
    Bad,
    /// The same, and at once.
    Stop,
}

const NOT_LOADED: &str = "Unable to load validationEngine.";
const NOT_VALIDATED: &str = "Encountered an exception during validation";

impl Run {
    fn load(&self, infer: bool, sources: &[String]) -> Result<Loaded, Thrown> {
        self.set_up(Options::read(&self.args)?, infer, sources)
    }

    /// Loads what the options say. This is the only way for every command, so that none leaves out a step. `infer` is for those that have
    /// the options about validating.
    fn set_up(&self, mut o: Options, infer: bool, sources: &[String]) -> Result<Loaded, Thrown> {
        let console = self.console;
        if matches!(self.watch(), Ok(Some(_))) {
            // What files have added counts for later rounds too, and only one thread leaves it in the engine.
            o.threads = 1;
        }
        let access = engine::access(&o)?;
        let web = access.clone().filter(|_| o.online);
        let packages = if o.is_library() { None } else { Some(engine::packages(&o, web.clone())?) };
        let reads: Box<dyn Web> = web.map_or_else(|| Box::new(NoWeb) as Box<dyn Web>, |a| Box::new(Internet(a)));
        if o.stated.is_none() {
            match &packages {
                Some(packages) => {
                    console.say("Scanning for versions (no -version parameter):");
                    let version = scan(&o, packages, sources, &*reads, console)?;
                    o.set_version(version)?;
                }
                // Each content decides, and Java's usual version is for that which does not.
                None => {}
            }
        }
        if infer {
            o.read_validation(&self.args)?;
            self.say_check_display();
            let country = o.country.as_deref().unwrap_or("");
            console.say(format!("  Locale: {}/{country}", jurisdiction::country(country)));
            match &o.jurisdiction {
                Some((system, code)) => console.say(format!("  Jurisdiction: {}", jurisdiction::shown(system, code))),
                None => {
                    console.say(format!("  Jurisdiction: None specified (locale = {country})"));
                    console.say("  Note that exceptions and validation failures may happen in the absence of a locale");
                }
            }
        }
        console.say("Loading");
        let definitions = if infer && !o.separate { definitions(sources, o.style) } else { Vec::new() };
        let engine = Engine::new(o, access, packages, definitions, console)?;
        let web = engine.web();
        Ok(Loaded { engine, web, took: self.begun.elapsed() })
    }

    /// Java does so each time that it looks at the options.
    fn say_check_display(&self) {
        if self.args.has("-check-display") {
            let text = "has never had any effect, and is deprecated - it is ignored, and will be removed in a future release";
            self.console.say(format!("The option '-check-display' {text}"));
        }
    }

    fn done(&self, times: &Times) {
        self.console.say(format!("Done. {}. Max Memory = {}", times.shown(), memory()[1]));
    }

    fn serve(&self) -> Result<(), Thrown> {
        crate::server::run(Options::read(&self.args)?, |o| Ok(self.set_up(o, true, &[])?.engine))
    }

    // ---- validate

    fn validate(&self) -> bool {
        let console = self.console;
        let sources = &self.args.parameters;
        match self.check_store() {
            Ok(None) => {}
            Ok(Some(count)) => {
                println!("All {count} packages of the lock are in the store");
                return true;
            }
            Err(e) => {
                eprintln!("{e}");
                return false;
            }
        }
        // As it is before anything is looked for, to notice if another process changes it.
        let before = self.args.last("-write-lock").map(|f| Lock::before(Path::new(f))).transpose();
        let loaded = before.map_err(Thrown::from).and_then(|b| Ok((self.load(true, sources)?, b)));
        let (loaded, before) = match loaded {
            Ok(l) => l,
            Err(e) => {
                console.fail(NOT_LOADED, &e);
                return false;
            }
        };
        let mut times = Times { loading: loaded.took, validation: Duration::ZERO, count: 0 };
        let result = self.validate_sources(&loaded, &mut times);
        let result = result.and_then(|ok| {
            if let (Some(file), Some(before), Some(lock)) = (&loaded.engine.options.write_lock, before, loaded.engine.lock()) {
                lock.save(file, &before)?;
                if let Some(store) = &loaded.engine.options.store {
                    engine::prepare(&lock, store)?;
                }
            }
            Ok(ok)
        });
        let is_good = match result {
            Ok(is_good) => is_good,
            Err(e) => {
                console.fail(NOT_VALIDATED, &e);
                if e.uncaught {
                    return false;
                }
                // The rest is as if nothing had happened.
                false
            }
        };
        self.done(&times);
        loaded.engine.end();
        is_good
    }

    /// Without anything to validate, tells whether everything in a lock is there.
    fn check_store(&self) -> Result<Option<usize>, Thrown> {
        let asked = self.args.parameters.is_empty() && self.args.has("-lock") && !self.args.has("-write-lock");
        if !asked {
            return Ok(None);
        }
        let o = Options::read(&self.args)?;
        let access = engine::access(&o)?.filter(|_| o.online);
        let count = engine::packages(&o, access)?.complete().map_err(|e| engine::explain(&o, e))?;
        if let (Some(lock), Some(store)) = (&o.lock, &o.store) {
            engine::prepare(&Lock::read_file(lock)?, store)?;
        }
        Ok(Some(count))
    }

    /// Whether the exit status is 0.
    fn validate_sources(&self, loaded: &Loaded, times: &mut Times) -> Result<bool, Thrown> {
        let (console, engine) = (self.console, &loaded.engine);
        let o = &engine.options;
        self.say_check_display();
        if let Some(file) = self.args.last("-expansion-parameters") {
            console.say(format!("Load Expansion Parameters: {file}"));
            engine.set_parameters(expansion_parameters(file, &*engine.context_of(None)?).map_err(|e| {
                console.say(&e.text);
                e
            })?);
        }
        let context = || engine.context_of(None);
        let reader = Reader { context: &context, web: &*loaded.web, online: o.online, console };
        for profile in &engine.unknown_profiles {
            self.fetch_profile(engine, &reader, profile)?;
        }
        let watch = self.watch()?;
        console.say(format!("Sources to validate: {}", o.sources.concat()));
        console.say("Validating");
        if !o.profiles.is_empty() {
            console.say(format!("  Profiles: [{}]", o.profiles.join(", ")));
        }
        let mut seen: Vec<(String, Option<SystemTime>)> = Vec::new();
        let mut records: Vec<Record> = Vec::new();
        let mut is_good = true;
        loop {
            let begun = Instant::now();
            let is_first = seen.is_empty();
            let (names, is_bundle) = sources::find(&o.sources, &console, o.style)?;
            let changed = changed(&mut seen, names);
            if !changed.is_empty() || is_first {
                if let Some(w) = watch.as_ref().filter(|_| !is_first) {
                    // Whoever writes a file may not be ready yet.
                    std::thread::sleep(w.settle);
                }
                let every = watch.as_ref().is_some_and(|w| w.all);
                let mut all = Vec::new();
                for (name, _) in seen.iter().filter(|(n, _)| every || changed.contains(n)) {
                    let content = match reader.read(name) {
                        // Java ends here. Our own form has a result for every file.
                        Err(e) if o.style == Style::JsonLines => Err(format!("exception: {}", e.text)),
                        content => Ok(content?),
                    };
                    if let Some(content) = content.as_ref().ok().filter(|_| !is_first && changed.contains(name) && !o.separate) {
                        // As at the beginning, one that is no definition or has a fault only gets its messages.
                        let _ = engine.add_definition(name, &fhir_validator::utf8::decode(&content.bytes));
                    }
                    all.push(Source { name: name.clone(), content });
                }
                // JAVA-BUG(nothing-to-validate): no file at all is a success without a word. Right would be the message
                // that there was nothing to validate.
                if !all.is_empty() {
                    is_good &= self.round(engine, all, is_bundle || seen.len() > 1, &mut records, times, begun)?;
                    if let Some(w) = &watch {
                        console.say(format!("Watching for changes ({}ms cycle)", w.delay.as_millis()));
                    }
                }
            }
            match &watch {
                Some(w) => {
                    // A run that watches files may have no other end than Ctrl-C.
                    if let Some(cache) = engine.cache().filter(|_| is_first) {
                        cache.complete_in_background();
                    }
                    std::thread::sleep(w.delay);
                }
                None => break,
            }
        }
        if let Some(file) = o.advisor_file.as_ref().filter(|_| !records.is_empty()) {
            console.say(format!("Note: Some validation issues might be hidden by the advisor settings in the file {file}"));
        }
        Ok(is_good)
    }

    /// What the options for watching say. `None` if each file is validated once.
    fn watch(&self) -> Result<Option<Watch>, Thrown> {
        let all = match self.args.last("-watch-mode").map(str::to_lowercase).as_deref() {
            None | Some("none" | "n") => return Ok(None),
            Some("all" | "a") => true,
            Some("single" | "s") => false,
            _ => {
                let mode = self.args.last("-watch-mode").unwrap_or_default();
                let e = Thrown::new(console::ARGUMENT, format!("The watch mode ''{mode}'' is not valid"));
                return Err(Thrown { uncaught: true, ..e });
            }
        };
        let time = |name: &str, usual: u64| Duration::from_millis(self.args.last(name).and_then(|v| v.parse().ok()).unwrap_or(usual));
        Ok(Some(Watch { all, delay: time("-watch-scan-delay", 1000), settle: time("-watch-settle-time", 100) }))
    }

    /// Validates files and shows the results. `records` has the results of all files that were validated so far. Returns whether
    /// the exit status is 0.
    fn round(&self, engine: &Engine, all: Vec<Source>, is_bundle: bool, records: &mut Vec<Record>, times: &mut Times, begun: Instant) -> Result<bool, Thrown> {
        let (console, o) = (self.console, &engine.options);
        let done = self.validate_each(engine, &all, times)?;
        console.say(format!("Done. {}. Memory = {}", times.shown(), memory()[0]));
        console.say("");
        let all_validated = done.iter().all(|d| d.result.is_ok());
        records.iter_mut().for_each(|r| r.is_new = false);
        for (source, d) in all.into_iter().zip(done) {
            let messages = match d.result {
                Ok(messages) => Some(messages),
                Err(_) if o.style == Style::JsonLines => None,
                Err(e) => Some(vec![ValidationMessage::new(Severity::Fatal, "exception", (-1, -1), Some(String::new()), reason(&e).to_string())]),
            };
            if let Some(messages) = messages {
                let record = Record { name: source.name, messages, choice: d.chosen, is_new: true };
                match records.iter_mut().find(|r| r.name == record.name) {
                    Some(r) => *r = record,
                    None => records.push(record),
                }
            }
        }
        // They were there when the file was validated, so this only fails if somebody has changed the store since.
        let contexts = |choice: Option<&Choice>| {
            engine.context_of(choice).unwrap_or_else(|e| {
                eprintln!("Warning: {e}");
                sources::empty_context().expect("is always there")
            })
        };
        let outcomes = |only_new: bool| -> Vec<Outcome> {
            let wanted = records.iter().filter(|r| r.is_new || !only_new);
            wanted.map(|r| Outcome { file: &r.name, messages: &r.messages, choice: r.choice.as_ref(), contexts: &contexts }).collect()
        };
        let new = outcomes(true);
        let errors: usize = new.iter().map(|o| report::count_errors(o.messages)).sum();
        let is_good = if o.style == Style::JsonLines {
            // The question was only whether everything could be validated.
            true
        } else {
            self.write(o, &new, is_bundle)?;
            // JAVA-BUG(exit-status-0-with-errors): the errors are not counted where the whole Bundle is written at once,
            // so the status is 0. Right would be 1, as for one file; see `-fail-on-errors`.
            all_validated && (errors == 0 || is_bundle && matches!(o.style, Style::Json | Style::Xml))
        };
        if let Some(file) = &o.html_output {
            let page = report::html(&outcomes(false), &self.date(o).1, begun.elapsed().as_millis());
            std::fs::write(file, page.as_bytes()).map_err(|e| Thrown::new("java.nio.file.NoSuchFileException", unread(file, &e)))?;
            console.say(format!("HTML Summary in {file}"));
        }
        self.say_not_chosen(engine);
        if o.tx_routing {
            console.say("");
            console.say("Terminology Routing Dump ---------------------------------------");
            console.say(if o.tx.is_none() { "(nothing happened)" } else { "(this program does not record it; see -txLog)" });
        }
        Ok(is_good && !(o.fail_on_errors && (errors > 0 || !all_validated)))
    }

    /// Says once which guides of the lock files claim that were not used.
    fn say_not_chosen(&self, engine: &Engine) {
        let all = engine.not_chosen();
        if !all.is_empty() {
            eprintln!("Note: files refer to guides that the lock has and that were not used: {}. To use them, add -choose-guides, or name them with -ig", all.join(", "));
        }
    }

    /// When this began, as Java shows it.
    fn date(&self, o: &Options) -> (String, String) {
        let offset = o.time_zone.offset_at(self.start.as_millis() as i64);
        console::date(Duration::from_millis((self.start.as_millis() as u64).saturating_add_signed(offset)))
    }

    /// Looks for a profile at its address, or reads it from a file.
    fn fetch_profile(&self, engine: &Engine, reader: &Reader, profile: &str) -> Result<(), Thrown> {
        self.console.say(format!("  Fetch Profile from {profile}"));
        let failed = |why: String| {
            let e = Thrown::fhir(format!("Error loading profile {profile}: {why}"));
            Thrown { uncaught: true, ..e }
        };
        if !is_url(profile) && (profile.is_empty() || !Path::new(profile).exists()) {
            let what = if profile.is_empty() { "Profile" } else { "Definitions" };
            return Err(failed(format!("{what} Source '{profile}' could not be processed")));
        }
        let content = Reader { console: Console { quiet: true }, ..*reader }.read(profile).map_err(|e| failed(e.text))?;
        let ending = if content.format == Format::Xml { ".xml" } else { ".json" };
        let text = fhir_validator::utf8::decode(&content.bytes).into_owned();
        engine.add_definition(&format!("{profile}{ending}"), &text).map_err(failed)
    }

    fn validate_each(&self, engine: &Engine, all: &[Source], times: &mut Times) -> Result<Vec<Done>, Thrown> {
        let console = self.console;
        let o = &engine.options;
        let mut lines: Option<Box<dyn Write + Send>> = match (&o.output, o.style) {
            (_, style) if style != Style::JsonLines => None,
            (Some(file), _) => Some(Box::new(create(file)?)),
            (None, _) => Some(Box::new(std::io::stdout())),
        };
        let mut results = Vec::new();
        let mut failure = None;
        // The files that come before `start` are done. `is_named` says whether the one there has been spoken of.
        let mut accept = |start: usize, is_named: bool, i: usize, done: Done| {
            let name = &all[start + i].name;
            if let Some(out) = &mut lines {
                let line = json_line(name, &done, o.show_times);
                if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
                    failure = Some(Thrown::from(e.to_string()));
                    return false;
                }
                times.validation += done.time;
                times.count += 1;
                results.push(done);
                return true;
            }
            if !is_named || i > 0 {
                console.say(format!("  Validate {name}"));
            }
            if let Some(c) = &done.chosen {
                console.say(format!("  .. with {}", described(c)));
            }
            for p in &done.loaded {
                console.say(engine::load_line(&p.vid, p.count, &duration(p.time)));
            }
            times.validation += done.time;
            times.count += 1;
            match &done.result {
                // Java ends the run here, and loses the results of all other files (`first-failure-ends-the-run`).
                Err(e) if all.len() > 1 => {
                    console.say(not_validated(name, reason(e)));
                    results.push(done);
                    true
                }
                Err(e) => {
                    failure = Some(thrown(e, name, &o.version, &console));
                    false
                }
                Ok(messages) => {
                    for file in &o.matchetypes {
                        console.say(format!("  Validate against matchetype {file}"));
                    }
                    if o.show_times {
                        // Java also says what parts of it were spent on.
                        console.say(format!("{name}: Times (ms): overall = {}", done.time.as_millis()));
                    }
                    say_bad_locations(messages, &console);
                    console.say(format!(" {}", duration(done.time)));
                    results.push(done);
                    true
                }
            }
        };
        // Content that needs another guide begins with it, and what comes after has it, too.
        let format = |s: &Source| s.content.as_ref().map_or(Format::Json, |c| c.format);
        let mut start = 0;
        while start < all.len() {
            let needs = !engine.chooses() && format(&all[start]) == Format::HealthCard;
            let end = (start + 1..all.len()).find(|i| format(&all[*i]) == Format::HealthCard).filter(|_| !engine.chooses()).unwrap_or(all.len());
            if needs {
                console.say(format!("  Validate {}", all[start].name));
                if let Err(e) = engine.load_for(Format::HealthCard, console) {
                    let done = Done { chosen: None, result: Err(format!("exception: {e}")), time: Duration::ZERO, loaded: Vec::new() };
                    if !accept(start, true, 0, done) {
                        break;
                    }
                    start += 1;
                    continue;
                }
            }
            let mut goes_on = true;
            work::validate_all(engine, &all[start..end], &mut |i, done| {
                goes_on = accept(start, needs, i, done);
                goes_on
            })?;
            if !goes_on {
                break;
            }
            start = end;
        }
        failure.map_or(Ok(results), Err)
    }

    fn write(&self, o: &Options, outcomes: &[Outcome], is_bundle: bool) -> Result<(), Thrown> {
        if let Some(style) = &o.unknown_style {
            self.console.say(format!("Unknown output style '{style}'"));
        }
        let details = Details { message_ids: o.validation.crumb_trails, crumb_trails: o.validation.crumb_trails };
        let time = self.date(o).0;
        if o.style == Style::CompactSplit {
            let folder = o.output.as_deref().ok_or(Thrown::new("java.lang.NullPointerException", ""))?;
            if !Path::new(folder).is_dir() {
                let path = std::path::absolute(folder).map_or(folder.into(), |p| p.display().to_string());
                let text = format!("The output location {path} must be an existing directory for the output style compact-split");
                return Err(Thrown::new(ERROR, text));
            }
            for outcome in outcomes {
                let (name, text) = report::split(outcome, details, &time);
                let file = Path::new(folder).join(name).display().to_string();
                match text {
                    Some(text) => write_file(&file, text.as_bytes())?,
                    None => drop(std::fs::remove_file(file)),
                }
            }
            return Ok(());
        }
        let mut text = report::render(o.style, outcomes, is_bundle, details, &time);
        match &o.output {
            Some(file) => write_file(file, text.as_bytes()),
            None => {
                // Java loses a last line that has no end, which JSON and XML do not have.
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                let _ = std::io::stdout().lock().write_all(text.as_bytes());
                Ok(())
            }
        }
    }

    // ---- fhirpath and snapshot

    /// Loads, does something and says how it went.
    fn with_engine(&self, problem: &str, sources: &[String], work: impl FnOnce(&Loaded) -> Result<End, Thrown>) -> bool {
        let loaded = match self.load(false, sources) {
            Ok(l) => l,
            Err(e) => {
                self.console.fail(NOT_LOADED, &e);
                return false;
            }
        };
        let result = work(&loaded);
        match &result {
            Ok(End::Stop) => return false,
            Ok(_) => {}
            Err(e) => {
                self.console.fail(problem, e);
                if e.uncaught {
                    return false;
                }
            }
        }
        self.done(&Times { loading: loaded.took, validation: Duration::ZERO, count: 0 });
        loaded.engine.end();
        matches!(result, Ok(End::Good))
    }

    fn fhirpath(&self) -> bool {
        let [expression, source] = &self.args.parameters[..] else { return false };
        self.with_engine("Error evaluating FHIRPath expression.", std::slice::from_ref(source), |loaded| {
            if expression.is_empty() {
                self.tell("No FHIRPath expression provided (-fhirpath parameter)");
                return Ok(End::Bad);
            }
            self.console.say(format!(" ...evaluating {expression}"));
            let content = self.content(loaded, source)?;
            let named = [Named::Content(&content.bytes, content.format), Named::Expression(expression)];
            let validator = loaded.engine.validator_for(content.bytes.len(), &named)?;
            let tree = validator.read_one(&content.bytes, content.format).map_err(unreadable)?;
            match validator.evaluate(&tree, expression) {
                Ok(result) if self.console.quiet => println!("{result}"),
                Ok(result) => self.console.say(result),
                Err(PathFailure::Expression(e)) => return Err(Thrown::new("org.hl7.fhir.services.fhirpath.FHIRLexer$FHIRLexerException", e)),
                Err(PathFailure::Evaluation(e)) => return Err(Thrown::new("org.hl7.fhir.exceptions.PathEngineException", e)),
                Err(PathFailure::Other(e)) => return Err(Thrown::fhir(e)),
                Err(PathFailure::Missing(e)) => return Err(Thrown::from(format!("Not implemented: {e}"))),
            }
            Ok(End::Good)
        })
    }

    fn content(&self, loaded: &Loaded, source: &str) -> Result<sources::Content, Thrown> {
        let context = || loaded.engine.context_of(None);
        let reader = Reader { context: &context, web: &*loaded.web, online: loaded.engine.options.online, console: self.console };
        if !is_url(source) && !Path::new(source).exists() {
            // Java takes it for the name of a package.
            let is_name = !source.ends_with(".zip") && !source.ends_with(".tgz") && fhir_validator::context::check_reference(source).is_ok();
            return Err(Thrown::fhir(match (is_name, source.split_once('#')) {
                (true, None) => format!("Unable to find the last version for package {source}: no local copy, and no network access"),
                (true, Some(_)) => format!("Unable to resolve package id {source}"),
                _ => format!("Unable to find/resolve/read {source}"),
            }));
        }
        reader.read(source)
    }

    fn snapshot(&self) -> bool {
        const PROBLEM: &str = "Error generating snapshot";
        let sources = &self.args.parameters;
        let given = |name: &str| self.args.last(name).filter(|v| !v.is_empty());
        self.with_engine(PROBLEM, sources, |loaded| {
            let problem = match (sources.len(), given("-output"), given("-outputSuffix")) {
                (0, ..) => "snapshot requires at least one source file",
                (_, None, None) => "snapshot requires either -output or -outputSuffix parameter",
                (_, Some(_), Some(_)) => "snapshot requires exactly one of {-output, -outputSuffix}, not both",
                _ => "",
            };
            if !problem.is_empty() {
                self.tell(problem);
                return Ok(End::Stop);
            }
            match (&sources[..], given("-output"), given("-outputSuffix")) {
                ([one], Some(output), _) => {
                    let mut node = self.make_snapshot(loaded, one)?;
                    self.console.say(" ...generated snapshot successfully");
                    self.write_resource(loaded, &mut node, output)?;
                }
                (_, _, None) => {
                    let text = "Snapshot generation for multiple/wildcard sources requires a -outputSuffix parameter to be set";
                    return Err(Thrown::new("java.lang.Exception", text));
                }
                (all, _, Some(suffix)) => {
                    for (i, source) in all.iter().enumerate() {
                        let mut node = self.make_snapshot(loaded, source)?;
                        let output = format!("{source}.{suffix}");
                        self.write_resource(loaded, &mut node, &output)?;
                        self.console.say(format!(" ...generated snapshot [{i}] successfully ({source} to {output})"));
                    }
                }
            }
            self.console.say("Snapshot generation completed successfully");
            Ok(End::Good)
        })
    }

    /// A problem, which has to be seen in any case.
    fn tell(&self, problem: &str) {
        if self.console.quiet { eprintln!("{problem}") } else { self.console.say(problem) }
    }

    fn make_snapshot(&self, loaded: &Loaded, source: &str) -> Result<Node, Thrown> {
        let content = self.content(loaded, source)?;
        let validator = loaded.engine.validator_for(content.bytes.len(), &[Named::Basis(&content.bytes, content.format)])?;
        // Java reads and shows the whole name in small letters.
        let name = source.to_lowercase();
        let is_xml = has_ending(&name, ".xml");
        if !is_xml && !has_ending(&name, ".json") {
            let is_map = [".txt", ".map", ".fml"].iter().any(|e| name.ends_with(e));
            if is_map && Release::of(&loaded.engine.options.version).is_some_and(|r| r >= Release::R4) {
                return Err(Thrown::fhir("Require a StructureDefinition for generating a snapshot"));
            }
            return Err(Thrown::fhir(format!("Unsupported format for {name}")));
        }
        let made = validator.snapshot_of_file(&fhir_validator::utf8::decode(&content.bytes), is_xml).map_err(unreadable)?;
        let made = made.map_err(|e| Thrown::new(e.class(), e.text()))?;
        made.ok_or_else(|| Thrown::new("org.hl7.fhir.exceptions.DefinitionException", "No base profile provided"))
    }

    /// Writes a resource in the form of the version of FHIR.
    fn write_resource(&self, loaded: &Loaded, node: &mut Node, output: &str) -> Result<(), Thrown> {
        let (version, shown) = (&loaded.engine.options.version, &loaded.engine.options.shown_version);
        match Release::of(version) {
            Some(Release::R4) => convert::to_r4(node),
            Some(Release::R3) => {
                convert::moments_in(node, loaded.engine.options.time_zone);
                convert::to_r3(node).map_err(Thrown::fhir)?;
            }
            // JAVA-BUG(snapshot-in-the-form-of-r6): right would be to convert to R5.
            Some(Release::R5 | Release::R6) => {}
            Some(Release::R4B) => {
                write_file(output, b"")?;
                return Err(Thrown::fhir(format!("Encountered unsupported configured version {shown} loading {output}")));
            }
            _ => return Err(Thrown::fhir(format!("Snapshots for FHIR {shown} cannot be written: this program does not convert them back"))),
        }
        let text = if has_ending(output, ".xml") {
            xml::compose(node, true)
        } else if has_ending(output, ".json") {
            if Release::of(version) == Some(Release::R3) { compose_r3(node) } else if Release::of(version) == Some(Release::R4) { compose_r4(node) } else { compose(node, "") }
        } else {
            // Java has made the file by then.
            write_file(output, b"")?;
            return Err(Thrown::fhir(format!("Unsupported format for {output}")));
        };
        write_file(output, text.as_bytes())
    }
}

/// Which exception of picocli has this text.
fn exception_of(text: &str) -> &'static str {
    let is_one = |all: &[&str]| all.iter().any(|t| text.contains(t));
    match () {
        () if is_one(&["Unknown option", "Unmatched argument", "Unknown subcommand"]) => "UnmatchedArgumentException",
        () if is_one(&["Missing required", "Expected parameter", "requires at least"]) => "MissingParameterException",
        () if is_one(&["should be specified without"]) => "MaxValuesExceededException",
        () if is_one(&["should be specified only once"]) => "OverwrittenOptionException",
        () => "ParameterException",
    }
}

/// The packages that a file was validated with, if they were chosen for it.
fn described(choice: &Choice) -> String {
    let guides = if choice.guides.is_empty() { "no guide".into() } else { choice.guides.join(", ") };
    let missing = if choice.missing.is_empty() { String::new() } else { format!("; not in the lock: {}", choice.missing.join(", ")) };
    let not_fetched = if choice.not_fetched.is_empty() { String::new() } else { format!("; could not be fetched now: {}", choice.not_fetched.join(", ")) };
    let unusable = if choice.unusable.is_empty() { String::new() } else { format!("; cannot be used here: {}", choice.unusable.join(", ")) };
    let left_out = if choice.left_out.is_empty() { String::new() } else { format!("; too many to use: {}", choice.left_out.join(", ")) };
    format!("FHIR {} and {guides}{missing}{not_fetched}{unusable}{left_out}", choice.fhir)
}

/// The files that will be validated, as definitions for each other. What cannot be read is a problem of its own later.
fn definitions(sources: &[String], style: Style) -> engine::Definitions {
    let Ok((names, _)) = sources::find(sources, &Console { quiet: true }, style) else { return Vec::new() };
    let read = |name: String| {
        if is_url(&name) || Path::new(&name).is_dir() {
            return None;
        }
        let bytes = std::fs::read(&name).ok()?;
        let ending = match bytes.iter().find(|b| !b.is_ascii_whitespace() && !b"\xef\xbb\xbf".contains(b))? {
            b'{' => ".json",
            b'<' => ".xml",
            // Perhaps a map. Whatever else there is cannot be read as one.
            _ => MAP,
        };
        let name = if name.ends_with(ending) { name } else { format!("{name}{ending}") };
        Some((name, fhir_validator::utf8::decode(&bytes).into_owned()))
    };
    names.into_iter().filter_map(read).collect()
}

/// Looks for a version of FHIR in the guides and in what is validated.
fn scan(o: &Options, packages: &Packages, names: &[String], web: &dyn Web, console: Console) -> Result<String, Thrown> {
    let mut versions = Versions::default();
    let reader = Reader { context: &sources::empty_context, web, online: o.online, console };
    for guide in &o.guides {
        scan_guide(guide, o, packages, &reader, &mut versions)?;
    }
    let (found, _) = sources::find(names, &console, o.style)?;
    for name in found {
        match reader.read(&name) {
            // It gets a result of its own later.
            Err(_) if o.style == Style::JsonLines => {}
            content => versions.see_content(&content?.bytes, &name),
        }
    }
    versions.decide(&console)
}

fn scan_guide(guide: &str, o: &Options, packages: &Packages, reader: &Reader, versions: &mut Versions) -> Result<(), Thrown> {
    let mut see = |p: &Package, name: &str| {
        versions.see(&p.info.fhir_version, &format!("Package {name}"));
    };
    let path = Path::new(guide);
    if is_url(guide) {
        let (url, version) = guide.split_once('|').map_or((guide, None), |(u, v)| (u, Some(v)));
        let id = packages.id_of(url).ok_or_else(|| engine::explain(o, format!("Unable to find a package for {url}")))?;
        let id = version.map_or(id.clone(), |v| format!("{id}#{v}"));
        see(&*packages.load(&id).map_err(|e| engine::explain(o, e))?, url);
    } else if path.is_dir() {
        if path.join("package.tgz").exists() {
            see(&Package::read(&path.join("package.tgz"))?, guide);
        } else if let Ok(text) = std::fs::read_to_string(path.join("version.info")) {
            let version = text.lines().find_map(|l| l.trim().strip_prefix("version")?.trim_start().strip_prefix('='));
            versions.see(version.unwrap_or("null").trim(), &format!("version.info in {guide}"));
        } else {
            let all = engine::content_of_folder(reader, path, o.recurse)?;
            if let [(_, only)] = &all[..] {
                versions.see_content(&only.bytes, guide);
            }
        }
    } else if path.is_file() && guide.ends_with(".tgz") {
        see(&Package::read(path)?, guide);
    } else if path.is_file() {
        let content = reader.read(guide).map_err(|_| Thrown::fhir(format!("Unable to find/resolve/read -ig {guide}")))?;
        versions.see_content(&content.bytes, guide);
    } else {
        fhir_validator::context::check_reference(guide).map_err(|_| Thrown::fhir(format!("Unable to find/resolve/read -ig {guide}")))?;
        see(&*packages.load(guide).map_err(|e| engine::explain(o, e))?, guide);
    }
    Ok(())
}

/// The parameters in a file, which Java first reads as XML and then as JSON.
fn expansion_parameters(file: &str, context: &Context) -> Result<Parameters, Thrown> {
    let uncaught = |text: String| Thrown { uncaught: true, ..Thrown::fhir(text) };
    let bytes = std::fs::read(file).map_err(|e| uncaught(format!("Unable to read expansion parameters '{file}': {}", unread(file, &e))))?;
    let text = fhir_validator::utf8::decode(&bytes);
    let read = |node: Result<Node, String>| {
        let node = node?;
        match node.str_at("resourceType") {
            Some("Parameters") => Ok(Parameters::read(&node)),
            other => Err(format!("this is not a Parameters resource, but {}", other.unwrap_or("nothing with a type"))),
        }
    };
    let from_xml = match read(context.read_definition(&format!("{file}.xml"), &text)) {
        Ok(p) => return Ok(p),
        Err(e) => e,
    };
    read(json::parse_object(&text))
        .map_err(|e| uncaught(format!("Unable to load expansion parameters '{file}' as either xml ({from_xml}) or json ({e})")))
}

/// Whether Java takes a file for one of a format. It leaves out templates.
fn has_ending(name: &str, ending: &str) -> bool {
    name.strip_suffix(ending).is_some_and(|n| !n.ends_with("template"))
}

/// The exception for content that cannot be read at all.
fn unreadable(text: String) -> Thrown {
    // The texts of parsers for content end with where it is.
    let has_place = || text.rsplit_once(" at line ").is_some_and(|(_, at)| at.split(" col ").all(|n| n.parse::<u32>().is_ok()));
    let class = match () {
        () if text.starts_with("Error parsing JSON source") => console::IO,
        () if has_place() => "org.hl7.fhir.exceptions.FHIRFormatError",
        () => FHIR,
    };
    Thrown::new(class, text)
}

/// What Java says if a file cannot be opened.
fn system_error(file: &str, e: &std::io::Error) -> String {
    let text = e.to_string();
    format!("{file} ({})", text.split(" (os error").next().unwrap_or(&text))
}

/// As `system_error`, for Java's newer classes, which say only the name of a file that does not exist.
fn unread(file: &str, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound { file.into() } else { system_error(file, e) }
}

fn create(file: &str) -> Result<File, Thrown> {
    if file.is_empty() {
        return Err(Thrown::new("java.lang.RuntimeException", "First entry in file path cannot be null or empty, full path = "));
    }
    File::create(file).map_err(|e| Thrown::new("java.io.FileNotFoundException", system_error(file, &e)))
}

fn write_file(file: &str, content: &[u8]) -> Result<(), Thrown> {
    create(file)?.write_all(content).map_err(|e| Thrown::new(console::IO, e.to_string()))
}

/// The exception that ends the run if its only file cannot be validated.
fn thrown(problem: &str, name: &str, version: &str, console: &Console) -> Thrown {
    let text = reason(problem);
    if ends_java(text, version) {
        return Thrown::new(ERROR, text);
    }
    console.say(not_validated(name, text));
    Thrown::fhir(format!("{FHIR}: {text}"))
}

/// Why a file could not be validated: the text of Java's exception, or what this program cannot do.
fn reason(problem: &str) -> &str {
    problem.strip_prefix("exception: ").unwrap_or(problem)
}

fn not_validated(name: &str, text: &str) -> String {
    format!("Validation Infrastructure fail validating {name}: {text}")
}

/// Java writes a line for messages whose place is not a path.
fn say_bad_locations(messages: &[ValidationMessage], console: &Console) {
    if console.quiet {
        return;
    }
    for m in without_duplicates(messages) {
        let problem = match m.location.as_deref() {
            None | Some("") => Some("Error @1, 1: Path cannot be empty".to_string()),
            Some(l) => parser::parse(l, parser::Options::default()).err().map(|e| e.message),
        };
        if let Some(problem) = problem {
            let place = m.location.as_deref().unwrap_or("null");
            console.say(format!("Internal error in location for message: '{problem}', loc = '{place}', err = '{}'", m.text));
        }
    }
}

/// The result of a file in our own form.
fn json_line(name: &str, done: &Done, with_time: bool) -> String {
    let quote = crate::quote;
    let time = if with_time { format!(",\"ms\":{:.1}", done.time.as_secs_f64() * 1000.0) } else { String::new() };
    let list = |all: &[String]| all.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",");
    let chosen = done.chosen.as_ref().map_or(String::new(), |c| {
        let left_out = if c.left_out.is_empty() { String::new() } else { format!(",\"leftOut\":[{}]", list(&c.left_out)) };
        let not_fetched = if c.not_fetched.is_empty() { String::new() } else { format!(",\"notFetched\":[{}]", list(&c.not_fetched)) };
        let unusable = if c.unusable.is_empty() { String::new() } else { format!(",\"notUsable\":[{}]", list(&c.unusable)) };
        format!(",\"packages\":[{}],\"notFound\":[{}]{not_fetched}{unusable}{left_out}", list(&c.guides), list(&c.missing))
    });
    let file = quote(name);
    match &done.result {
        Err(e) => format!("{{\"file\":{file},\"error\":{}{chosen}{time}}}\n", quote(e)),
        Ok(messages) => {
            let one = |m: &ValidationMessage| {
                let severity = format!("{:?}", m.severity).to_lowercase();
                let path = quote(m.location.as_deref().unwrap_or(""));
                let (line, col, text) = (m.line, m.col, quote(&m.text));
                format!(
                    "{{\"severity\":\"{severity}\",\"code\":\"{}\",\"line\":{line},\"col\":{col},\"path\":{path},\"text\":{text}}}",
                    m.code
                )
            };
            let all: Vec<String> = without_duplicates(messages).into_iter().map(one).collect();
            format!("{{\"file\":{file},\"issues\":[{}]{chosen}{time}}}\n", all.join(","))
        }
    }
}
