//! Keys and stored answers of Java's `TerminologyCache`.
//!
//! An answer is found by the exact text of the question, as Java composes it, so that a question
//! Java would not have asked is never answered with something similar.

use crate::json::{self, Node};
use crate::compose::compose;
use crate::terminology::java::{escape_json, split, JavaSet};
use crate::terminology::model::{object, set, string, CodeableConcept, Coding, ValueSet};
use crate::terminology::options::ValidationOptions;
use crate::terminology::result::{
    issues_of, severity, Definition, ErrorClass, ExpansionOutcome, ValidationResult,
};
use std::collections::HashMap;
use std::sync::Arc;

const MARKER: &str =
    "-------------------------------------------------------------------------------------";
const BREAK: &str = "####";
const NO_SYSTEM: &str = "all-systems";
/// Value sets with more codes than this are represented by their URL alone.
const LARGE: usize = 1000;

/// A question: which cache file holds the answer, and the text that identifies it there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Token {
    pub name: String,
    pub request: String,
}

impl Token {
    fn new(name: Option<String>, request: String) -> Token {
        Token { name: name.unwrap_or_else(|| "null".into()), request: normalize(&request) }
    }
}

/// Keys ignore line ending style and surrounding white space.
fn normalize(request: &str) -> String {
    request.trim_matches(|c| c <= ' ').replace("\r\n", "\n").replace('\r', "\n")
}

/// The cache file for a code system.
pub fn system_name(system: &str) -> String {
    let (base, version) = match system.rsplit_once('|') {
        Some((b, v)) => (b, Some(v)),
        None => (system, None),
    };
    let after = |prefix: &str| base.strip_prefix(prefix);
    let name = match base {
        "http://snomed.info/sct" => "snomed".to_string(),
        "http://www.nlm.nih.gov/research/umls/rxnorm" => "rxnorm".into(),
        "http://loinc.org" => "loinc".into(),
        "http://unitsofmeasure.org" => "ucum".into(),
        "urn:iso:std:iso:11073:10101" => "11073".into(),
        "urn:ietf:bcp:47" => "lang".into(),
        "urn:ietf:bcp:13" => "mimetypes".into(),
        "http://dicom.nema.org/resources/ontology/DCM" => "dicom".into(),
        _ => {
            if let Some(tail) = after("http://hl7.org/fhir/sid/")
                .or_else(|| after("http://terminology.hl7.org/CodeSystem/"))
                .or_else(|| after("http://hl7.org/fhir/"))
            {
                tail.replace('/', "")
            } else if let Some(tail) = after("urn:iso:std:iso:") {
                format!("iso{}", tail.replace(':', ""))
            } else {
                base.replace(['/', ':'], "_").replace(['?', '#'], "X")
            }
        }
    };
    match version {
        Some(v) => {
            let v = v.strip_prefix("http://snomed.info/sct/").unwrap_or(v);
            format!("{name}_{}", v.replace([':', '/', '\\', '?', '$', '*', '#', '%'], ""))
        }
        None => name,
    }
}

/// Answers about more than one system go in a common file.
struct Name(Option<String>);

impl Name {
    fn see(&mut self, system: &str) {
        let name = system_name(system);
        self.0 = Some(match &self.0 {
            Some(old) if *old != name => NO_SYSTEM.to_string(),
            _ => name,
        });
    }

    fn see_value_set(&mut self, vs: Option<&ValueSet>) {
        let Some(vs) = vs else { return };
        for i in vs.includes().iter().chain(vs.excludes()) {
            if let Some(s) = &i.system {
                self.see(s);
            }
        }
        for c in vs.contains() {
            if let Some(s) = &c.system {
                self.see(s);
            }
        }
    }
}

/// The parts of a value set that decide what is in it.
fn essence(vs: &ValueSet) -> Node {
    let mut n = object([("resourceType", string("ValueSet"))]);
    if let Some(c) = vs.node.get("compose") {
        set(&mut n, "compose", c.clone());
    }
    if let Some(e) = vs.node.get("expansion") {
        let mut expansion = object([]);
        for name in ["parameter", "contains"] {
            if let Some(list) = e.get(name) {
                set(&mut expansion, name, list.clone());
            }
        }
        set(&mut n, "expansion", expansion);
    }
    n
}

fn is_large(vs: &ValueSet) -> bool {
    vs.contains().len() > LARGE || vs.includes().first().is_some_and(|i| i.concepts.len() > LARGE)
}

fn value_set_json(vs: &ValueSet) -> String {
    // Java writes the URL of the essence, which has none.
    if is_large(vs) { "null".into() } else { compose(&essence(vs), "ValueSet") }
}

/// The value set's URL and version as members of the request.
fn identity(url: &str, version: Option<&str>) -> String {
    let mut out = format!(", \"url\": \"{}\"", escape_json(url));
    if let Some(v) = version {
        out.push_str(&format!(", \"version\": \"{}\"", escape_json(v)));
    }
    out
}

/// The token for validating a coding. `path` is part of the question because it is in the answer;
/// `parameters` is the composed expansion parameters.
pub fn coding_token(
    options: &ValidationOptions,
    code: &Coding,
    vs: Option<&ValueSet>,
    parameters: &str,
    path: &str,
) -> Token {
    let mut name = Name(None);
    name.see(code.system.as_deref().unwrap_or(NO_SYSTEM));
    name.see_value_set(vs);
    let set = match vs {
        Some(vs) if vs.meta.url.is_some() => identity(vs.url(), vs.meta.version.as_deref()),
        Some(vs) if options.value_set_as_url => {
            let whole = if is_large(vs) { "null".into() } else { compose(&vs.node, "ValueSet") };
            format!(", \"valueSet\" :{whole}")
        }
        Some(vs) => format!(", \"valueSet\" :{}", value_set_json(vs)),
        None => ", \"valueSet\" :null".into(),
    };
    let path = match path {
        "Coding" => String::new(),
        p => format!(", \"path\": \"{}\"", escape_json(p)),
    };
    let code = compose(&code.to_node(), "Coding");
    let options = options.to_json();
    let request = format!("{{\"code\" : {code}{set}, {options}{path}, \"profile\": {parameters}}}");
    Token::new(name.0, request)
}

pub fn concept_token(
    options: &ValidationOptions,
    code: &CodeableConcept,
    vs: Option<&ValueSet>,
    parameters: &str,
) -> Token {
    let mut name = Name(None);
    for s in code.codings.iter().filter_map(|c| c.system.as_deref()) {
        name.see(s);
    }
    name.see_value_set(vs);
    let set = match vs {
        // Unlike a coding's, this needs a version to go by URL.
        Some(vs) if vs.meta.url.is_some() && vs.meta.version.is_some() => {
            identity(vs.url(), vs.meta.version.as_deref())
        }
        Some(vs) => format!(", \"valueSet\" :{}", value_set_json(vs)),
        None => String::new(),
    };
    let code = compose(&code.to_node(), "CodeableConcept");
    let options = options.to_json();
    Token::new(name.0, format!("{{\"code\" : {code}{set}, {options}, \"profile\": {parameters}}}"))
}

fn expansion_parameters(parameters: Option<&str>) -> String {
    parameters.map(|p| format!(", \"parameters\" : {p}")).unwrap_or_default()
}

pub fn expansion_token(
    vs: &ValueSet,
    hierarchical: bool,
    language: Option<&str>,
    parameters: Option<&str>,
) -> Token {
    let mut name = Name(None);
    name.see_value_set(Some(vs));
    let language = language.map(|l| format!(", \"language\": \"{l}\"")).unwrap_or_default();
    let set = match (&vs.meta.url, &vs.meta.version) {
        (Some(u), Some(v)) => identity(u, Some(v)),
        _ => format!(", \"valueSet\" :{}", value_set_json(vs)),
    };
    let parameters = expansion_parameters(parameters);
    Token::new(name.0, format!("{{\"hierarchical\" : {hierarchical}{language}{set}{parameters}}}"))
}

pub fn expansion_by_url_token(
    url: &str,
    hierarchical: bool,
    language: Option<&str>,
    parameters: Option<&str>,
) -> Token {
    let language = language.map(|l| format!(", \"language\": \"{l}\"")).unwrap_or_default();
    let parameters = expansion_parameters(parameters);
    let set = identity(url, None);
    Token::new(None, format!("{{\"hierarchical\" : {hierarchical}{language}{set}{parameters}}}"))
}

pub fn subsumes_token(
    options: &ValidationOptions,
    parent: &Coding,
    child: &Coding,
    parameters: &str,
) -> Token {
    let mut name = Name(None);
    for s in [parent, child].into_iter().filter_map(|c| c.system.as_deref()) {
        name.see(s);
    }
    let (parent, child) = (compose(&parent.to_node(), "Coding"), compose(&child.to_node(), "Coding"));
    let options = options.to_json();
    let request = format!(
        "{{\"op\": \"subsumes\", \"parent\" : {parent}, \"child\" :{child}, {options}, \
         \"profile\": {parameters}}}"
    );
    Token::new(name.0, request)
}

/// `properties` must be sorted.
pub fn lookup_token(system: &str, version: Option<&str>, code: &str, properties: &[&str]) -> Token {
    let mut name = Name(None);
    name.see(system);
    let quote = |s: &str| format!("\"{}\"", escape_json(s));
    let request = format!(
        "{{\"op\": \"lookup-properties\", \"system\" : {}, \"version\" : {}, \"code\" : {}, \
         \"properties\" : [{}]}}",
        quote(system),
        version.map_or("null".into(), quote),
        quote(code),
        properties.iter().map(|p| quote(p)).collect::<Vec<_>>().join(", ")
    );
    Token::new(name.0, request)
}

/// The values of a concept's properties, by property code.
pub type Properties = Vec<(String, Vec<String>)>;

/// A stored answer.
#[derive(Debug, Clone)]
pub enum Answer {
    Validation(Arc<ValidationResult>),
    Expansion(Arc<ExpansionOutcome>),
    Subsumes(bool),
    /// `None` if the code is not known.
    Properties(Option<Properties>),
}

impl Answer {
    /// Whether both say the same.
    pub(super) fn is_same(&self, other: &Answer) -> bool {
        match (self, other) {
            (Answer::Validation(a), Answer::Validation(b)) => Arc::ptr_eq(a, b) || a == b,
            (Answer::Expansion(a), Answer::Expansion(b)) => Arc::ptr_eq(a, b) || a.is_same(b),
            (Answer::Subsumes(a), Answer::Subsumes(b)) => a == b,
            (Answer::Properties(a), Answer::Properties(b)) => a == b,
            _ => false,
        }
    }

    fn error_class(&self) -> Option<ErrorClass> {
        match self {
            Answer::Validation(v) => v.error_class,
            Answer::Expansion(e) => e.error_class,
            _ => None,
        }
    }
}

pub type Answers = HashMap<Token, Answer>;

/// The entries of a cache file as request and answer text.
pub fn entries(source: &str) -> impl Iterator<Item = (&str, &str)> {
    // Text before the first marker and after the last is not an entry.
    let mut segments: Vec<&str> = Vec::new();
    let mut start = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == MARKER {
            segments.extend(start.map(|s: usize| &source[s..offset]));
            start = Some(offset + line.len());
        }
        offset += line.len();
    }
    segments.into_iter().filter_map(|s| s.split_once(BREAK))
}

/// Reads a cache file. `name` is its file name without the extension.
pub fn read_answers(name: &str, source: &str, into: &mut Answers) -> Result<(), String> {
    for (request, answer) in entries(source) {
        let parsed = read_answer(answer.trim())
            .map_err(|e| format!("{name}: {e} in the answer to {}", request.trim()))?;
        use ErrorClass::*;
        // Java does not trust a stored failure to answer.
        if matches!(parsed.error_class(), Some(ServerError | NoService | InternalError)) {
            continue;
        }
        into.insert(Token { name: name.to_string(), request: normalize(request) }, parsed);
    }
    Ok(())
}

fn read_answer(text: &str) -> Result<Answer, String> {
    let (kind, body) = text.split_once(':').ok_or("no answer")?;
    // Expansions have an unquoted host name.
    let o = json::parse_lenient(body.trim(), 0)?;
    let text = |name: &str| {
        o.get(name).and_then(Node::primitive_text).filter(|s| !s.is_empty()).map(str::to_string)
    };
    let class = text("class");
    let class = match &class {
        Some(c) => Some(ErrorClass::from_name(c).ok_or_else(|| format!("unknown class {c}"))?),
        None => None,
    };
    Ok(match kind {
        "v" => {
            let level = match text("severity") {
                Some(s) => Some(severity(&s).ok_or_else(|| format!("unknown severity {s}"))?),
                None => None,
            };
            let mut r = ValidationResult {
                definition: Some(Definition {
                    code: text("code"),
                    display: text("display"),
                    definition: text("definition"),
                }),
                preferred_display: text("display"),
                system: text("system"),
                version: text("version"),
                severity: level,
                error_class: class,
                diagnostics: text("diagnostics"),
                issues: o.get("issues").map_or(Ok(Vec::new()), issues_of)?,
                unknown_systems: text("unknown-systems")
                    .map(|s| split(&s, ',').into_iter().map(str::trim).collect::<JavaSet>()),
                server: text("server"),
                ..Default::default()
            };
            r.set_message(text("error"));
            r.set_status(text("inactive").as_deref() == Some("true"), text("status"));
            Answer::Validation(Arc::new(r))
        }
        "e" => {
            let vs = o.get("valueSet");
            let error = text("error");
            Answer::Expansion(Arc::new(ExpansionOutcome {
                value_set: vs.map(|n| Arc::new(ValueSet::from_node(Arc::new(n.clone()), None))),
                all_errors: error.iter().cloned().collect(),
                error,
                error_class: Some(class.unwrap_or(ErrorClass::Unknown)),
                from_server: o.get("from-server").is_some(),
                source: text("source"),
                ..Default::default()
            }))
        }
        "s" => Answer::Subsumes(text("result").as_deref() == Some("true")),
        "p" if o.get("unknown").is_some() => Answer::Properties(None),
        "p" => {
            let props = o.get("properties").and_then(Node::as_object);
            let values = |n: &Node| {
                let items = n.as_array().unwrap_or(&[]).iter();
                items.filter_map(|v| v.primitive_text().map(str::to_string)).collect()
            };
            let props = props.map_or(&[][..], |o| &o.props);
            Answer::Properties(Some(
                props.iter().map(|p| (p.name.clone(), values(&p.value))).collect(),
            ))
        }
        other => return Err(format!("unknown kind of answer '{other}'")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_files_after_systems() {
        assert_eq!(system_name("http://hl7.org/fhir/sid/icd-10"), "icd-10");
        assert_eq!(system_name("urn:iso:std:iso:3166:-2"), "iso3166-2");
        assert_eq!(system_name("http://a.b/c?d"), "http___a.b_cXd");
        let sct = "http://snomed.info/sct|http://snomed.info/sct/731/version/2024";
        assert_eq!(system_name(sct), "snomed_731version2024");
    }

    #[test]
    fn reads_entries_between_markers() {
        let file = format!("x\r\n{MARKER}\r\n{{q}}####\r\ns: {{\r\n  \"result\" : true\r\n}}\r\n{MARKER}\r\ny");
        let mut answers = Answers::new();
        read_answers("n", &file, &mut answers).unwrap();
        let token = Token::new(Some("n".into()), " {q}\r\n".into());
        assert!(matches!(answers.get(&token), Some(Answer::Subsumes(true))));
    }
}
