//! The commands and options that there are.
//!
//! Own texts: what the command line says besides Java's words.

use std::path::Path;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Command {
    #[default]
    Validate,
    Help,
    /// Ours: says which program this is. Java's validator has no such command.
    Version,
    Server,
    Snapshot,
    Fhirpath,
    /// Ours: what is done with packages, `validate packages update`.
    Packages,
    /// A command of Java's that this program does not have.
    Missing(&'static str),
}

/// Options that Java keeps together in an object. If one of them is given twice, it begins a new object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Group {
    /// Those of a command itself.
    Command,
    Engine,
    Instance,
    Watch,
    TxClient,
    Locale,
    Settings,
    Web,
    Debug,
    Proxy,
    Po,
    /// This program has these, and Java does not. The last one counts.
    Own,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Without a value.
    Flag,
    /// Without a value, or `=true` or `=false`.
    Switch,
    /// With or without `true` or `false`.
    MaybeFlag,
    Boolean,
    Text,
    /// Each time adds one.
    Texts,
    /// Each time adds two.
    Pair,
    Int,
    Long,
    /// A file that has to be there.
    Settings,
    /// Ours: a file or folder. In a file of `-config` its name is relative to that.
    Path,
}

#[derive(Debug, PartialEq)]
pub struct Spec {
    pub name: &'static str,
    /// Other names. For some, Java says one of these in its messages.
    pub other: &'static [&'static str],
    /// What Java calls the value.
    pub label: &'static str,
    pub group: Group,
    pub kind: Kind,
    /// Whether the commands have it, too, with the value that is given before them.
    pub inherited: bool,
}

const fn option(name: &'static str, label: &'static str, group: Group, kind: Kind) -> Spec {
    let inherited = matches!(group, Group::TxClient | Group::Locale | Group::Settings | Group::Web | Group::Debug | Group::Proxy);
    Spec { name, other: &[], label, group, kind, inherited }
}

const fn own(name: &'static str, kind: Kind) -> Spec {
    option(name, "", Group::Own, kind)
}

/// What several commands have.
const SHARED: &[Spec] = &[
    Spec { name: "-help", other: &["-h", "-?"], label: "", group: Group::Command, kind: Kind::Switch, inherited: false },
    option("-version", "fhirVersion", Group::Engine, Kind::Text),
    option("-native", "", Group::Engine, Kind::Switch),
    option("-recurse", "", Group::Engine, Kind::Switch),
    option("-clear-tx-cache", "", Group::Engine, Kind::Switch),
    option("-check-references", "", Group::Engine, Kind::Switch),
    option("-no-internal-caching", "", Group::Engine, Kind::Switch),
    option("-disable-default-resource-fetcher", "", Group::Engine, Kind::Switch),
    option("-display-issues-are-warnings", "", Group::Engine, Kind::Switch),
    option("-no-extensible-binding-warnings", "", Group::Engine, Kind::Switch),
    option("-show-times", "", Group::Engine, Kind::Switch),
    option("-do-debug", "", Group::Engine, Kind::Switch),
    option("-sct", "snomedCT", Group::Engine, Kind::Text),
    option("-resolution-context", "resolutionContext", Group::Engine, Kind::Text),
    option("-ai-service", "aiService", Group::Engine, Kind::Text),
    option("-tx", "txServer", Group::Engine, Kind::Text),
    option("-ecosystem", "ecosystem", Group::Engine, Kind::Text),
    option("-txLog", "txLog", Group::Engine, Kind::Text),
    option("-txCache", "txCache", Group::Engine, Kind::Text),
    option("-advisor-file", "advisorFile", Group::Engine, Kind::Text),
    option("-language", "lang", Group::Engine, Kind::Text),
    option("-log", "mapLog", Group::Engine, Kind::Text),
    Spec { name: "-ig", other: &["-defn"], label: "igs", group: Group::Engine, kind: Kind::Texts, inherited: false },
    option("-cert", "certSources", Group::Engine, Kind::Texts),
    option("-matchetype", "matchetypes", Group::Engine, Kind::Texts),
    option("-po", "poFiles", Group::Po, Kind::Texts),
    option("-po-dir", "poDirectory", Group::Po, Kind::Text),
    option("-po-stale-handling", "staleHandling", Group::Po, Kind::Text),
    option("-authorise-non-conformant-tx-servers", "", Group::TxClient, Kind::Switch),
    option("-locale", "locale", Group::Locale, Kind::Text),
    option("-fhir-settings", "fhirSettingsFilePath", Group::Settings, Kind::Settings),
    option("-no-http-access", "", Group::Web, Kind::Flag),
    option("-ssrf-protection-enabled", "ssrfProtectionEnabled", Group::Web, Kind::Boolean),
    option("-debug-log", "debugLog", Group::Debug, Kind::Text),
    option("-trace-log", "traceLog", Group::Debug, Kind::Text),
    option("-proxy", "proxy", Group::Proxy, Kind::Text),
    option("-https-proxy", "httpsProxy", Group::Proxy, Kind::Text),
    option("-auth", "proxyAuth", Group::Proxy, Kind::Text),
    own("-config", Kind::Path),
    own("-package-cache", Kind::Path),
    own("-no-prepared", Kind::Flag),
    own("-store", Kind::Path),
    own("-lock", Kind::Path),
    own("-write-lock", Kind::Path),
    own("-choose-guides", Kind::Flag),
    own("-fetch-guides", Kind::Flag),
    own("-fetch-wait", Kind::Text),
    own("-fetch-waiting", Kind::Text),
    own("-fetch-for-visitor", Kind::Text),
    own("-fetch-for-all", Kind::Text),
    own("-package-size", Kind::Text),
    own("-unpacked-size", Kind::Text),
    own("-package-file-size", Kind::Text),
    own("-store-limit", Kind::Text),
    own("-examples", Kind::Path),
    own("-load", Kind::Text),
    own("-online", Kind::Flag),
    own("-additional-resources", Kind::Path),
    own("-timezone", Kind::Text),
    own("-threads", Kind::Text),
    own("-memory", Kind::Text),
    own("-separate", Kind::Flag),
    #[cfg(feature = "tape")]
    own("-tape-answers", Kind::Path),
    #[cfg(feature = "tape")]
    own("-tape-log", Kind::Path),
    #[cfg(feature = "tape")]
    own("-tape-bodies", Kind::Path),
    #[cfg(feature = "tape")]
    own("-tape-only", Kind::Text),
];

/// How to validate.
const INSTANCE: &[Spec] = &[
    option("-jurisdiction", "jurisdiction", Group::Instance, Kind::Text),
    option("-expansion-parameters", "expansionParameters", Group::Instance, Kind::Text),
    option("-profile", "profiles", Group::Instance, Kind::Texts),
    option("-profiles", "compactProfiles", Group::Instance, Kind::Texts),
    option("-assumeValidRestReferences", "", Group::Instance, Kind::Flag),
    option("-hintAboutNonMustSupport", "", Group::Instance, Kind::Flag),
    option("-want-invariants-in-messages", "", Group::Instance, Kind::Flag),
    option("-no-invariants", "", Group::Instance, Kind::Flag),
    option("-unknown-codesystems-cause-errors", "", Group::Instance, Kind::Flag),
    option("-forPublication", "", Group::Instance, Kind::Flag),
    option("-no_unicode_bidi_control_chars", "", Group::Instance, Kind::Flag),
    option("-verbose", "", Group::Instance, Kind::Flag),
    // Java replaces it by `-verbose` before it reads the arguments, except in the form `-show-message-ids=`.
    option("-show-message-ids", "", Group::Instance, Kind::Flag),
    option("-allow-example-urls", "allowExampleUrls", Group::Instance, Kind::MaybeFlag),
    option("-showReferenceMessages", "", Group::Instance, Kind::Flag),
    option("-security-checks", "", Group::Instance, Kind::Flag),
    option("-no-experimental-content", "", Group::Instance, Kind::Flag),
    option("-tx-routing", "", Group::Instance, Kind::Flag),
    option("-implicit-fhirpath-string-conversions", "", Group::Instance, Kind::Flag),
    option("-fhirpath-types-case-insensitive", "", Group::Instance, Kind::Flag),
    option("-allow-double-quotes-in-fhirpath", "", Group::Instance, Kind::Flag),
    option("-html-output", "htmlOutput", Group::Instance, Kind::Text),
    option("-output-style", "outputStyle", Group::Instance, Kind::Text),
    option("-questionnaire", "questionnaireMode", Group::Instance, Kind::Text),
    option("-level", "level", Group::Instance, Kind::Text),
    option("-best-practice", "bestPracticeLevel", Group::Instance, Kind::Text),
    option("-html-in-markdown", "htmlInMarkdownCheck", Group::Instance, Kind::Text),
    option("-extension", "extensions", Group::Instance, Kind::Texts),
    option("-usage", "usages", Group::Instance, Kind::Texts),
    option("-launch-context", "launchContexts", Group::Instance, Kind::Texts),
    option("-bundle", "bundleValidationRules", Group::Instance, Kind::Pair),
    option("-max-validation-messages", "maxValidationMessages", Group::Instance, Kind::Int),
    option("-validation-timeout", "validationTimeout", Group::Instance, Kind::Long),
    option("-check-display", "checkDisplay", Group::Instance, Kind::Text),
    option("-resource-id-rule", "resourceIdRule", Group::Instance, Kind::Text),
    option("-codesystem-validation-size-limit", "codeSystemValidationSizeLimit", Group::Instance, Kind::Int),
];

const VALIDATE: &[Spec] = &[
    option("-output", "output", Group::Command, Kind::Text),
    option("-watch-mode", "watchMode", Group::Watch, Kind::Text),
    option("-watch-scan-delay", "watchScanDelay", Group::Watch, Kind::Int),
    option("-watch-settle-time", "watchSettleTime", Group::Watch, Kind::Int),
    own("-fail-on-errors", Kind::Flag),
];

const SNAPSHOT: &[Spec] = &[
    option("-output", "output", Group::Command, Kind::Text),
    option("-outputSuffix", "outputSuffix", Group::Command, Kind::Text),
];

const SERVER: &[Spec] = &[
    option("-allowNetworkAccess", "", Group::Command, Kind::Switch),
    option("-txTests", "", Group::Command, Kind::Switch),
    option("-autoLoadPackages", "", Group::Command, Kind::Switch),
    option("-nonce", "nonce", Group::Command, Kind::Text),
    own("-max-request-size", Kind::Text),
    own("-max-response-size", Kind::Text),
    own("-max-connections", Kind::Text),
    own("-max-request-time", Kind::Text),
    own("-max-wait", Kind::Text),
    own("-visitor-requests", Kind::Text),
    own("-follow", Kind::Text),
    own("-refresh-memory", Kind::Text),
    own("-health", Kind::Flag),
    own("-no-admin", Kind::Flag),
    own("-show-memory", Kind::Flag),
];

/// What Java does beside validation that is not part of the first release: the command, the operation of the server, and what it does.
pub const LATER: [(&str, &str, &str); 7] = [
    ("to-version", "/version", "converts a resource to another version of FHIR"),
    ("convert", "/convert", "converts a resource from one format to another, such as JSON to XML"),
    ("narrative", "/narrative", "makes the text of a resource"),
    ("transform", "/transform", "runs a map"),
    ("compile", "/compile", "compiles a map"),
    ("factory", "/testdata", "makes test data"),
    ("txTests", "/txTest", "tests a terminology server"),
];

/// What to say if a command, an operation or an option is asked for that belongs to `LATER`.
pub fn is_later(name: &str) -> Option<String> {
    let plain = name.trim_start_matches('-');
    let (_, _, what) = LATER.iter().find(|(command, path, _)| *command == plain || *path == name)?;
    Some(format!("{name} is not part of the first release of this validator. In Java's validator it {what}"))
}

/// Other commands of Java's validator that this one does not have, and what they do.
pub const MISSING: [(&str, &str); 14] = [
    ("compare", "compares profiles"),
    ("lang-transform", "extracts and puts back translations"),
    ("lang-regen", "makes files with translations anew"),
    ("codegen", "writes Java classes for profiles"),
    ("ig-codegen", "writes Java classes for guides"),
    ("preloadCache", "fills the package cache"),
    ("scan", "validates against all guides that are loaded"),
    ("special", "runs special tasks of HL7"),
    ("spreadsheet", "writes definitions as spreadsheets"),
    ("tests", "runs tests of Java's validator"),
    ("aiTests", "tests AI services"),
    ("install", "puts packages into the package cache"),
    ("client", "sends requests to a server"),
    ("re-package", "makes a package out of others"),
];

pub fn command(name: &str) -> Option<Command> {
    Some(match name {
        "help" => Command::Help,
        "server" => Command::Server,
        "snapshot" => Command::Snapshot,
        "fhirpath" => Command::Fhirpath,
        _ => Command::Missing(LATER.iter().map(|l| l.0).chain(MISSING.iter().map(|m| m.0)).find(|n| *n == name)?),
    })
}

fn tables(command: Command) -> [&'static [Spec]; 3] {
    match command {
        Command::Server => [SERVER, SHARED, INSTANCE],
        Command::Snapshot => [SNAPSHOT, SHARED, &[]],
        Command::Fhirpath | Command::Packages => [&[], SHARED, &[]],
        _ => [VALIDATE, SHARED, INSTANCE],
    }
}

/// The same for `--tx-cache`, `-txcache` and `-txCache`.
fn plain(name: &str) -> String {
    name.trim_start_matches('-').replace(['-', '_'], "").to_lowercase()
}

/// The option with this name, which has to be written as it is: with one dash, and in the same case.
pub fn find(command: Command, name: &str) -> Option<&'static Spec> {
    if name.len() < 2 || !name.starts_with('-') {
        return None;
    }
    tables(command).into_iter().flatten().find(|s| s.name == name || s.other.contains(&name))
}

/// The option of any command that has this name but for its dashes and case.
pub fn meant(name: &str) -> Option<&'static str> {
    let all = [Command::Validate, Command::Server, Command::Snapshot].into_iter().flat_map(tables).flatten();
    let name = plain(name);
    all.map(|s| s.name).find(|n| plain(n) == name)
}

/// The parameters that a command needs, by Java's names.
pub fn required(command: Command) -> &'static [&'static str] {
    match command {
        Command::Fhirpath => &["fhirpath", "source"],
        Command::Server => &["port"],
        Command::Packages => &["task"],
        _ => &[],
    }
}

impl Spec {
    /// The name that Java's messages have.
    pub fn shown(&self) -> &'static str {
        self.other.iter().copied().fold(self.name, |a, b| if b.len() > a.len() { b } else { a })
    }

    pub fn is_list(&self) -> bool {
        matches!(self.kind, Kind::Texts | Kind::Pair) || self.group == Group::Own
    }

    /// Whether a value is lost when Java begins a new object for the group. The others were already used when they were read.
    pub fn forgets(&self) -> bool {
        // JAVA-BUG(options-forgotten): an option that is given a second time begins a new object for its group, and all
        // of the group that was given before is forgotten. Right would be to keep it. Ours says which ones.
        matches!(self.group, Group::Engine | Group::Instance | Group::Watch | Group::Settings | Group::Web)
    }

    /// Refuses what is not of the kind that Java wants. An empty text is no value, which it takes for false.
    pub fn check(&self, value: String) -> Result<String, String> {
        let what = match self.kind {
            Kind::Int if value.parse::<i32>().is_err() => "an int",
            Kind::Long if value.parse::<i64>().is_err() => "a long",
            Kind::Boolean | Kind::MaybeFlag | Kind::Switch if !value.is_empty() && !super::arguments::is_boolean(&value) => "a boolean",
            Kind::Settings if !Path::new(&value).exists() => {
                return Err(format!("Invalid value for option '{}': Cannot find fhir-settings file: {value}", self.name));
            }
            _ => return Ok(value),
        };
        Err(format!("Invalid value for option '{}': '{value}' is not {what}", self.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever adds an option of Java says there what it does on the command line, at the start of a server and in a request.
    #[test]
    fn every_option_of_java_is_compared() {
        let table = include_str!("../../../tests/options/table.tsv");
        let has = |name: &str| table.lines().any(|l| l.split('\t').next() == Some(name));
        let all = [Command::Validate, Command::Server].into_iter().flat_map(tables).flatten();
        let missing: Vec<&str> = all.filter(|s| s.group != Group::Own && !has(s.name)).map(|s| s.name).collect();
        assert!(missing.is_empty(), "not in tests/options/table.tsv: {missing:?}");
    }
}
