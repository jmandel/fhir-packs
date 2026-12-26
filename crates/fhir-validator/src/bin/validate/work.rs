//! Validates files one after the other, or several at once with the same result. Nothing is printed or written here,
//! except how often files ran again.
//!
//! Own texts: what the command line says besides Java's words.

use crate::ahead::{self, Work};
use crate::engine::{Engine, Named};
use crate::report::Style;
use crate::sources::Content;
use fhir_validator::context::Context;
use fhir_validator::element::Format;
use fhir_validator::library::Choice;
use fhir_validator::message::{Severity, ValidationMessage};
use fhir_validator::online::fetcher::{LearnedUrls, LoadedPackage, Online};
use fhir_validator::online::files::LocalFiles;
use fhir_validator::terminology::{LearnedCodes, Terminology};
use fhir_validator::validator::{EarlyReading, Structure, Validator};
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Validating recurses with the nesting of the content.
pub const STACK: usize = 256 << 20;

/// How many files are worked on ahead, for each thread. A file that takes long holds up the results of those after it, and
/// nothing else is begun once so many are waiting.
const AHEAD: usize = 4;

/// A file that was read already.
pub struct Source {
    pub name: String,
    /// Or why it could not be read, as the result is to say it.
    pub content: Result<Content, String>,
}

/// What validating a file gave.
pub struct Done {
    /// The packages, if they were chosen for this file. Only their names: a result may wait long for those before it, and the
    /// packages themselves could not be dropped in that time.
    pub chosen: Option<Choice>,
    /// The messages that `-level` leaves, or why there are none: `exception: ` and the text of Java's exception, or
    /// what this program cannot do.
    pub result: Result<Vec<ValidationMessage>, String>,
    /// Of the run that counts, if there were several.
    pub time: Duration,
    /// The packages that were loaded because the file refers to them.
    pub loaded: Vec<LoadedPackage>,
}

/// Gets the number of a file and what it gave, and says whether to go on.
pub type Accept<'a> = dyn FnMut(usize, Done) -> bool + Send + 'a;

/// What a file needs from those before it. Java keeps this from file to file: definitions and packages that were found on
/// the way are in the context, which all three share.
struct Memory {
    context: Arc<Context>,
    terminology: Terminology,
    online: Arc<Online>,
}

impl Memory {
    fn new(engine: &Engine) -> Result<Memory, String> {
        let world = engine.plain(&engine.enter(0, Arc::default())?)?.world;
        Ok(Memory { context: world.context.clone(), terminology: engine.terminology(&world, world.context.clone())?, online: engine.online(&world) })
    }
}

/// Calls `accept` for each file, in their order, as soon as its result is certain. The engine keeps the packages and definitions
/// that they brought, for files after them and for the report, as Java has one context for everything.
pub fn validate_all(engine: &Engine, files: &[Source], accept: &mut Accept) -> Result<(), String> {
    // Files whose packages are chosen for each of them have nothing to do with each other.
    let memory = if engine.chooses() { None } else { Some(Memory::new(engine)?) };
    let threads = engine.options.threads.max(1);
    if threads > 1 && !engine.options.is_sequential() {
        let all = Several::new(engine, files, memory);
        let (known, _) = ahead::run(&all, all.begin_with(accept), files.len(), threads, AHEAD * threads, STACK);
        if let Some(context) = known.context.filter(|_| known.grown > 0) {
            engine.keep(&context);
        }
        if engine.options.show_times && engine.options.style == Style::JsonLines {
            all.tell_repeats();
        }
        return Ok(());
    }
    let mut one_by_one = || {
        for (i, file) in files.iter().enumerate() {
            if !accept(i, validate_one(engine, file, memory.as_ref())) {
                break;
            }
        }
    };
    std::thread::scope(|s| {
        let thread = std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, &mut one_by_one).expect("thread");
        thread.join().expect("panics are caught");
    });
    if let Some(m) = memory.filter(|m| m.context.has_grown()) {
        engine.keep(&m.context);
    }
    Ok(())
}

fn validate_one(engine: &Engine, file: &Source, memory: Option<&Memory>) -> Done {
    let start = Instant::now();
    let mut used = None;
    let run = AssertUnwindSafe(|| validate(engine, file, memory, &mut used));
    let result = catch_unwind(run).unwrap_or_else(|_| Err("panic".into()));
    Done { chosen: used, result, time: start.elapsed(), loaded: memory.map_or(Vec::new(), |m| m.online.take_loaded()) }
}

fn validate(engine: &Engine, file: &Source, memory: Option<&Memory>, used: &mut Option<Choice>) -> Result<Vec<ValidationMessage>, String> {
    let o = &engine.options;
    let content = file.content.as_ref()?;
    let place = engine.enter(content.bytes.len(), Arc::default())?;
    let settings = engine.settings();
    let chosen = engine.choose(engine.wanted(&settings, &[Named::Definitions(&o.profiles), Named::Content(&content.bytes, content.format)]), &place).map_err(|e| e.to_string())?;
    let world = chosen.world;
    *used = engine.chooses().then(|| Choice { missing: chosen.missing, not_fetched: chosen.not_fetched, again: chosen.again, unusable: chosen.unusable, left_out: chosen.left_out, ..world.choice.clone() });
    let (terminology, online) = match memory {
        Some(m) => (m.terminology.for_next(), m.online.clone()),
        None => (engine.terminology(&world, Arc::new((*world.context).clone()))?, engine.online(&world)),
    };
    let mut validator = engine.validator(&world, terminology, online, settings);
    validator.files = Box::new(LocalFiles);
    let find = |url: &String| {
        let missing = || validator.refusal().map_or(format!("Unable to resolve profile {url}"), |e| format!("exception: {e}"));
        validator.find_profile(url, None).ok_or_else(missing)
    };
    let profiles = o.profiles.iter().map(find).collect::<Result<Vec<_>, _>>()?;
    check(engine, &validator, chosen.reading, &content.bytes, content.format, &profiles)
}

/// Everything that is done with some content, for the command line and the server alike.
pub fn check(engine: &Engine, validator: &Validator, reading: Option<EarlyReading>, bytes: &[u8], format: Format, profiles: &[Structure]) -> Result<Vec<ValidationMessage>, String> {
    let mut messages = validator.validate_early(reading, bytes, format, profiles)?;
    messages.retain(|m| m.severity <= validator.settings.level);
    for (i, matchetype) in engine.options.matchetypes.iter().enumerate() {
        if i == 0 {
            messages.retain(|m| m.severity == Severity::Fatal);
        }
        messages.extend(compare(validator, bytes, format, matchetype)?);
    }
    Ok(messages)
}

/// How a file differs from an example that has it be as it is, but for some places.
fn compare(validator: &Validator, bytes: &[u8], format: Format, file: &str) -> Result<Vec<ValidationMessage>, String> {
    let failed = |e: String| format!("exception: {e}");
    let expected = std::fs::read(file).map_err(|e| failed(format!("{file}: {e}")))?;
    let is_xml = expected.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<');
    let expected = validator.read_one(&expected, if is_xml { Format::Xml } else { Format::Json }).map_err(failed)?;
    let actual = validator.read_one(bytes, format).map_err(failed)?;
    let differences = validator.compare_resources(&actual, &expected).map_err(failed)?;
    let state = if differences.is_empty() { " - All OK" } else { "" };
    let name = actual.elements.first().map(|e| e.name.to_string());
    let text = format!("Validate aginast Matchetype {file}{state}");
    let mut all = vec![ValidationMessage::new(Severity::Information, "informational", (-1, -1), name, text)];
    all.extend(differences);
    all.iter_mut().for_each(|m| m.matchetype = true);
    Ok(all)
}

/// The files, for several threads.
struct Several<'a> {
    engine: &'a Engine,
    files: &'a [Source],
    /// Of no file.
    memory: Option<Memory>,
    codes: Arc<LearnedCodes>,
    urls: Arc<LearnedUrls>,
    /// How often files ran again, by what had changed for them.
    again: Mutex<BTreeMap<&'static str, usize>>,
}

struct Known<'a> {
    /// With everything that the accepted files have added.
    context: Option<Arc<Context>>,
    /// How many of them have added something.
    grown: usize,
    accept: &'a mut Accept<'a>,
}

struct Start {
    context: Option<Arc<Context>>,
    grown: usize,
    accepted: usize,
}

struct Tried {
    done: Done,
    memory: Option<Memory>,
    grown: usize,
}

impl<'a> Several<'a> {
    fn new(engine: &'a Engine, files: &'a [Source], memory: Option<Memory>) -> Several<'a> {
        Several { engine, files, memory, codes: Arc::default(), urls: Arc::default(), again: Mutex::default() }
    }

    fn begin_with<'b>(&self, accept: &'b mut Accept<'b>) -> Known<'b> {
        Known { context: self.memory.as_ref().map(|m| m.context.clone()), grown: 0, accept }
    }

    /// What a file may use: a copy of the context, and answers that it can tell from its own.
    fn memory(&self, start: Start) -> Option<Memory> {
        let context = Arc::new((*start.context?).clone());
        let first = self.memory.as_ref()?;
        let terminology = first.terminology.after(context.clone(), &self.codes, start.accepted);
        let online = Arc::new(first.online.after(&self.urls, start.accepted));
        Some(Memory { context, terminology, online })
    }

    /// Counts it if a file has to run again because this has changed.
    fn note(&self, changed: bool, what: &'static str) -> bool {
        if changed {
            *self.again.lock().unwrap().entry(what).or_default() += 1;
        }
        changed
    }

    fn tell_repeats(&self) {
        let again = self.again.lock().unwrap();
        let reasons: Vec<String> = again.iter().map(|(what, n)| format!("{n} for {what}")).collect();
        eprintln!("ran again: {}", if reasons.is_empty() { "none".into() } else { reasons.join(", ") });
    }
}

impl<'a> Work for Several<'a> {
    type Known = Known<'a>;
    type Start = Start;
    type Done = Tried;

    fn begin(&self, known: &Self::Known, accepted: usize) -> Start {
        Start { context: known.context.clone(), grown: known.grown, accepted }
    }

    fn run(&self, item: usize, start: Start) -> Tried {
        let grown = start.grown;
        let memory = self.memory(start);
        Tried { done: validate_one(self.engine, &self.files[item], memory.as_ref()), memory, grown }
    }

    /// Nearly everything is looked up in the context, so what was asked there is not noted: any change of it counts.
    fn is_overtaken(&self, known: &Self::Known, tried: &Tried) -> bool {
        self.note(tried.memory.is_some() && tried.grown < known.grown, "definitions")
    }

    fn is_outdated(&self, known: &Self::Known, tried: &Tried) -> bool {
        let Some(m) = &tried.memory else { return false };
        if self.note(known.context.as_ref().is_some_and(|now| m.context.has_missed_snapshots(now)), "snapshots") {
            return true;
        }
        self.note(m.terminology.is_outdated(), "codes") || self.note(m.online.is_outdated(m.context.has_grown()), "URLs")
    }

    fn accept(&self, known: &mut Self::Known, item: usize, tried: Tried) -> bool {
        if let Some(m) = &tried.memory {
            m.terminology.accept(item);
            m.online.accept(item);
            let before = known.context.take().expect("for every file, or for none");
            before.accept_made(&m.context);
            if m.context.has_grown() {
                // The copy does not have the earlier states.
                let context = (*m.context).clone();
                context.accept_made(&before);
                known.context = Some(Arc::new(context));
                known.grown += 1;
            } else {
                known.context = Some(before);
            }
        }
        (known.accept)(item, tried.done)
    }
}

#[cfg(test)]
#[path = "../../../tests/support/packages.rs"]
#[allow(dead_code)]
mod packages;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{arguments, console::Console, options::Options};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// The first file is not done before all others have been worked on, which is the worst order there is.
    struct Late<'a> {
        all: Several<'a>,
        others: AtomicUsize,
    }

    impl<'a> Work for Late<'a> {
        type Known = Known<'a>;
        type Start = Start;
        type Done = Tried;

        fn begin(&self, known: &Known<'a>, accepted: usize) -> Start {
            self.all.begin(known, accepted)
        }

        fn run(&self, item: usize, start: Start) -> Tried {
            while item == 0 && self.others.load(SeqCst) + 1 < self.all.files.len() {
                std::thread::yield_now();
            }
            let tried = self.all.run(item, start);
            self.others.fetch_add(usize::from(item > 0), SeqCst);
            tried
        }

        fn is_overtaken(&self, known: &Known<'a>, tried: &Tried) -> bool {
            self.all.is_overtaken(known, tried)
        }

        fn is_outdated(&self, known: &Known<'a>, tried: &Tried) -> bool {
            self.all.is_outdated(known, tried)
        }

        fn accept(&self, known: &mut Known<'a>, item: usize, tried: Tried) -> bool {
            self.all.accept(known, item, tried)
        }
    }

    /// A folder with packages and files, which is removed again.
    struct Folder(std::path::PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ty(name: &str, kind: &str, elements: &str) -> String {
        let one = |e: &str| {
            let (path, ty) = e.split_once(':').unwrap();
            let (path, max) = path.strip_suffix('*').map_or((path, "1"), |p| (p, "*"));
            format!(r#",{{"id":"{name}.{path}","path":"{name}.{path}","min":0,"max":"{max}","type":[{{"code":"{ty}"}}]}}"#)
        };
        let elements: String = elements.split_whitespace().map(one).collect();
        format!(
            r#"{{"resourceType":"StructureDefinition","id":"{name}","url":"http://hl7.org/fhir/StructureDefinition/{name}","name":"{name}",
            "status":"active","kind":"{kind}","abstract":false,"type":"{name}","derivation":"specialization",
            "snapshot":{{"element":[{{"id":"{name}","path":"{name}","min":0,"max":"*"}}{elements}]}}}}"#
        )
    }

    fn profile(id: &str, name: &str, more: &str) -> String {
        format!(
            r#"{{"resourceType":"StructureDefinition","id":"{id}","url":"http://x.org/StructureDefinition/{name}","version":"1","name":"P",
            "status":"active","type":"Basic","baseDefinition":"http://hl7.org/fhir/StructureDefinition/Basic","derivation":"constraint",
            "kind":"resource","abstract":false,"snapshot":{{"element":[{{"id":"Basic","path":"Basic","min":0,"max":"*"}},
            {{"id":"Basic.meta","path":"Basic.meta","min":0,"max":"1","type":[{{"code":"Meta"}}]}},
            {{"id":"Basic.status","path":"Basic.status","min":0,"max":"1","type":[{{"code":"code"}}]{more}}}]}}}}"#
        )
    }

    /// The messages for each file: one after the other, and each alone.
    fn check(name: &str, packages: &[(&str, &[String])], files: &[&str]) -> (Vec<String>, Vec<String>) {
        let folder = Folder(std::env::temp_dir().join(format!("fhir-validator-{}-ahead-{name}", std::process::id())));
        let _ = std::fs::remove_dir_all(&folder.0);
        std::fs::create_dir_all(folder.0.join("cache")).unwrap();
        // Only packages with texts of more than 1 MB get a prepared file.
        let concepts: String = (0..30_000).map(|i| format!(r#",{{"code":"{i}","display":"This is number {i}"}}"#)).collect();
        let large = format!(r#"{{"resourceType":"CodeSystem","id":"large","url":"http://x.org/large","status":"active","content":"complete","concept":[{}]}}"#, &concepts[1..]);
        // With a guide, all files are validated against the same packages, also with a lock.
        for (vid, resources) in packages.iter().chain(&[("no.guide#1.0.0", &[][..])]) {
            let resources: Vec<&str> = resources.iter().map(String::as_str).chain([large.as_str()]).collect();
            std::fs::write(folder.0.join(format!("cache/{vid}.tgz")), packages::tgz(vid, "", &resources)).unwrap();
        }
        let read = |(i, content): (usize, &&str)| Source { name: format!("{i}.json"), content: Ok(Content { bytes: content.as_bytes().to_vec(), format: Format::Json }) };
        // As on the command line, definitions among the files are there for all of them.
        let is_definition = |f: &&&str| f.contains(r#""resourceType":"StructureDefinition""#);
        let definitions: crate::engine::Definitions = files.iter().filter(is_definition).map(|f| ("d.json".into(), f.to_string())).collect();
        let files: Vec<Source> = files.iter().enumerate().map(read).collect();
        let guides = packages.iter().filter(|p| p.0.starts_with("a.guide")).map(|p| format!(" -ig {}", p.0)).collect::<String>();
        let open = |line: String| {
            let line: Vec<String> = line.split(' ').map(str::to_string).collect();
            let given = arguments::read(&line).unwrap();
            let mut options = Options::read(&given).unwrap();
            options.read_validation(&given).unwrap();
            let packages = crate::engine::packages(&options, None).unwrap();
            Engine::new(options, None, Some(packages), definitions.clone(), Console { quiet: true }).unwrap()
        };
        let with = |threads: usize| open(format!("-package-cache {}/cache -version 4.0.1 -load none -threads {threads}{guides} x.json", folder.0.display()));
        let show = |done: Done| match done.result {
            Ok(messages) => messages.iter().map(|m| format!("{:?} {:?}: {}\n", m.severity, m.location, m.text)).collect(),
            Err(e) => e,
        };
        let run = |engine: &Engine, files: &[Source]| {
            let mut found = Vec::new();
            validate_all(engine, files, &mut |i, done| {
                assert_eq!(i, found.len());
                found.push(show(done));
                true
            }).unwrap();
            found
        };
        let in_order = run(&with(1), &files);
        let alone = files.iter().flat_map(|f| run(&with(1), std::slice::from_ref(f))).collect();
        for threads in [2, 6, 12] {
            assert_eq!(run(&with(threads), &files), in_order, "{threads} threads");
            let engine = with(threads);
            let late = Late { all: Several::new(&engine, &files, Some(Memory::new(&engine).unwrap())), others: AtomicUsize::new(0) };
            let mut found = Vec::new();
            let mut accept = |_, done| {
                found.push(show(done));
                true
            };
            ahead::run(&late, late.all.begin_with(&mut accept), files.len(), threads, files.len(), STACK);
            assert_eq!(found, in_order, "{threads} threads, and the first file is late");
        }
        // From a store: definitions are read when they are needed, by whichever file is first.
        let stored = |options: &str| {
            let at = folder.0.display();
            open(format!("-store {at}/store {options} -version 4.0.1 -load none -ig no.guide#1.0.0{guides} x.json"))
        };
        let (cache, lock) = (folder.0.join("cache"), folder.0.join("lock"));
        let engine = stored(&format!("-package-cache {} -write-lock {}", cache.display(), lock.display()));
        assert_eq!(run(&engine, &files), in_order, "while a lock is written");
        std::fs::write(&lock, engine.lock().unwrap().text()).unwrap();
        let stored = |threads: usize| stored(&format!("-lock {} -threads {threads}", lock.display()));
        for threads in [1, 2, 6, 12, 1] {
            assert_eq!(run(&stored(threads), &files), in_order, "{threads} threads, from a store");
        }
        assert!(folder.0.join("store/prepared").read_dir().unwrap().count() > packages.len(), "not all were prepared");
        (in_order, alone)
    }

    fn core() -> Vec<String> {
        vec![
            ty("Basic", "resource", "identifier:Identifier meta:Meta status:code code:CodeableConcept subject:Reference author:Coding instantiates:canonical"),
            ty("CodeSystem", "resource", ""),
            ty("Meta", "complex-type", "source:uri profile*:canonical"),
            ty("Identifier", "complex-type", "system:uri value:string"),
            ty("CodeableConcept", "complex-type", "coding*:Coding text:string"),
            ty("Coding", "complex-type", "system:uri version:string code:code display:string"),
            ty("Reference", "complex-type", "reference:string"),
            ty("canonical", "primitive-type", ""),
            ty("uri", "primitive-type", ""),
            ty("code", "primitive-type", ""),
            ty("string", "primitive-type", ""),
        ]
    }

    #[test]
    fn a_definition_that_a_file_adds_counts_for_the_next() {
        let required = r#","binding":{"strength":"required","valueSet":"http://x.org/none"}"#;
        let guides = [("hl7.fhir.r4.core#4.0.1", &core()[..]), ("a.guide1#1.0.0", &[profile("a", "p", required)]), ("a.guide2#1.0.0", &[profile("b", "p", "")])];
        let by_id = r#"{"resourceType":"Basic","meta":{"profile":["a"]},"status":"c"}"#;
        let by_url = r#"{"resourceType":"Basic","meta":{"profile":["http://x.org/StructureDefinition/p"]},"status":"c"}"#;
        let (in_order, alone) = check("definition", &guides, &[by_id, by_url, by_url]);
        assert_ne!(in_order[1], alone[1], "this shows nothing");
    }

    /// Two packages have a value set of the same URL and version. The second file does not get the answer for the first one.
    #[test]
    fn an_answer_about_codes_counts_for_the_same_value_set_only() {
        let guide = |name: &str, code: &str| {
            let set = r#"{"resourceType":"ValueSet","id":"v","url":"http://x.org/ValueSet/v","status":"active",
                "compose":{"include":[{"system":"http://x.org/s","concept":[{"code":"CODE"}]}]}}"#;
            let system = r#"{"resourceType":"CodeSystem","id":"s","url":"http://x.org/s","status":"active","content":"complete",
                "concept":[{"code":"c"},{"code":"d"}]}"#;
            let bound = r#","binding":{"strength":"required","valueSet":"http://x.org/ValueSet/v"}"#;
            [profile(name, name, bound), set.replace("CODE", code), system.into()]
        };
        let guides = [("hl7.fhir.r4.core#4.0.1", &core()[..]), ("a.guide1#1.0.0", &guide("p", "c")), ("a.guide2#1.0.0", &guide("q", "d"))];
        let file = |profile: &str| {
            format!(
                r#"{{"resourceType":"Basic","meta":{{"profile":["http://x.org/StructureDefinition/{profile}"]}},
                "status":"c"}}"#
            )
        };
        let (in_order, alone) = check("codes", &guides, &[&file("p"), &file("q"), &file("q")]);
        assert_eq!(in_order, alone);
        let is_refused = |shown: &String| shown.contains("http://x.org/ValueSet/v");
        assert_eq!(alone.iter().map(is_refused).collect::<Vec<_>>(), [false, true, true], "this shows nothing");
    }

    /// A profile without a snapshot, and a file with a code from it.
    fn bare(url: &str) -> String {
        format!(
            r#"{{"resourceType":"StructureDefinition","id":"{}","url":"{url}","version":"1","name":"P","status":"active","type":"Basic",
            "baseDefinition":"http://hl7.org/fhir/StructureDefinition/Basic","derivation":"constraint","kind":"resource","abstract":false,
            "differential":{{"element":[{{"id":"Basic.status","path":"Basic.status","min":1}}]}}}}"#,
            url.rsplit('/').next().unwrap()
        )
    }

    fn code(system: &str, code: &str) -> String {
        format!(r#"{{"resourceType":"Basic","code":{{"coding":[{{"system":"{system}","code":"{code}"}}]}}}}"#)
    }

    /// These profiles in a package that is not loaded at the start, and a file that loads it.
    fn late(profiles: &[String]) -> (Vec<String>, String) {
        let url = "http://terminology.hl7.org/CodeSystem/s";
        let system = format!(r#"{{"resourceType":"CodeSystem","id":"s","url":"{url}","status":"active","content":"complete","concept":[{{"code":"c"}}]}}"#);
        (std::iter::once(system).chain(profiles.iter().map(|p| bare(p))).collect(), code(url, "c"))
    }

    /// The elements of a structure are codes, if it has a snapshot. Java makes those of what is loaded at the start before
    /// the first file. That of a later one it makes when something needs it or looks for a resource with its URL, but not
    /// when that is a code system. This is what Java gave with these ways to look, one profile for each. (Where addresses at
    /// example.org are allowed, it does not look those up.)
    #[test]
    fn a_snapshot_that_a_file_needs_is_there_for_the_next() {
        type Look = fn(&str) -> String;
        let coding: Look = |url| code(url, "Basic");
        let identifier: Look = |url| format!(r#"{{"resourceType":"Basic","identifier":{{"system":"{url}","value":"1"}}}}"#);
        let canonical: Look = |url| format!(r#"{{"resourceType":"Basic","instantiates":"{url}"}}"#);
        let uri: Look = |url| format!(r#"{{"resourceType":"Basic","meta":{{"source":"{url}"}}}}"#);
        let claims: Look = |url| format!(r#"{{"resourceType":"Basic","meta":{{"profile":["{url}"]}},"status":"c"}}"#);
        let nothing: Look = |_| r#"{"resourceType":"Basic"}"#.into();
        let cases = [
            ("late.net/coding", coding, true),
            ("late.net/identifier", identifier, true),
            ("late.net/canonical", canonical, true),
            ("late.net/uri", uri, true),
            ("late.net/claims", claims, true),
            ("late.net/nothing", nothing, false),
        ];
        let url = |name: &str| format!("http://{}", name.replace('/', "/StructureDefinition/"));
        let (package, loads) = late(&cases.map(|c| url(c.0)));
        let early = "http://x.org/StructureDefinition/p";
        let guides = [("hl7.fhir.r4.core#4.0.1", &core()[..]), ("a.guide1#1.0.0", &[bare(early)]), ("hl7.terminology#1.0.0", &package)];
        let mut files = vec![code(early, "Basic.status"), loads];
        files.extend(cases.iter().flat_map(|(name, look, _)| [look(&url(name)), code(&url(name), "Basic.status")]));
        let (in_order, _) = check("snapshot", &guides, &files.iter().map(String::as_str).collect::<Vec<_>>());
        let is_unknown = |i: usize| in_order[i].contains("Unknown code");
        assert!(!is_unknown(0) && !is_unknown(1), "{in_order:?}");
        for (i, (name, _, is_made)) in cases.iter().enumerate() {
            assert_eq!(!is_unknown(2 * i + 3), *is_made, "{name}: {in_order:?}");
        }
        assert!(is_unknown(2), "{in_order:?}");
    }

    /// To look for an invariant in all types, Java makes the snapshots that are missing.
    #[test]
    fn all_snapshots_that_a_file_wants_are_there_for_the_next() {
        let url = "http://late.net/StructureDefinition/p";
        let (package, loads) = late(&[url.into()]);
        let mut core = core();
        core.extend([
            ty("StructureDefinition", "resource", "url:uri name:string status:code kind:code abstract:boolean type:uri baseDefinition:canonical derivation:code differential:Differential"),
            ty("Differential", "complex-type", "element*:ElementDefinition"),
            ty("ElementDefinition", "complex-type", "id:string path:string constraint*:Constraint"),
            ty("Constraint", "complex-type", "key:code severity:code human:string expression:string"),
            ty("boolean", "primitive-type", ""),
        ]);
        let guides = [("hl7.fhir.r4.core#4.0.1", &core[..]), ("hl7.terminology#1.0.0", &package)];
        let wants = bare("http://x.org/StructureDefinition/w").replace(
            r#""min":1"#,
            r#""constraint":[{"key":"new-1","severity":"error","human":"H","expression":"true"}]"#,
        );
        let asks = code(url, "Basic.status");
        let without = check("without", &guides, &[&loads, &asks]).0;
        assert!(without[1].contains("Unknown code"), "{without:?}");
        let in_order = check("all", &guides, &[&loads, &wants, &asks]).0;
        assert!(!in_order[2].contains("Unknown code"), "{in_order:?}");
    }

    /// Java loads the files to be validated after it has made all snapshots. So a profile among them has none yet when
    /// another file has its code. As recorded from its command line: this file looks for a resource with the address,
    /// which makes the snapshot, but what was said about the first code stays.
    #[test]
    fn a_profile_among_the_files_has_no_snapshot_at_first() {
        let (guide, own) = ("http://x.org/StructureDefinition/p", "http://late.net/StructureDefinition/own");
        let mut core = core();
        core.extend([
            ty("StructureDefinition", "resource", "id:string url:uri version:string name:string status:code type:uri baseDefinition:canonical derivation:code kind:code abstract:boolean differential:BackboneElement"),
            ty("BackboneElement", "complex-type", "element*:ElementDefinition"),
            ty("ElementDefinition", "complex-type", "id:string path:string min:unsignedInt"),
            ty("boolean", "primitive-type", ""),
            ty("unsignedInt", "primitive-type", ""),
        ]);
        let guides = [("hl7.fhir.r4.core#4.0.1", &core[..]), ("a.guide1#1.0.0", &[bare(guide)])];
        let files = [code(own, "Basic.status"), code(guide, "Basic.status"), code(own, "Basic"), code(own, "Basic.status"), bare(own)];
        let (in_order, _) = check("own", &guides, &files.iter().map(String::as_str).collect::<Vec<_>>());
        let unknown: Vec<bool> = in_order[..4].iter().map(|m| m.contains("Unknown code")).collect();
        assert_eq!(unknown, [true, false, false, true], "{in_order:?}");
    }

    /// Every file misses something that the one before it has made, until it runs again.
    #[test]
    fn files_that_all_miss_something_come_to_an_end() {
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let urls: Vec<String> = (0..24).map(|i| format!("http://late.net/StructureDefinition/q{i}")).collect();
            let (package, loads) = late(&urls);
            let guides = [("hl7.fhir.r4.core#4.0.1", &core()[..]), ("hl7.terminology#1.0.0", &package)];
            let both = |w: &[String]| code(&w[0], "Basic.status").replace("}]}}", &format!(r#"}}]}},"author":{{"system":"{}","code":"Basic.none"}}}}"#, w[1]));
            let files: Vec<String> = std::iter::once(loads).chain([code(&urls[0], "Basic.none")]).chain(urls.windows(2).map(both)).collect();
            let (in_order, _) = check("misses", &guides, &files.iter().map(String::as_str).collect::<Vec<_>>());
            let _ = done.send(in_order);
        });
        let in_order = wait.recv_timeout(Duration::from_secs(100)).expect("an end without a panic");
        assert!(in_order[1..].iter().all(|m| m.contains("Unknown code 'Basic.none'") && !m.contains("Basic.status")), "{in_order:?}");
    }

    #[test]
    fn a_package_that_a_file_needs_is_there_for_the_next() {
        let system = r#"{"resourceType":"CodeSystem","id":"s","url":"http://terminology.hl7.org/CodeSystem/s","status":"active","content":"complete","concept":[{"code":"c","display":"C"}]}"#;
        let guides = [("hl7.fhir.r4.core#4.0.1", &core()[..]), ("hl7.terminology#1.0.0", &[system.into(), profile("a", "p", "")])];
        let needs = r#"{"resourceType":"Basic","code":{"coding":[{"system":"http://terminology.hl7.org/CodeSystem/s","code":"d"}]}}"#;
        let claims = r#"{"resourceType":"Basic","meta":{"profile":["http://x.org/StructureDefinition/p"]}}"#;
        let (in_order, alone) = check("package", &guides, &[needs, claims, needs]);
        assert_ne!(in_order[1], alone[1], "this shows nothing");
    }
}
