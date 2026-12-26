//! Reads the command line as Java's validator does. It uses picocli 4.7.7, and these are its rules, with its messages.
//!
//! Options have the names of Java's command line, and have to be written exactly like that. So have those of our own.
//!
//! Own texts: what the command line says besides Java's words.

use super::table::{self, Command, Group, Kind, Spec};
use std::path::{Path, PathBuf};

/// An option or, with the name `""`, a parameter, and its values. An option without a value has none.
#[derive(Debug, Clone, PartialEq)]
pub struct Given {
    pub name: &'static str,
    /// As it was written.
    pub written: String,
    pub values: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Arguments {
    pub command: Command,
    pub help: bool,
    /// In their order, without the ones that a later one takes back.
    pub given: Vec<Given>,
    /// What is not an option: files, for most commands.
    pub parameters: Vec<String>,
    /// Options that were given and have no effect, because another one was given again after them.
    pub forgotten: Vec<&'static str>,
}

impl Arguments {
    pub fn last(&self, name: &str) -> Option<&str> {
        self.given.iter().rev().find(|g| g.name == name).and_then(|g| g.values.last()).map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.given.iter().any(|g| g.name == name)
    }

    /// The value of a flag, which can also be written as `-name=true`.
    pub fn flag(&self, name: &str) -> bool {
        self.given.iter().rev().find(|g| g.name == name).is_some_and(|g| g.values.first().is_none_or(|v| v.eq_ignore_ascii_case("true")))
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.given.iter().filter(move |g| g.name == name).flat_map(|g| g.values.iter()).map(String::as_str)
    }
}

/// Old options that became commands or other options.
const REPLACED: [(&str, &str); 28] = [
    ("-install", "install"),
    ("-compare", "compare"),
    ("-compile", "compile"),
    ("-fhirpath", "fhirpath"),
    ("-convert", "convert"),
    ("-to-version", "to-version"),
    ("-crumb-trails", "-verbose"),
    ("-show-message-ids", "-verbose"),
    ("-lang-transform", "lang-transform"),
    ("-lang-regen", "lang-regen"),
    ("-narrative", "narrative"),
    ("-codegen", "codegen"),
    ("-ig-codegen", "ig-codegen"),
    ("-preloadCache", "preloadCache"),
    ("-scan", "scan"),
    ("-snapshot", "snapshot"),
    ("-special", "special"),
    ("-spreadsheet", "spreadsheet"),
    ("-tests", "tests"),
    ("-txTests", "txTests"),
    ("-transform", "transform"),
    ("-aiTests", "aiTests"),
    ("-factory", "factory"),
    ("-server", "server"),
    ("-re-package", "re-package"),
    ("-tx-pack", "re-package"),
    ("-?", "-help"),
    ("/?", "-help"),
];

/// Guides and profiles that a single option stands for: version, guide, and profiles for the bundle and its first entry.
fn preset(arg: &str) -> Option<(&'static str, String, Option<[&'static str; 2]>)> {
    const IPS: [&str; 2] =
        ["http://hl7.org/fhir/uv/ips/StructureDefinition/Bundle-uv-ips", "http://hl7.org/fhir/uv/ips/StructureDefinition/Composition-uv-ips"];
    const AU: [&str; 2] =
        ["http://hl7.org.au/fhir/ps/StructureDefinition/au-ps-bundle", "http://hl7.org.au/fhir/ps/StructureDefinition/au-ps-composition"];
    Some(match arg {
        "-ips" => ("4.0", "hl7.fhir.uv.ips#2.0.1".into(), Some(IPS)),
        "-ips:au" => ("4.0", "hl7.fhir.au.ps#current".into(), Some(AU)),
        "-cda" => ("5.0", "hl7.cda.uv.core#2.0.3-sd".into(), None),
        "-ccda" => ("5.0", "hl7.cda.us.ccda#5.0.0".into(), None),
        "-view-definition" => ("5.0", "org.sql-on-fhir.ig#current".into(), None),
        _ => match (arg.strip_prefix("-ips#"), arg.strip_prefix("-ips$")) {
            (Some(version), _) => ("4.0", format!("hl7.fhir.uv.ips#{version}"), Some(IPS)),
            (_, Some(branch)) => ("4.0", format!("hl7.fhir.uv.ips#current${branch}"), Some(IPS)),
            _ => return None,
        },
    })
}

/// The arguments that are meant, and what to tell the user about it.
pub fn modernize(args: Vec<String>) -> (Vec<String>, Vec<String>) {
    let mut notes = Vec::new();
    let is_command = |a: &str| REPLACED.iter().any(|(_, new)| *new == a && !new.starts_with('-'));
    let mut seen = false;
    let mut out = Vec::new();
    for arg in args {
        let new = REPLACED.iter().find(|(old, _)| *old == arg).map(|(_, new)| *new);
        let new = new.filter(|new| !(seen && is_command(new)));
        if let Some(new) = new {
            notes.push(format!("The option '{arg}' is no longer in use. Using '{new}' "));
        }
        let arg = new.map_or(arg, str::to_string);
        seen |= is_command(&arg);
        out.push(arg);
    }
    let has = |name: &str| out.iter().any(|a| a == name);
    if has("-package-name") && !has("re-package") && !has("codegen") && !has("ig-codegen") {
        notes.push("Detected -package-name parameter use; switching to codegen command".into());
        out.insert(0, "codegen".into());
    }
    let expand = |arg: String| match preset(&arg) {
        None => vec![arg],
        Some((version, guide, profiles)) => {
            let mut all = vec!["-version", version, "-ig", &guide];
            if let Some([bundle, composition]) = profiles {
                all.extend(["-profile", bundle, "-extension", "any", "-bundle", "Composition:0", composition]);
            }
            all.into_iter().map(str::to_string).collect()
        }
    };
    (out.into_iter().flat_map(expand).collect(), notes)
}

/// Replaces `@FILE` by the arguments in that file, if it exists. `@@x` is `@x`.
fn from_files(args: &[String], within: &mut Vec<PathBuf>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for arg in args {
        match arg.strip_prefix('@') {
            Some(rest) if rest.starts_with('@') => out.push(rest.into()),
            Some(name) if !name.is_empty() && Path::new(name).is_file() => {
                let path = std::fs::canonicalize(name).map_err(|e| format!("Could not read argument file @{name}: {e}"))?;
                if within.contains(&path) {
                    continue;
                }
                let text = std::fs::read_to_string(name).map_err(|e| format!("Could not read argument file @{name}: {e}"))?;
                within.push(path);
                out.extend(from_files(&words(&text), within)?);
            }
            _ => out.push(arg.clone()),
        }
    }
    Ok(out)
}

/// Splits at spaces and ends of lines, but not within quotes. `#` begins a comment.
fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c <= ' ' {
            chars.next();
        } else if c == '#' {
            while chars.next_if(|c| *c != '\n').is_some() {}
        } else if c == '"' || c == '\'' {
            chars.next();
            let mut word = String::new();
            while let Some(x) = chars.next_if(|x| *x != c && *x != '\n') {
                let escaped = if x == '\\' { chars.next() } else { None };
                word.push(match escaped {
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some('r') => '\r',
                    Some(other) => other,
                    None => x,
                });
            }
            chars.next_if_eq(&c);
            out.push(word);
        } else {
            let mut word = String::new();
            while let Some(x) = chars.next_if(|x| *x > ' ' && !matches!(x, '"' | '\'' | '#')) {
                word.push(x);
            }
            out.push(word);
        }
    }
    out
}

/// Arguments that wait, the next one last.
struct Reader {
    waiting: Vec<String>,
    out: Arguments,
    /// Options that have a value in the present set of their group.
    used: Vec<&'static str>,
    /// Groups that have an object since the last time that an option was given again.
    begun: Vec<Group>,
    unmatched: Vec<(usize, String)>,
    count: usize,
    /// Only options, without the parameters that a command needs.
    alone: bool,
}

/// How the value stands to its option.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Separate,
    /// `-name=value`
    AfterSign,
    /// `-hvalue`
    Attached,
}

/// Reads arguments that were made modern.
pub fn read(args: &[String]) -> Result<Arguments, String> {
    read_after(Command::Validate, args, false)
}

/// How the options are written that an error calls unknown, if they only have other dashes or another case.
pub fn right_names(error: &str) -> Option<String> {
    let names = error.split_once("Unknown option")?.1.split('\'').skip(1).step_by(2);
    let right: Vec<String> = names
        .filter_map(|n| {
            let n = n.split('=').next().unwrap_or(n);
            Some(format!("'{}' for '{n}'", table::meant(n)?))
        })
        .collect();
    let what = "Options are written with one dash, and in this case";
    (!right.is_empty()).then(|| format!("{what}: {}", right.join(", ")))
}

/// Reads options alone, as they can be after a command.
pub fn read_for(command: Command, args: &[String]) -> Result<Arguments, String> {
    read_after(command, args, true)
}

fn read_after(command: Command, args: &[String], alone: bool) -> Result<Arguments, String> {
    let mut waiting = from_files(args, &mut Vec::new())?;
    let count = waiting.len();
    waiting.reverse();
    let mut r = Reader { waiting, out: Arguments { command, ..Arguments::default() }, used: Vec::new(), begun: Vec::new(), unmatched: Vec::new(), count, alone };
    r.read()?;
    Ok(r.out)
}

impl Reader {
    fn find(&self, name: &str) -> Option<&'static Spec> {
        table::find(self.out.command, name)
    }

    /// Whether an argument is an option, or begins like one.
    fn is_option(&self, arg: &str) -> bool {
        let short = self.out.command == Command::Validate && arg.len() > 2 && (arg.starts_with("-h") || arg.starts_with("-?"));
        arg == "--" || self.find(arg).is_some() || arg.find('=').is_some_and(|i| i > 0 && self.find(&arg[..i]).is_some()) || short
    }

    fn command(&self, arg: &str) -> Option<Command> {
        if self.out.command != Command::Validate {
            return None;
        }
        if arg == "version" {
            // Java has no such command. There it is a file, so this is only the command if it is all that is said.
            return (self.count == 1).then_some(Command::Version);
        }
        if arg == "packages" {
            // The same: a file, unless something follows that can be done with packages.
            return self.waiting.last().is_some_and(|next| next == "update").then_some(Command::Packages);
        }
        table::command(arg)
    }

    fn read(&mut self) -> Result<(), String> {
        while let Some(arg) = self.waiting.pop() {
            if arg == "--" {
                while let Some(arg) = self.waiting.pop() {
                    self.parameter(arg)?;
                }
                break;
            }
            if let Some(command) = self.command(&arg) {
                let help = self.out.help;
                let before = std::mem::take(&mut self.unmatched);
                self.out.command = command;
                if let Command::Missing(_) | Command::Help | Command::Version = command {
                    return Ok(());
                }
                // Options that all commands have keep their value. The others belong to the command before, which does not run.
                self.out.given.retain(|g| table::find(command, g.name).is_some_and(|s| s.inherited || s.group == Group::Own));
                self.out.parameters.clear();
                self.used.clear();
                self.begun.clear();
                self.read()?;
                if !help && !self.out.help {
                    self.unmatched = before;
                    self.refuse_unmatched()?;
                }
                return Ok(());
            }
            let sign = arg.find('=').filter(|i| *i > 0);
            let split = sign.and_then(|i| Some((self.find(&arg[..i])?, i))).filter(|_| self.find(&arg).is_none());
            if let Some((spec, i)) = split {
                self.waiting.push(arg[i + 1..].into());
                self.option(spec, &arg[..i], Place::AfterSign)?;
            } else if let Some(spec) = self.find(&arg) {
                self.option(spec, &arg, Place::Separate)?;
            } else if arg.len() > 2 && arg.starts_with('-') {
                self.cluster(arg)?;
            } else if arg.len() > 1 && arg.starts_with('-') {
                self.unmatched.push((self.position(), arg));
            } else {
                self.parameter(arg)?;
            }
        }
        if self.out.help {
            return Ok(());
        }
        let missing: Vec<String> = table::required(self.out.command).iter().skip(self.out.parameters.len()).map(|p| format!("'<{p}>'")).collect();
        if !missing.is_empty() && !self.alone {
            let s = if missing.len() > 1 { "s" } else { "" };
            return Err(format!("Missing required parameter{s}: {}", missing.join(", ")));
        }
        self.refuse_unmatched()
    }

    fn position(&self) -> usize {
        self.count - self.waiting.len() - 1
    }

    fn refuse_unmatched(&self) -> Result<(), String> {
        let Some((position, first)) = self.unmatched.first() else { return Ok(()) };
        let all = self.unmatched.iter().map(|(_, a)| format!("'{a}'")).collect::<Vec<_>>().join(", ");
        let s = if self.unmatched.len() > 1 { "s" } else { "" };
        Err(match first.len() > 1 && first.starts_with('-') {
            true => format!("Unknown option{s}: {all}"),
            false if s.is_empty() => format!("Unmatched argument at index {position}: {all}"),
            false => format!("Unmatched arguments from index {position}: {all}"),
        })
    }

    fn parameter(&mut self, arg: String) -> Result<(), String> {
        let index = self.out.parameters.len();
        match self.out.command {
            Command::Fhirpath if index > 1 => {
                self.unmatched.push((self.position(), arg));
                return Ok(());
            }
            Command::Server if index == 0 && !is_number::<i32>(&arg) => {
                return Err(format!("Invalid value for positional parameter at index 0 (<port>): '{arg}' is not an int"));
            }
            _ => self.out.parameters.push(arg),
        }
        Ok(())
    }

    /// Short options written together, such as `-h?`. Of Java's options only those for help are short, so `-hostname`
    /// asks for help.
    fn cluster(&mut self, arg: String) -> Result<(), String> {
        let position = self.position();
        let mut rest = &arg[1..];
        // Java's other commands do not know `-help` at all.
        let short = if self.out.command == Command::Validate { "h?" } else { "" };
        while let Some(c) = rest.chars().next().filter(|c| short.contains(*c)) {
            rest = &rest[c.len_utf8()..];
            self.waiting.push(rest.strip_prefix('=').unwrap_or(rest).into());
            let place = if rest.starts_with('=') { Place::AfterSign } else { Place::Attached };
            self.option(self.find("-help").expect("all commands have it"), "-help", place)?;
            self.waiting.pop();
        }
        if !rest.is_empty() {
            self.unmatched.push((position, format!("-{rest}")));
        }
        Ok(())
    }

    fn option(&mut self, spec: &'static Spec, written: &str, place: Place) -> Result<(), String> {
        let shown = match spec.kind {
            Kind::Flag | Kind::Switch => format!("option '{}'", spec.shown()),
            Kind::Pair => format!("option '{}' at index 0 (<{}>)", spec.shown(), spec.label),
            _ => format!("option '{}' (<{}>)", spec.shown(), spec.label),
        };
        if spec.name == "-help" {
            self.out.help = true;
        }
        let mut values = Vec::new();
        match spec.kind {
            Kind::Flag | Kind::Switch | Kind::MaybeFlag => {
                let next = self.waiting.last().cloned();
                if place == Place::AfterSign {
                    let value = self.waiting.pop().unwrap_or_default();
                    if spec.kind == Kind::Flag {
                        return Err(format!("{shown} should be specified without '{value}' parameter"));
                    }
                    values.push(spec.check(value)?);
                } else if let Some(v) = next.filter(|v| spec.kind == Kind::MaybeFlag && is_boolean(v)) {
                    self.waiting.pop();
                    values.push(v);
                }
            }
            _ => {
                let wanted = if spec.kind == Kind::Pair { 2 } else { 1 };
                if self.waiting.len() < wanted {
                    return Err(match self.waiting.last() {
                        _ if wanted == 1 => format!("Missing required parameter for {shown}"),
                        None => format!("{shown} requires at least 2 values, but none were specified."),
                        Some(v) => format!("{shown} requires at least 2 values, but only 1 were specified: [{v}]"),
                    });
                }
                for i in 0..wanted {
                    let value = self.waiting.pop().unwrap_or_default();
                    if (place == Place::Separate || i > 0) && (self.is_option(&value) || self.command(&value).is_some()) {
                        let which = if wanted == 2 { format!("{} (of 2 mandatory parameters) ", i + 1) } else { String::new() };
                        return Err(format!("Expected parameter {which}for option '{}' but found '{value}'", spec.shown()));
                    }
                    values.push(value);
                }
                values = values.into_iter().map(|v| spec.check(v)).collect::<Result<_, _>>()?;
            }
        }
        // Java keeps the options of a group in an object. When an option is given again, all groups begin new objects with the
        // next option that they get, and what their options before had said is forgotten. Without a group, an option can
        // only be given once.
        if self.used.contains(&spec.name) && !spec.is_list() {
            if is_alone(self.out.command, spec) {
                return Err(format!("{shown} should be specified only once"));
            }
            let command = self.out.command;
            self.used.retain(|n| table::find(command, n).is_some_and(|s| is_alone(command, s)));
            self.begun.clear();
        }
        if spec.group != Group::Own && !is_alone(self.out.command, spec) && !self.begun.contains(&spec.group) {
            self.begun.push(spec.group);
            let command = self.out.command;
            let lost = |g: &Given| table::find(command, g.name).is_some_and(|s| s.group == spec.group && s.forgets());
            self.out.forgotten.extend(self.out.given.iter().filter(|g| lost(g)).map(|g| g.name));
            self.out.given.retain(|g| !lost(g));
        }
        self.used.push(spec.name);
        self.out.given.push(Given { name: spec.name, written: written.into(), values });
        Ok(())
    }
}

/// Whether an option is in no group. Commands have those that they share with the main program outside of its groups.
fn is_alone(command: Command, spec: &Spec) -> bool {
    spec.group == Group::Command || (spec.inherited && command != Command::Validate)
}

pub fn is_boolean(text: &str) -> bool {
    text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false")
}

/// Whether Java reads it as a whole number.
pub fn is_number<T: std::str::FromStr>(text: &str) -> bool {
    text.parse::<T>().is_ok()
}
