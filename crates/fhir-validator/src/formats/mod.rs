//! The formats of content, as in Java's `elementmodel` parsers.
//!
//! [`detect`] tells the format, and [`parse`] reads content. Content can have several parts, such as
//! the lines of NDJSON, or a health card and the bundle inside it. Each part is a [`Fragment`] with
//! its own messages and, if there is something to validate, its own tree.

mod fml;
pub mod map_loader;
mod health_card;
mod health_link;
mod ndjson;
mod turtle;
mod v2;
pub mod web;

use crate::context::Context;
use crate::definitions::StructureDefinition;
use crate::element::{Format, Tree};
use crate::json;
use crate::message::ValidationMessage;
use crate::parse_json::{self, Condition};
use crate::{parse_xml, xml};
use std::sync::Arc;
use web::Web;

type Result<T> = std::result::Result<T, String>;

/// Path of elements for which Java sets none, as it appears in messages.
const NO_PATH: &str = "null";

/// The package that health cards are validated with. The application has to load it.
pub const HEALTH_CARD_PACKAGE: &str = "hl7.fhir.uv.shc-vaccination#0.6.2";

pub struct Options<'a> {
    pub allow_comments: bool,
    /// Logical model to parse as.
    pub logical: Option<Arc<StructureDefinition>>,
    /// See [`parse_json::Options`].
    pub condition: Option<&'a Condition<'a>>,
    /// Read the content without checking it: nothing is reported, and fatal problems are errors.
    pub unchecked: bool,
    pub web: &'a dyn Web,
}

/// A part of the content, which Java calls `ValidatedFragment`.
#[derive(Debug, Clone)]
pub struct Fragment {
    pub name: String,
    /// The usual extension of a file with this content.
    pub extension: &'static str,
    /// Where the part is in the whole, if that is not its name.
    pub path: Option<String>,
    pub content: Vec<u8>,
    /// Absent if there is nothing to validate.
    pub tree: Option<Tree>,
    pub messages: Vec<ValidationMessage>,
}

impl Fragment {
    fn new(name: impl Into<String>, extension: &'static str, content: &[u8]) -> Fragment {
        crate::budget::look_for(content.len());
        let content = content.to_vec();
        Fragment { name: name.into(), extension, path: None, content, tree: None, messages: Vec::new() }
    }

    /// The only part of simple content.
    fn focus(extension: &'static str, content: &[u8]) -> Fragment {
        Fragment::new("focus", extension, content)
    }
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub fragments: Vec<Fragment>,
    /// URL of a profile that the content claims to conform to.
    pub implied_profile: Option<&'static str>,
}

impl Parsed {
    fn one(fragment: Fragment) -> Parsed {
        Parsed { fragments: vec![fragment], implied_profile: None }
    }
}

/// Reads content. An error means that Java fails, or that something is not implemented.
pub fn parse(context: &Context, content: &[u8], format: Format, options: &Options) -> Result<Parsed> {
    let text = crate::utf8::decode(content);
    let (extension, (tree, messages)) = match format {
        Format::Json => ("json", parse_json::parse(context, &text, options.json())?),
        Format::Xml => {
            let own = parse_xml::Options { logical: options.logical.clone(), unchecked: options.unchecked, ..Default::default() };
            ("xml", parse_xml::parse(context, content, own)?)
        }
        Format::Turtle => return turtle::parse(context, &text, options),
        Format::Fml => return fml::parse(context, &text, options),
        Format::VerticalBar => return v2::parse(context, content),
        Format::NdJson => return ndjson::parse(context, &text, options.unchecked),
        Format::HealthCard => return health_card::parse(context, content, options),
        Format::HealthLink => return health_link::parse(context, content, options),
        Format::Text => {
            return Err("Programming logic error: do not call makeParser for a text resource".into())
        }
    };
    let mut fragment = Fragment::focus(extension, content);
    (fragment.tree, fragment.messages) = (tree, messages);
    Ok(Parsed::one(fragment))
}

/// What to say about a part of content that cannot be read, in place of Java's exception, which ends all (`one-fault-ends-the-file`
/// in docs/adjudications.json). The rest is read.
pub(crate) fn unread(why: &str) -> String {
    // Own text: Java ends here, and says only what the exception does.
    format!("This could not be read to the end: {}", crate::message::reason(why))
}

/// Reads a part. If `catches`, the caller gives a message for what cannot be read, also for a type that is not clear.
#[track_caller]
pub(crate) fn catching<T>(catches: bool, read: impl FnOnce() -> Result<T>) -> Result<T> {
    if catches { crate::faults::around(|| crate::context::if_clear(read)) } else { read() }
}

impl<'a> Options<'a> {
    fn json(&self) -> parse_json::Options<'a> {
        parse_json::Options {
            allow_comments: self.allow_comments,
            logical: self.logical.clone(),
            condition: self.condition,
            unchecked: self.unchecked,
            ..Default::default()
        }
    }

    /// For reading content without checking it.
    pub fn quiet(web: &'a dyn Web) -> Options<'a> {
        Options { allow_comments: false, logical: None, condition: None, unchecked: true, web }
    }

    /// For content inside other content, which Java reads with a new parser.
    fn nested<'c>() -> parse_json::Options<'c> {
        parse_json::Options { unchecked: true, ..Default::default() }
    }
}

/// Tells the format of a file from its name, if that is allowed and is enough, or else from its
/// content, as Java's `ResourceChecker` does.
pub fn detect(context: &Context, content: &[u8], name: &str, by_name: bool, web: &dyn Web) -> Option<Format> {
    if content.is_empty() {
        return None;
    }
    let extension = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_lowercase());
    let text = crate::utf8::decode(content);
    match extension.as_str() {
        "xml" if by_name => Some(Format::Xml),
        "ttl" if by_name => Some(Format::Turtle),
        "map" | "fml" if by_name => Some(Format::Fml),
        "jwt" | "jws" if by_name => Some(Format::HealthCard),
        "ndjson" if by_name => Some(Format::NdJson),
        "json" if by_name => {
            // JAVA-BUG(health-card-of-two-kilobytes): a longer card is taken for a resource. Right would be to look into it.
            let is_card = content.len() <= 2048
                && json::parse_object_as_content(&text).is_ok_and(|n| n.get("verifiableCredential").is_some());
            Some(if is_card { Format::HealthCard } else { Format::Json })
        }
        "txt" if by_name => Some(match &*text {
            t if t.starts_with("shc:/") => Format::HealthCard,
            t if t.starts_with("shlink:/") || t.contains("#shlink:/") => Format::HealthLink,
            _ => Format::Text,
        }),
        _ => guess(context, content, &text, web),
    }
}

/// Tries each format in turn.
fn guess(context: &Context, content: &[u8], text: &str, web: &dyn Web) -> Option<Format> {
    let options = Options::quiet(web);
    let reads = |format| parse(context, content, format, &options).is_ok();
    if let Some(found) = [Format::Json, Format::NdJson].into_iter().find(|f| reads(*f)) {
        return Some(found);
    }
    if xml::parse(content).is_ok() {
        return Some(Format::Xml);
    }
    if reads(Format::Turtle) {
        return Some(Format::Turtle);
    }
    if text.starts_with("shlink:/") || text.contains("#shlink:/") {
        return Some(Format::HealthLink);
    }
    if health_card::is_token(text) {
        return Some(Format::HealthCard);
    }
    // Java tries another reader of the mapping language here, which accepts nearly the same. A text
    // that it accepts cannot be validated either way.
    reads(Format::Fml).then_some(Format::Text)
}

#[cfg(test)]
mod tests {
    use super::web::NoWeb;
    use super::*;
    use crate::parse_xml::tests::{add_type, context};

    fn read(context: &Context, source: &str, format: Format) -> Result<Parsed> {
        let options = Options { unchecked: false, ..Options::quiet(&NoWeb) };
        parse(context, source.as_bytes(), format, &options)
    }

    fn shown(fragment: &Fragment) -> Vec<String> {
        let show = |m: &ValidationMessage| {
            format!("[{},{}] {} {}", m.line, m.col, m.location.as_deref().unwrap_or("-"), m.text)
        };
        fragment.messages.iter().map(show).collect()
    }

    #[test]
    fn tells_formats() {
        let context = context();
        let detect = |name: &str, content: &str, by_name| {
            detect(&context, content.as_bytes(), name, by_name, &NoWeb)
        };
        assert_eq!(detect("a.JSON", "{\"verifiableCredential\":1}", true), Some(Format::HealthCard));
        assert_eq!(detect("a.json", "{", true), Some(Format::Json));
        assert_eq!(detect("a.txt", "https://a.org#shlink:/x", true), Some(Format::HealthLink));
        assert_eq!(detect("a.txt", "hello", true), Some(Format::Text));
        assert_eq!(detect("a.json", "<Thing/>", false), Some(Format::Xml));
        assert_eq!(detect("a", "{\"resourceType\":\"Thing\"}\n", false), Some(Format::Json));
        assert_eq!(detect("a", "{\"resourceType\":\"Thing\"}\n{\"resourceType\":\"Thing\"}", false), Some(Format::NdJson));
        assert_eq!(detect("a", "hello", false), None);
        assert_eq!(detect("a.xml", "", true), None);
    }

    #[test]
    fn reads_every_line_of_ndjson() {
        let line = r#"{"resourceType":"Thing","name":["a"],"odd":1}"#;
        let parsed = read(&context(), &format!("{line}\r\n \n{line}"), Format::NdJson).unwrap();
        let names: Vec<&str> = parsed.fragments.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["focus", "item", "focus"]);
        let expected = "[2,1] - The NDJSON source contains an empty line. This may not be accepted by some processors";
        assert_eq!(shown(&parsed.fragments[1]), [expected]);
        // Java does not report the odd property.
        let last = &parsed.fragments[2];
        assert_eq!((shown(last).len(), last.tree.as_ref().unwrap()[1].line), (0, 3));
        // It ends with a line that is no resource. For ours the others are still there.
        let parsed = read(&context(), &format!("{{\"resourceType\":\"Odd\"}}\n{line}"), Format::NdJson).unwrap();
        let [odd, thing] = &parsed.fragments[..] else { panic!() };
        assert!(odd.tree.is_none() && thing.tree.is_some());
        let [m] = &odd.messages[..] else { panic!() };
        assert!(m.severity == crate::message::Severity::Fatal && m.line == 1 && m.text.ends_with("at line 1 col 23"), "{}", m.text);
    }

    #[test]
    fn reads_turtle() {
        let source = "@prefix fhir: <http://hl7.org/fhir/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\n\
            [ a fhir:Thing ; fhir:nodeRole fhir:treeRoot ;\n  fhir:Thing.period [ fhir:Period.start [ fhir:value \"a\" ] ] ] .";
        let parsed = read(&context(), source, Format::Turtle).unwrap();
        let fragment = &parsed.fragments[0];
        let values: Vec<_> = fragment.tree.as_ref().unwrap().elements.iter().filter_map(|e| e.value.as_deref()).collect();
        assert_eq!(values, ["a"]);
        // Java reports everything that it has understood as well.
        assert_eq!(shown(fragment).len(), 4);
        assert_eq!(read(&context(), "@prefix fhir: oops", Format::Turtle).unwrap().fragments.len(), 0);
    }

    #[test]
    fn reads_the_mapping_language() {
        let mut context = context();
        let (list, map) = (r#","base":{"path":"x","max":"*"}"#, "StructureMap");
        let names = ["url", "name", "status", "id", "description", "group", "group.name", "group.input", "group.input.name",
            "group.input.mode", "group.rule", "group.rule.name", "group.rule.source", "group.rule.source.context",
            "group.rule.source.element", "group.rule.source.variable", "group.rule.target",
            "group.rule.target.context", "group.rule.target.element", "group.rule.target.variable",
            "group.rule.target.transform"];
        let paths: Vec<String> = names.iter().map(|n| format!("{map}.{n}")).collect();
        let repeats = ["group", "input", "rule", "source", "target"];
        let elements: Vec<(&str, &str, &str)> = paths.iter().map(|p| {
            let is_list = repeats.iter().any(|r| p.ends_with(&format!(".{r}")));
            (p.as_str(), if is_list { "BackboneElement" } else { "string" }, if is_list { list } else { "" })
        }).collect();
        add_type(&mut context, "resource", map, &elements);
        let source = "map 'http://a.org/m' = \"Some map\"\n// first\ngroup g(source s, target t) {\n  s.a -> t.a;\n  s.b as v;\n";
        let parsed = read(&context, source, Format::Fml).unwrap();
        let fragment = &parsed.fragments[0];
        assert_eq!(shown(fragment), ["[6,1] ?? Error @6, 1: premature termination expecting 'endgroup'"]);
        let tree = fragment.tree.as_ref().unwrap();
        let value = |name: &str| tree.elements.iter().find(|e| e.name == name).and_then(|e| e.value.as_deref());
        assert_eq!((value("id"), value("status"), value("transform")), (Some("Somemap"), Some("draft"), Some("create")));
        assert_eq!(tree.elements.iter().filter(|e| e.name == "rule").count(), 2);
    }
}
