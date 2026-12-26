//! Scores the validator against the official test cases.
//!
//!     cargo run --profile conformance --bin conformance -- [--filter TEXT] [--show N] [--failures FILE]
//!
//! `--outcomes DIR` compares with other outcomes than the official ones, such as those Java writes
//! when it runs the tests.
//!
//! `--answers DIR` uses other recorded answers of terminology servers than those in the Java source.
//!
//! `--record` asks the web for what a few tests need and `work/web` does not have. Otherwise nothing is
//! fetched, and such a test counts as not run.
//!
//! `--used FILE` writes the ids of all messages that were formatted.
//!
//! `--check-parser` instead compares the parser alone with the expected outcomes: whether its
//! messages are all expected, and whether elements named by expected issues have the same position.
//!
//! A test produces one or more outcomes (base, profile, logical, matchetype). An outcome passes if
//! the official comparison rule finds no difference. The validator never sees the expected files.
//!
//! Own texts: this program runs the test suite, for us.

mod fetch;
mod setup;
mod web;

use fhir_validator::context::Context;
use fhir_validator::formats;
use fhir_validator::json::{self, Node};
use fhir_validator::message::{Severity, ValidationMessage};
use fhir_validator::outcome::{compare, Issue};
use fhir_validator::parse_json::{self, Options};
use fhir_validator::parse_xml;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use fhir_validator::validator::node::El;
use setup::{prepare, read_case_file, Base, Library, Part, Setup};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

const CASES: &str = "reference/test-cases/validator";
const PACKAGES: &str = "work/packages";
/// Parsing and validation recurse with the content's depth.
const STACK: usize = 256 << 20;

struct Case {
    id: String,
    suite: String,
    version: String,
    config: Node,
}

enum Verdict {
    Pass { clean: bool },
    Fail(Vec<String>),
    /// The validator cannot do this yet, or the definitions could not be used.
    NotRun(String),
}

struct Outcome {
    case: String,
    suite: String,
    mode: &'static str,
    verdict: Verdict,
}

fn release(version: &str) -> (&'static str, &'static str, &'static str) {
    match version {
        "1.0" => ("R2", "hl7.fhir.r2.core#1.0.2", ""),
        "1.4" => ("R2B", "hl7.fhir.r2b.core#1.4.0", ""),
        "3.0" => ("R3", "hl7.fhir.r3.core#3.0.2", "r3"),
        "4.0" => ("R4", "hl7.fhir.r4.core#4.0.1", "r4"),
        "4.3" => ("R4B", "hl7.fhir.r4b.core#4.3.0", "r4"),
        "6.0" => ("R6", "hl7.fhir.r6.core#6.0.0-snapshot1", "r5"),
        _ => ("R5", "hl7.fhir.r5.core#5.0.0", "r5"),
    }
}

fn read_json(path: &Path) -> Result<Node, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    json::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Runs the parts of one test, in order.
struct Runner<'a> {
    case: &'a Case,
    base: &'a Base,
    library: &'a Arc<Library>,
    /// Where the expected outcomes are, if not in the usual place.
    outcomes: Option<&'a Path>,
    /// Java uses one context for all parts, which remembers what it learned about terminology.
    first: RefCell<Option<Setup>>,
}

impl Runner<'_> {
    /// Runs one part. Anything not implemented must return an error, never no issues.
    fn run(&self, mode: &str) -> Result<Vec<Issue>, String> {
        let config = &self.case.config;
        let part = match (mode, config.get(mode)) {
            ("base" | "matchetype", _) => Part::Base,
            ("profile", Some(own)) => Part::Profile(own),
            ("logical", Some(own)) => Part::Logical(own),
            _ => return Err(format!("{mode} validation")),
        };
        let file = config.str_at("file").ok_or("no file")?;
        let content = read_case_file(file)?;
        let (setup, profiles) = prepare(config, part, self.base, self.library)?;
        let validator = &setup.validator;
        if let Some(first) = &*self.first.borrow() {
            validator.terminology.resume(&first.validator.terminology);
        }
        let by_name = config.get("guess-format").and_then(Node::as_bool) != Some(true);
        let format = formats::detect(&validator.context, content.as_bytes(), file, by_name, &*validator.web);
        let format = format.ok_or_else(|| format!("format of {file}"))?;
        let messages = match mode {
            "matchetype" => {
                let source = config.get(mode).and_then(|m| m.str_at("source")).ok_or("no matchetype")?;
                let read = |text: &str| -> Result<El, String> {
                    let (tree, _) = validator.parse_source(text, format, None)?;
                    Ok(El::root(tree.ok_or("not parsed")?))
                };
                validator.compare_with_matchetype(&read(&read_case_file(source)?)?, &read(&content)?)
            }
            _ => validator.validate_source(&content, format, &profiles),
        };
        if let Part::Logical(own) = part {
            let logical = profiles.first().cloned();
            for e in own.list("expressions").iter().filter_map(Node::as_str) {
                let (tree, _) = validator.parse_source(&content, format, logical.clone())?;
                if !validator.satisfies(&tree.ok_or("not parsed")?, e)? {
                    return Ok(vec![Issue::from_message(&ValidationMessage::new(
                        Severity::Error, "invariant", (0, 0), None, format!("{e} does not hold"),
                    ))]);
                }
            }
        }
        let suppress = setup.suppress.clone();
        let web = setup.web.clone();
        let launch_contexts: Vec<String> = setup.validator.settings.launch_contexts.values().cloned().collect();
        if mode == "base" {
            *self.first.borrow_mut() = Some(setup);
        }
        let mut messages = messages?;
        if let Some(url) = web.missed() {
            return Err(format!("the web: {url} is not recorded"));
        }
        messages.retain(|m| !suppress.iter().any(|s| m.text.contains(s.as_str())));
        for place in &launch_contexts {
            // The official runner copies these files, and messages have the names of the copies.
            let Some(name) = place.strip_prefix(CASES) else { continue };
            let copy = format!("launch-context{}", name.replace('/', "-"));
            messages.iter_mut().for_each(|m| m.text = m.text.replace(place, &copy));
        }
        Ok(messages.iter().map(Issue::from_message).collect())
    }

    fn judge(&self, mode: &'static str, config: &Node) -> Option<Outcome> {
        let expected = config.str_at("java")?;
        let score = || -> Result<Verdict, String> {
            let file = match self.outcomes {
                None => Path::new(CASES).join("outcomes").join(expected),
                Some(folder) => folder.join(expected.trim_start_matches("java/")),
            };
            let expected = read_json(&file)?;
            let expected: Vec<Issue> = expected.list("issue").iter().map(Issue::from_json).collect();
            let fails = compare(&self.run(mode)?, &expected);
            Ok(match fails.is_empty() {
                true => Verdict::Pass { clean: expected.is_empty() },
                false => Verdict::Fail(fails),
            })
        };
        let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(score))
            .unwrap_or_else(|_| Err("panic".into()))
            .unwrap_or_else(Verdict::NotRun);
        Some(Outcome { case: self.case.id.clone(), suite: self.case.suite.clone(), mode, verdict })
    }
}

#[derive(Default)]
struct ParserCheck {
    files: usize,
    /// Files whose type is defined by something the test loads, which is not done here.
    missing_definitions: usize,
    messages: usize,
    expected_messages: usize,
    located: usize,
    same_position: usize,
    at_ancestor: usize,
    problems: Vec<String>,
    errors: BTreeMap<String, usize>,
}

fn check_parser(case: &Case, context: &Context, check: &Mutex<[ParserCheck; 2]>) -> Option<()> {
    let file = case.config.str_at("file")?;
    let is_xml = file.ends_with(".xml");
    let expected = case.config.str_at("java").filter(|_| case.config.get("logical").is_none())?;
    let expected = read_json(&Path::new(CASES).join("outcomes").join(expected)).ok()?;
    let expected: Vec<Issue> = expected.list("issue").iter().map(Issue::from_json).collect();
    let content = std::fs::read(Path::new(CASES).join(file)).ok()?;
    let content = fhir_validator::utf8::decode(&content);
    let flag = |key: &str| case.config.get(key).and_then(Node::as_bool) == Some(true);
    let parsed = if is_xml {
        parse_xml::parse(context, content.as_bytes(), parse_xml::Options::default())
    } else if file.ends_with(".json") {
        let options = Options { allow_comments: flag("allow-comments"), ..Options::default() };
        parse_json::parse(context, &content, options)
    } else {
        return None;
    };
    let needs = ["packages", "supporting", "profiles"];
    let loads_more = needs.iter().any(|k| case.config.get(k).is_some());
    let mut check = check.lock().unwrap();
    let check = &mut check[is_xml as usize];
    check.files += 1;
    let (tree, messages) = match parsed {
        Ok(p) => p,
        Err(e) => {
            let e = if loads_more { format!("{e} (test loads more definitions)") } else { e };
            *check.errors.entry(e).or_default() += 1;
            return None;
        }
    };
    if tree.is_none() && loads_more {
        check.missing_definitions += 1;
        return None;
    }
    for issue in messages.iter().map(Issue::from_message) {
        check.messages += 1;
        if compare(std::slice::from_ref(&issue), &expected).iter().any(|d| d.starts_with("unex")) {
            check.problems.push(format!("{} message   {issue}", case.id));
        } else {
            check.expected_messages += 1;
        }
    }
    let tree = tree?;
    for issue in &expected {
        let (Some(path), Some(at)) = (&issue.expression, &issue.diagnostics) else { continue };
        let named = tree.elements.iter().filter(|e| e.path == *path);
        let ours: Vec<String> = named.map(|e| format!("[{},{}]", e.line, e.col)).collect();
        if ours.is_empty() {
            continue;
        }
        check.located += 1;
        if ours.contains(at) {
            check.same_position += 1;
        } else if tree.elements.iter().any(|e| {
            let above = path.strip_prefix(&e.path).is_some_and(|rest| rest.starts_with('.'));
            above && format!("[{},{}]", e.line, e.col) == *at
        }) {
            check.at_ancestor += 1;
        } else {
            check.problems.push(format!("{} position  ours {ours:?}, {issue}", case.id));
        }
    }
    Some(())
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
    };
    let filter = option("--filter").unwrap_or("");
    let show: usize = option("--show").and_then(|n| n.parse().ok()).unwrap_or(10);

    let manifest = read_json(&Path::new(CASES).join("manifest.json"))?;
    let mut by_version: BTreeMap<String, Vec<Case>> = BTreeMap::new();
    let mut disabled = 0;
    for suite in manifest.list("suites") {
        for sub in suite.list("suites") {
            let version = sub.str_at("version").unwrap_or_default();
            for test in sub.list("tests") {
                let id = format!("{}.{}", release(version).0, test.str_at("name").unwrap_or("?"));
                if test.get("use-test").and_then(Node::as_bool) == Some(false) {
                    disabled += 1;
                } else if id.contains(filter) {
                    by_version.entry(version.into()).or_default().push(Case {
                        id,
                        suite: suite.str_at("name").unwrap_or_default().into(),
                        version: version.into(),
                        config: test.clone(),
                    });
                }
            }
        }
    }

    let outcomes = option("--outcomes").map(Path::new);
    let answers = option("--answers").map(Path::new);
    let library = Arc::new(Library::open(args.iter().any(|a| a == "--record"))?);
    let results = Mutex::new(Vec::new());
    if option("--used").is_some() {
        fhir_validator::i18n::note_used();
    }
    let checking = args.iter().any(|a| a == "--check-parser");
    let check = Mutex::new([ParserCheck::default(), ParserCheck::default()]);
    for (version, cases) in &by_version {
        let first = Base::load(version, &manifest, &library, answers)?;
        let later = first.later(version, &library)?;
        let queue = Mutex::new(cases.iter());
        let threads = std::thread::available_parallelism().map_or(4, usize::from).min(4);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                let work = || loop {
                    let Some(case) = queue.lock().unwrap().next() else { break };
                    debug_assert_eq!(case.version, *version);
                    let base = match &later {
                        // Tests run in the order of their names.
                        Some((test, base)) if case.id.as_str() > *test => base,
                        _ => &first,
                    };
                    if checking {
                        check_parser(case, &base.context, &check);
                        continue;
                    }
                    let mut parts = Vec::new();
                    if case.config.get("logical").is_none() {
                        parts.push(("base", Some(&case.config)));
                        let matchetype = case.config.get("matchetype");
                        parts.push(("matchetype", matchetype.filter(|m| m.as_object().is_some())));
                    }
                    parts.push(("profile", case.config.get("profile")));
                    parts.push(("logical", case.config.get("logical")));
                    let first = RefCell::default();
                    let runner = Runner { case, base, library: &library, outcomes, first };
                    for (mode, config) in parts {
                        if let Some(o) = config.and_then(|c| runner.judge(mode, c)) {
                            results.lock().unwrap().push(o);
                        }
                    }
                };
                let thread = std::thread::Builder::new().stack_size(STACK);
                thread.spawn_scoped(scope, work).expect("thread");
            }
        });
    }
    if checking {
        for (format, c) in ["JSON", "XML"].iter().zip(check.into_inner().unwrap()) {
            println!("\n{format}: {} files", c.files);
            println!("of a type only the test's own definitions have: {}", c.missing_definitions);
            c.problems.iter().take(show).for_each(|p| println!("{p}"));
            for (e, n) in &c.errors {
                println!("{n:>4} could not parse: {e}");
            }
            let (same, located) = (c.same_position, c.located);
            println!("parser messages that are expected: {} of {}", c.expected_messages, c.messages);
            println!("expected issues at the same position: {same} of {located}");
            println!("others at the position of an enclosing element: {}", c.at_ancestor);
        }
        return Ok(());
    }
    if let Some(file) = option("--used") {
        std::fs::write(file, fhir_validator::i18n::used().join("\n") + "\n").map_err(|e| e.to_string())?;
    }
    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| (&a.case, a.mode).cmp(&(&b.case, b.mode)));
    report(&results, show, disabled, option("--failures").map(PathBuf::from))
}

fn report(all: &[Outcome], show: usize, disabled: usize, file: Option<PathBuf>) -> Result<(), String> {
    let (mut pass, mut clean, mut fail, mut not_run) = (0, 0, 0, 0);
    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    let mut suites: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut details = String::new();
    for o in all {
        let suite = suites.entry(&o.suite).or_default();
        suite.1 += 1;
        match &o.verdict {
            Verdict::Pass { clean: c } => {
                pass += 1;
                clean += *c as usize;
                suite.0 += 1;
            }
            Verdict::Fail(diffs) => {
                fail += 1;
                if fail <= show {
                    println!("FAIL {} ({})", o.case, o.mode);
                    diffs.iter().take(8).for_each(|d| println!("    {d}"));
                }
                details += &format!("{} ({})\n    {}\n", o.case, o.mode, diffs.join("\n    "));
            }
            Verdict::NotRun(why) => {
                not_run += 1;
                details += &format!("{} ({}) not run: {why}\n", o.case, o.mode);
                // What is in parentheses differs from test to test.
                *reasons.entry(why.split(" (").next().unwrap_or(why)).or_default() += 1;
            }
        }
    }
    if let Some(file) = file {
        std::fs::write(&file, details).map_err(|e| e.to_string())?;
    }
    println!("\npassed by suite:");
    for (name, (passed, total)) in suites {
        println!("  {name:<20} {passed:>4} of {total}");
    }
    println!("not run, by reason:");
    let mut reasons: Vec<_> = reasons.into_iter().collect();
    reasons.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (why, n) in reasons.iter().take(20) {
        println!("  {n:>5}  {}", why.chars().take(150).collect::<String>());
    }
    println!("\n{} outcomes: {pass} pass ({clean} of them expect no issues), {fail} fail, {not_run} not run", all.len());
    println!("{disabled} tests are disabled upstream");
    if fail + not_run > 0 {
        return Err(format!("{fail} outcomes differ, {not_run} were not run"));
    }
    Ok(())
}
