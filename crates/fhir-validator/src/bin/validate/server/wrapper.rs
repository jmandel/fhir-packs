//! The operations of validator.fhir.org: files and settings in one JSON object, and messages with Java's names for everything.
//! `hapifhir/org.hl7.fhir.validator-wrapper` is the program behind it, and `ValidationService.validateSources` does its work.
//!
//! Java keeps a validator for each session. Here every request says all that it needs, so a session changes nothing.
//!
//! Own texts: what is wrong with a setting, or why it cannot be had for one request (docs/SERVER.md).

use super::api::{listed, missing, refused, retry_after, unchosen, Api, Refusal, Used};
use super::http::{Body, Request, Response};
use super::query::{self, Parameters};
use crate::engine::{Chosen, Named};
use crate::report::slice_html;
use crate::settings;
use fhir_validator::budget;
use fhir_validator::element::Format;
use fhir_validator::formats;
use fhir_validator::json::{self, escape, Kind, Node};
use fhir_validator::library::editions::utc;
use fhir_validator::library::{is_basic, Place};
use fhir_validator::message::{Severity, ValidationMessage};
use fhir_validator::terminology::model::Coding;
use fhir_validator::tree::{array, with};
use fhir_validator::validator::settings::{Advice, QuestionnaireMode};
use std::collections::hash_map::RandomState;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::hash::{BuildHasher, Hasher};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const JSON: &str = "application/json; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";

/// Java's `VersionUtilities.SUPPORTED_VERSIONS`, without 4.1.0, a draft of R4B that this validator refuses.
const VERSIONS: [&str; 7] = ["1.0.2", "1.4.0", "3.0.2", "4.0.1", "4.3.0", "5.0.0", "6.0.0"];

/// What a context can say that changes nothing in Java's answer either.
const WITHOUT_EFFECT: [&str; 36] = [
    "doNative", "recursive", "doDebug", "canDoNative", "noInternalCaching", "allowDoubleQuotesInFHIRPath", "checkIPSCodes", "langTransform", "map",
    "source", "output", "outputSuffix", "htmlOutput", "txLog", "txCache", "clearTxCache", "mapLog", "fhirpath", "targetVer", "packageName",
    "matchetypes", "options", "sources", "inputs", "modeParams", "mode", "showMessageIds", "showTerminologyRouting", "outputStyle", "srcLang",
    "tgtLang", "fhirSettingsFile", "watchMode", "watchScanDelay", "watchSettleTime", "format",
];

/// What would change the messages, and cannot be had for each request. Some name files, of which a server has none.
const REFUSED: [&str; 10] = [
    "checkReferences", "checkReferencesTo", "resolutionContext", "disableDefaultResourceFetcher", "certSources", "aiService", "locations", "advisorFile",
    "expansionParameters", "launchContexts",
];

const UNKNOWN_FORMAT: &str = "Unable to infer format from file. Please check that your file is in a valid FHIR format.";

/// The code of the international edition, which Java and this server use by default.
const INTERNATIONAL: &str = "900000000000207008";

/// A page says that its guides are old if they could not be brought up to date for so long.
const OLD: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// The text of an answer in the form of FHIR.
fn text_of(outcome: &Node) -> &str {
    outcome.list("issue").first().and_then(|i| i.get("details")).and_then(|d| d.str_at("text")).unwrap_or_default()
}

fn presets() -> &'static Node {
    static ALL: LazyLock<Node> = LazyLock::new(|| json::parse(include_str!("../../../../resources/presets.json")).unwrap_or_else(|_| array(Vec::new())));
    &ALL
}

/// Settings of a preset that this server has the guides for.
fn preset<'a>(api: &Api, key: &str) -> Option<&'a Node> {
    let one = presets().as_array()?.iter().find(|p| p.str_at("key") == Some(key))?;
    let context = one.get("validationContext")?;
    let fhir = context.str_at("sv")?;
    let has_guides = context.list("igs").iter().filter_map(Node::as_str).all(|g| api.engine.has_guide(g, fhir));
    (api.engine.has_version(fhir) && has_guides).then_some(one)
}

/// What a request says beside its files.
struct Wishes {
    parameters: Parameters,
    /// Names of what was asked for and is not done, though nothing is wrong with the messages.
    ignored: Vec<String>,
    show_times: bool,
}

fn is_empty(value: &Node) -> bool {
    match value.primitive_text() {
        Some(text) => matches!(text, "" | "false" | "null"),
        None => value.as_array().map_or(value.as_object().is_none_or(|o| o.props.is_empty()), <[Node]>::is_empty),
    }
}

fn texts(name: &str, value: &Node) -> Result<Vec<String>, String> {
    let one = |n: &Node| n.as_str().map(str::to_string).ok_or_else(|| format!("{name}: expected a list of strings"));
    value.as_array().ok_or_else(|| format!("{name}: expected a list of strings"))?.iter().map(one).collect()
}

fn advice(name: &str, text: &str) -> Result<Advice, String> {
    Ok(match text.to_lowercase().as_str() {
        "ignore" | "none" => Advice::Ignore,
        "hint" => Advice::Hint,
        "warning" => Advice::Warning,
        "error" => Advice::Error,
        _ => return Err(format!("{name}: unknown value '{text}'")),
    })
}

/// Reads `validationContext`. The names are those of Java's class; what it does not say is as in Java.
fn wishes(api: &Api, context: &Node) -> Result<Wishes, String> {
    let settings = api.engine.settings_of_request();
    let mut w = Wishes { parameters: Parameters { settings, ..Parameters::default() }, ignored: Vec::new(), show_times: false };
    let p = &mut w.parameters;
    let s = &mut p.settings;
    // Java takes these two from the preset, if there is one.
    let base = context.str_at("baseEngine").and_then(|key| preset(api, key)).and_then(|p| p.get("validationContext"));
    for property in context.as_object().iter().flat_map(|o| &o.props) {
        let (name, value) = (property.name.as_str(), &property.value);
        if matches!(value.kind, Kind::Null) {
            if name == "txServer" {
                // In Java, that is no terminology server for this request.
                w.ignored.push(name.into());
            }
            continue;
        }
        let text = value.primitive_text().unwrap_or_default();
        let is_set = || match text {
            t if t.eq_ignore_ascii_case("true") => Ok(true),
            t if t.eq_ignore_ascii_case("false") => Ok(false),
            _ => Err(format!("{name}: expected true or false")),
        };
        match name {
            "assumeValidRestReferences" => s.assume_valid_rest_references = is_set()?,
            "hintAboutNonMustSupport" => s.hint_about_unsupported = is_set()?,
            "showMessagesFromReferences" => s.show_messages_from_references = is_set()?,
            "noExtensibleBindingMessages" => s.no_extensible_warnings = is_set()?,
            "noUnicodeBiDiControlChars" => s.no_bidi_characters = is_set()?,
            "noInvariants" => s.no_invariants = is_set()?,
            "displayWarnings" => s.terminology.display_warnings = is_set()?,
            "wantInvariantsInMessages" => s.want_invariant_in_message = is_set()?,
            "doImplicitFHIRPathStringConversion" => s.implicit_string_conversion = is_set()?,
            "fhirPathTypesCaseInsensitive" => s.types_ignore_case = is_set()?,
            "securityChecks" => s.security_checks = is_set()?,
            "crumbTrails" => s.crumb_trails = is_set()?,
            "forPublication" => s.for_publication = is_set()?,
            "allowExampleUrls" => s.allow_examples = is_set()?,
            "unknownCodeSystemsCauseErrors" => s.unknown_systems_are_errors = is_set()?,
            "noExperimentalContent" => s.no_experimental_content = is_set()?,
            "showTimes" => w.show_times = is_set()?,
            "htmlInMarkdownCheck" => s.html_in_markdown = advice(name, text)?,
            "bestPracticeLevel" => s.best_practice = advice(name, text)?,
            "questionnaire" => {
                s.questionnaire_mode = match text.to_lowercase().as_str() {
                    "none" => QuestionnaireMode::Off,
                    "check" => QuestionnaireMode::Check,
                    "required" => QuestionnaireMode::Required,
                    _ => return Err(format!("{name}: unknown value '{text}'")),
                }
            }
            "level" => {
                s.level = match text.to_lowercase().as_str() {
                    l @ ("hints" | "warnings" | "errors") => settings::level(l),
                    _ => return Err(format!("{name}: unknown value '{text}'")),
                }
            }
            "jurisdiction" => s.jurisdiction = text.split_once('#').map(|(system, code)| Coding::new(Some(system), None, Some(code))),
            "lang" => s.language = Some(text.into()).filter(|t: &String| !t.is_empty()),
            "extensions" => {
                for domain in texts(name, value)? {
                    match domain.as_str() {
                        "any" => s.any_extensions_allowed = true,
                        _ => s.extension_domains.push(domain),
                    }
                }
            }
            "usages" => s.usage_contexts = texts(name, value)?.iter().map(|t| settings::usage(t)).collect::<Result<_, _>>()?,
            "bundleValidationRules" => {
                for rule in value.as_array().ok_or("bundleValidationRules: expected a list")? {
                    let get = |part| rule.str_at(part).map(str::to_string).ok_or_else(|| format!("bundleValidationRules: a rule without '{part}'"));
                    s.bundle_rules.push((get("rule")?, get("profile")?));
                }
            }
            "profiles" => p.profiles = texts(name, value)?,
            "igs" if base.is_none() => p.guides = texts(name, value)?,
            "sv" if base.is_none() => p.fhir = Some(query::fhir_version(text)?),
            "igs" | "sv" | "baseEngine" => {}
            "snomedCT" if matches!(text, "" | "intl" | INTERNATIONAL) => {}
            "snomedCT" => return Err(format!("snomedCT: this server only has the edition {INTERNATIONAL}")),
            "txServer" if text == "n/a" => return Err("txServer: this server cannot leave out the terminology server for one request".into()),
            "locale" if text.is_empty() || text.to_lowercase().starts_with("en") => {}
            _ if is_empty(value) || WITHOUT_EFFECT.contains(&name) => {}
            _ if REFUSED.contains(&name) => return Err(format!("{name}: this server does not support it")),
            // Another server for codes, another language for the messages, and names that Java does not know.
            _ => w.ignored.push(name.into()),
        }
    }
    if let Some(base) = base {
        p.fhir = base.str_at("sv").map(str::to_string);
        p.guides = base.list("igs").iter().filter_map(Node::as_str).map(str::to_string).collect();
    }
    if let Some(asked) = p.fhir.as_ref().filter(|v| !api.engine.has_version(v)) {
        return Err(format!("sv: this server does not have FHIR {asked}"));
    }
    if !api.engine.chooses() {
        // The packages are the same for everybody then.
        if !p.guides.is_empty() {
            return Err("igs: this server has the same guides for all requests".into());
        }
        p.fhir = None;
    }
    Ok(w)
}

struct File<'a> {
    name: &'a str,
    content: &'a str,
    /// The usual extension, which is how Java names formats. It finds out what is not said.
    kind: Option<&'a str>,
}

fn format_of(kind: &str) -> Option<Format> {
    Some(match kind {
        "json" => Format::Json,
        "xml" => Format::Xml,
        "ttl" => Format::Turtle,
        "hl7" => Format::VerticalBar,
        "shc" => Format::HealthCard,
        "shl" => Format::HealthLink,
        "fml" => Format::Fml,
        "ndjson" => Format::NdJson,
        "txt" => Format::Text,
        _ => return None,
    })
}

fn files(request: &Node) -> Result<Vec<File<'_>>, &'static str> {
    let all = request.list("filesToValidate");
    if all.is_empty() {
        return Err("No files for validation provided in request."); // Java's text: of validator.fhir.org
    }
    let read = |n: &'_ Node| {
        let kind = n.str_at("fileType").map(|k| format_of(k).map(|_| ())).unwrap_or(Some(()));
        kind.and(n.str_at("fileName").filter(|name| !name.is_empty())).and(n.str_at("fileContent")).map(|_| ())
    };
    if all.iter().any(|n| read(n).is_none()) {
        return Err("Improperly formatted file content!"); // Java's text: of validator.fhir.org
    }
    let file = |n| File { name: Node::str_at(n, "fileName").unwrap_or_default(), content: Node::str_at(n, "fileContent").unwrap_or_default(), kind: Node::str_at(n, "fileType") };
    Ok(all.iter().map(file).collect())
}

/// What a session is called: nobody can guess it, but it opens nothing.
fn new_session() -> String {
    let part = || RandomState::new().build_hasher().finish();
    let (a, b) = (part(), part());
    format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}", a >> 32, a >> 16 & 0xffff, a & 0xfff, b >> 48 & 0x3fff | 0x8000, b & 0xffff_ffff_ffff)
}

fn text(name: &str, value: &str, out: &mut String) {
    let _ = write!(out, "\"{name}\":\"{}\",", escape(value));
}

/// A message with the fields of Java's class, as Gson writes them: what is null is left out. Not there are `ruleDate`, `txLink` and
/// `diagnostics`, which nothing here knows.
fn write_message(m: &ValidationMessage, out: &mut String) {
    budget::look();
    out.push('{');
    // Java makes this one with only its text.
    let is_bare = m.text == UNKNOWN_FORMAT;
    if !is_bare {
        text("source", m.source(), out);
    }
    if let Some(server) = &m.server {
        text("server", server, out);
    }
    let _ = write!(out, "\"line\":{},\"col\":{},", m.line, m.col);
    if let Some(location) = &m.location {
        text("location", location, out);
    }
    text("message", &m.text, out);
    if let Some(id) = &m.message_id {
        text("messageId", id, out);
    }
    text("type", &m.code.replace('-', "").to_uppercase(), out);
    text("level", &m.severity.code().to_uppercase(), out);
    if !is_bare {
        text("html", &m.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"), out);
    }
    if m.slicing_hint {
        text("sliceHtml", &slice_html(m), out);
    }
    let _ = write!(out, "\"slicingHint\":{},\"signpost\":{},\"criticalSignpost\":{},\"matched\":false,\"ignorableError\":{},", m.slicing_hint, m.signpost, m.critical, m.ignorable);
    if let Some(id) = &m.invariant {
        text("invId", id, out);
    }
    if !m.slice_info.is_empty() {
        out.push_str("\"sliceInfo\":[");
        for (i, m) in m.slice_info.iter().enumerate() {
            out.push_str(if i > 0 { "," } else { "" });
            write_message(m, out);
        }
        out.push_str("],");
    }
    if let Some(context) = &m.context {
        text("validationContext", context, out);
    }
    out.push_str("\"count\":0}");
}

/// The answer, made as the files are done.
#[derive(Default)]
struct Answer {
    body: Body,
    files: usize,
    times: String,
}

impl Answer {
    fn add(&mut self, name: &str, content: &str, kind: Option<&str>, messages: Vec<ValidationMessage>) {
        let mut out = String::from(if self.files == 0 { "{\"outcomes\":[" } else { "," });
        self.files += 1;
        out.push_str("{\"fileInfo\":{");
        text("fileName", name, &mut out);
        if let Some(kind) = kind {
            text("fileType", kind, &mut out);
        }
        self.body.push(out.as_bytes());
        self.body.push(b"\"fileContent\":\"");
        self.body.push(escape(content).as_bytes());
        self.body.push(b"\"},\"issues\":[");
        for (i, m) in messages.into_iter().enumerate() {
            let mut out = String::from(if i > 0 { "," } else { "" });
            write_message(&m, &mut out);
            self.body.push(out.as_bytes());
        }
        self.body.push(b"]}");
    }

    fn end(mut self, session: &str) -> Body {
        let times = self.times.trim_end_matches(',');
        self.body.push(format!("],\"sessionId\":\"{}\",\"validationTimes\":{{{times}}}}}", escape(session)).as_bytes());
        self.body
    }
}

fn plain(status: u16, text: &str) -> Response {
    Response::new(status, TEXT, text)
}

impl Api {
    /// `/versions`, `/validator/version` and `/validator/presets`.
    pub(super) fn versions(&self) -> Response {
        let all: Vec<String> = VERSIONS.iter().filter(|v| self.engine.has_version(v)).map(|v| format!("\"{v}\"")).collect();
        Response::new(200, JSON, format!("{{\"versions\":[{}]}}", all.join(",")))
    }

    pub(super) fn own_version(&self) -> Response {
        Response::new(200, JSON, concat!("{\"validatorWrapperVersion\":\"", env!("CARGO_PKG_VERSION"), "\",\"validatorVersion\":\"7.0.10\"}"))
    }

    pub(super) fn presets(&self) -> Response {
        let all = presets().as_array().unwrap_or_default().iter();
        let all: Vec<String> = all.filter(|p| p.str_at("key").is_some_and(|k| preset(self, k).is_some())).map(Node::to_string).collect();
        Response::new(200, JSON, format!("[{}]", all.join(",")))
    }

    /// The guides of the library, with the names of the profiles in their newest versions, and those that can be fetched. A
    /// page asks for it once.
    pub(super) fn guides(&self, r: &Request) -> Result<Response, Refusal> {
        let stock = self.engine.stock();
        let state = stock.map(|s| s.now());
        let library = state.as_ref().map(|s| s.library());
        let digest = state.as_ref().map_or("", |s| &s.digest);
        let refreshed = state.as_ref().and_then(|s| s.refreshed);
        let is_old = stock.and_then(|s| s.failing_since()).is_some_and(|t| t.elapsed().is_ok_and(|d| d > OLD));
        let others = library.and_then(|l| l.directory()).map_or(0, |d| d.packages().len());
        let (tag, once_more) = (format!("\"{digest}-{}-{others}{}\"", refreshed.map_or(String::new(), utc), if is_old { "-old" } else { "" }), "max-age=0, must-revalidate");
        if library.is_some() && r.header("If-None-Match").is_some_and(|known| known.contains(&tag)) {
            return Ok(Response::new(304, JSON, "").with("ETag", tag).with("Cache-Control", once_more));
        }
        let guides = library.map_or(Ok(&[][..]), |l| l.guides());
        let guides = guides.map_err(|e| refused(500, e))?;
        let text = |t: &str| format!("\"{}\"", escape(t));
        let list = |all: &mut dyn Iterator<Item = String>| all.collect::<Vec<_>>().join(",");
        let mut body = format!("{{\"lock\":{}", text(digest));
        if let Some(time) = refreshed {
            let _ = write!(body, ",\"refreshed\":{}", text(&utc(time)));
        }
        if is_old {
            body.push_str(",\"old\":true");
        }
        if let Some(name) = self.engine.terminology_name() {
            let _ = write!(body, ",\"terminology\":{}", text(name));
        }
        body.push_str(",\"guides\":[");
        for (i, g) in guides.iter().enumerate() {
            let versions = list(&mut g.versions.iter().map(|v| text(v)));
            let profiles = list(&mut g.profiles.iter().map(|p| format!("[{},{},{}]", text(&p.of), text(&p.title), text(&p.url))));
            let comma = if i == 0 { "" } else { "," };
            let _ = write!(body, "{comma}{{\"id\":{},\"title\":{},\"versions\":[{versions}],\"profiles\":[{profiles}]}}", text(&g.id), text(&g.title));
        }
        // Of these only the names are known, and the newest version.
        let known: BTreeSet<&str> = guides.iter().map(|g| g.id.as_str()).collect();
        let more = library.and_then(|l| l.directory()).into_iter().flat_map(|d| d.packages());
        let more = more.filter(|p| p.canonical.is_some() && !is_basic(&p.id) && !known.contains(p.id.as_str()) && self.engine.has_version(&p.fhir));
        let more = list(&mut more.map(|p| format!("[{},{}]", text(&p.id), text(&p.version))));
        let _ = write!(body, "],\"more\":[{more}]}}");
        Ok(Response::new(200, JSON, body).with("ETag", tag).with("Cache-Control", once_more))
    }

    pub(super) fn validate_files(&self, r: &Request, place: &Place) -> Result<Response, Refusal> {
        let request = match json::parse_object_as_content(&fhir_validator::utf8::decode(&r.body)) {
            Ok(request) => request,
            Err(e) => return Ok(plain(400, &format!("The request is not JSON: {e}"))),
        };
        let files = match files(&request) {
            Ok(files) => files,
            Err(e) => return Ok(plain(400, e)),
        };
        if let Some(name) = ["validationEngineParameters", "instanceValidatorParameters", "expansionParameters"].iter().find(|n| request.get(n).is_some_and(|v| !is_empty(v))) {
            return Ok(plain(400, &format!("{name}: this server only reads validationContext")));
        }
        let empty = with(&[]);
        let context = request.get("validationContext").or_else(|| request.get("cliContext")).unwrap_or(&empty);
        let wishes = match wishes(self, context) {
            Ok(wishes) => wishes,
            Err(e) => return Ok(plain(400, &e)),
        };
        let mut used = Used::default();
        let mut answer = Answer::default();
        for file in &files {
            if let Err(Refusal(status, node, after)) = self.validate_file(r, file, &wishes, &mut answer, &mut used, place) {
                let mut response = plain(status, &format!("{}: {}", file.name, text_of(&node)));
                response.headers.extend(after.map(retry_after));
                return Ok(used.describe(response));
            }
        }
        budget::for_answer();
        let session = request.str_at("sessionId").filter(|s| !s.is_empty()).map_or_else(new_session, str::to_string);
        let mut response = used.describe(Response::new(200, JSON, answer.end(&session)));
        if !wishes.ignored.is_empty() {
            response = response.with("X-Validator-Ignored", listed(&wishes.ignored));
        }
        Ok(response)
    }

    fn validate_file(&self, r: &Request, file: &File, wishes: &Wishes, answer: &mut Answer, used: &mut Used, place: &Place) -> Result<(), Refusal> {
        let start = Instant::now();
        let p = &wishes.parameters;
        let bytes = file.content.as_bytes();
        let format = match file.kind.and_then(format_of) {
            Some(format) => Some(format),
            None => {
                let plain = self.engine.plain(place).map_err(|e| refused(500, e))?;
                formats::detect(&plain.world.context, bytes, file.name, false, &*self.engine.web())
            }
        };
        let Some(format) = format else {
            answer.add(file.name, file.content, None, vec![ValidationMessage::new(Severity::Fatal, "exception", (0, 0), None, UNKNOWN_FORMAT.into())]);
            return Ok(());
        };
        let mut wanted = self.engine.wanted(&p.settings, &[Named::Definitions(&p.profiles), Named::Content(bytes, format)]);
        (wanted.guides, wanted.fhir) = (p.guides.clone(), p.fhir.clone());
        let wanted = self.asked_by(r, wanted)?;
        let status = if wanted.guides.is_empty() { 500 } else { 400 };
        let (mut chosen, validator) = self.prepare(wanted, p.settings.clone(), place).map_err(|e| unchosen(e, |e| refused(status, e)))?;
        let reading = chosen.reading.take();
        let context = validator.context.clone();
        let validate = move |chosen: &Chosen| {
            let profiles = self.profiles(chosen, &validator, &p.profiles)?;
            validator.validate_parts(reading, bytes, format, &profiles).map_err(|e| match e.strip_prefix("exception: ") {
                Some(text) => refused(500, text),
                None => missing(&e),
            })
        };
        // The validator is gone after that, as an answer can be large as well.
        let result = validate(&chosen);
        used.add(&chosen, Some(&context));
        let (mut general, parts) = result?;
        if parts.is_empty() {
            general.retain(|m| m.severity <= p.settings.level);
            answer.add(file.name, file.content, file.kind, general);
            return Ok(());
        }
        // Java names the parts of what consists of others. One that is the content as it was sent has the name of the file.
        let is_whole = parts.len() == 1 && format != Format::HealthLink;
        for part in parts {
            // Java loses the messages that are about no part.
            let mut messages = std::mem::take(&mut general);
            messages.extend(part.messages);
            messages.retain(|m| m.severity <= p.settings.level);
            let name = if is_whole { file.name.to_string() } else { format!("{}.{}", part.name, part.extension) };
            answer.add(&name, &fhir_validator::utf8::decode(&part.content), Some(part.extension), messages);
        }
        if wishes.show_times {
            let _ = write!(answer.times, "\"{}\":{{\"overall\":{}}},", escape(file.name), start.elapsed().as_nanos());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_settings_are_all_known() {
        let all = presets().as_array().unwrap();
        assert!(all.len() > 4 && all.iter().all(|p| p.str_at("key").is_some() && p.get("validationContext").and_then(|c| c.str_at("sv")).is_some()));
        // What is described is what is read: a name is honoured, has no effect, or is refused.
        let described = json::parse(super::super::docs::openapi()).unwrap();
        let mut node = &described;
        for part in ["paths", "/validate", "post", "requestBody", "content", "application/json", "schema", "properties", "validationContext", "properties"] {
            node = node.get(part).unwrap_or_else(|| panic!("no {part}"));
        }
        let source = include_str!("wrapper.rs");
        let read = &source[source.find("fn wishes").unwrap()..source.find("struct File").unwrap()];
        for p in &node.as_object().unwrap().props {
            assert!(read.contains(&format!("\"{}\"", p.name)), "{} is described and not read", p.name);
            assert!(!WITHOUT_EFFECT.contains(&p.name.as_str()) && !REFUSED.contains(&p.name.as_str()), "{}", p.name);
        }
        assert!(WITHOUT_EFFECT.iter().all(|n| !REFUSED.contains(n)));
    }

    #[test]
    fn sessions_have_names_of_the_usual_form() {
        let (a, b) = (new_session(), new_session());
        let parts: Vec<usize> = a.split('-').map(str::len).collect();
        assert!(parts == [8, 4, 4, 4, 12] && a != b && a.as_bytes()[14] == b'4' && b"89ab".contains(&a.as_bytes()[19]), "{a}");
    }
}
