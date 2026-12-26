//! Validating content from its source: parsing it, then validating what was parsed.

use super::early::EarlyReading;
use super::host::{Functions, ScopeHost};
use super::node::El;
use super::scope::Scope;
use super::{Structure, Validator};
use crate::definitions::SdKind;
use crate::element::{Format, Id, Tree};
use crate::fhirpath::host::{CodeResult, Coded, Host, NoHost};
use crate::fhirpath::{self, Focus};
use crate::message::{Severity, ValidationMessage};
use crate::{formats, rule_plural};
use std::sync::Arc;

/// Java reads content without a host for FHIRPath. Value sets are found all the same.
struct Reading<'a>(ScopeHost<'a>);

impl Host for Reading<'_> {
    fn is_there(&self) -> bool {
        false
    }

    fn coding_of_code(&self, item: &crate::fhirpath::Item) -> fhirpath::Result<Option<crate::fhirpath::host::Coding>> {
        self.0.coding_of_code(item)
    }

    fn has_value_set(&self, url: &str) -> fhirpath::Result<bool> {
        self.0.has_value_set(url)
    }

    fn validate_code(&self, code: &Coded, value_set: &str) -> fhirpath::Result<Option<CodeResult>> {
        self.0.validate_code(code, value_set)
    }
}

/// A part of content, and what was found in it.
pub struct Part {
    pub name: String,
    /// The usual extension of a file with this content.
    pub extension: &'static str,
    pub content: Vec<u8>,
    pub messages: Vec<ValidationMessage>,
}

/// The part of content that has one.
fn only_part(parsed: formats::Parsed) -> std::result::Result<(Option<Arc<Tree>>, Vec<ValidationMessage>), String> {
    let mut fragments = parsed.fragments;
    let first = if fragments.len() == 1 { fragments.pop() } else { None };
    let part = first.ok_or("Parsing FHIR content returned multiple elements in a context where only one element is allowed")?;
    Ok((part.tree.map(Arc::new), part.messages))
}

impl Validator {
    /// Whether a condition that decides an element's type holds. The content is still being read.
    fn decides(&self, tree: &Tree, id: Id, expression: &str) -> std::result::Result<bool, String> {
        let el = El { tree: Arc::new(tree.clone()), id };
        let scope = Scope::new(el.at(0));
        self.holds(&el, expression, &Reading(ScopeHost { validator: self, scope: &scope }), &NoHost)
    }

    /// Whether an expression holds for content as a whole.
    pub fn satisfies(&self, tree: &Arc<Tree>, expression: &str) -> std::result::Result<bool, String> {
        let el = El { tree: tree.clone(), id: 0 };
        let scope = Scope::new(el.clone());
        self.holds(&el, expression, &ScopeHost { validator: self, scope: &scope }, &Functions)
    }

    fn holds(&self, el: &El, expression: &str, host: &dyn Host, functions: &dyn Host) -> std::result::Result<bool, String> {
        let e = self.engine.parse(expression, functions).map_err(|e| e.to_string())?;
        let root = el.at(0);
        let focus = Focus::new(el.item(), root.item(), root.item());
        self.engine.evaluate_to_bool(&e, &focus, host).map(|(holds, _)| holds).map_err(|e| e.to_string())
    }

    /// Evaluates FHIRPath expressions on content, without validating it. For each expression: the types that it can
    /// have and what is suspicious about it, then its values, as pairs of what a text is and the text. Errors are
    /// texts too.
    pub fn evaluate_each(
        &self,
        source: &str,
        format: Format,
        expressions: &[&str],
    ) -> std::result::Result<Vec<Vec<(String, String)>>, String> {
        // As Java for a text that is not checked: what cannot be read is an error.
        let (tree, messages) = only_part(self.parse_fragments(source.as_ref(), format, None, true)?)?;
        if let Some(m) = messages.iter().find(|m| m.severity == Severity::Fatal) {
            // Java reads XML without places here.
            let (line, col) = if format == Format::Xml { (0, 0) } else { (m.line, m.col) };
            // Another parser gives this error, and with it no name of a class.
            let text = m.text.strip_prefix("org.xml.sax.SAXException: ").filter(|_| format == Format::Xml).unwrap_or(&m.text);
            return Err(format!("{text} at line {line} col {col}"));
        }
        if format == Format::Xml {
            // The parser that Java uses here keeps CDATA sections, and narrative may not have any then.
            if let Ok(doc) = crate::xml::parse(source.as_bytes()) {
                let is_div = |e: &crate::xml::Element| e.local() == "div" && e.ns.as_deref() == Some("http://www.w3.org/1999/xhtml");
                if (0..doc.nodes.len()).any(|i| doc.element(i).is_some_and(is_div) && doc.has_cdata(i)) {
                    return Err("Unhandled XHTML feature: 4 at line 1 column 0".into());
                }
            }
        }
        // Own text: content without one has a fatal error.
        let root = El::root(tree.ok_or("There is no resource")?);
        self.clear(&root);
        let scope = Scope::new(root.clone());
        let host = ScopeHost { validator: self, scope: &scope };
        let kind = root.fhir_type(&self.context);
        let row = |what: &str, text: String| (what.to_string(), text);
        Ok(expressions.iter().map(|text| {
            let e = match self.engine.parse(text, &Functions) {
                Ok(e) => e,
                Err(e) => return vec![row("cannot be parsed", e.to_string())],
            };
            let mut rows = Vec::new();
            match self.engine.check(&e, Some(&kind), Some(&kind), Some(&kind), &host) {
                Ok(c) => {
                    rows.push(row("types", c.types.describe()));
                    rows.extend(c.warnings.into_iter().map(|w| row("warning", w.message)));
                }
                Err(e) => rows.push(row("does not fit", e.to_string())),
            }
            let focus = Focus::new(root.item(), root.item(), root.item());
            match self.engine.evaluate(&e, &focus, &host) {
                Err(e) => rows.push(row("error", e.to_string())),
                // Java stops at the first that has no text.
                Ok(found) => for i in &found.items {
                    let has_none = i.is_primitive(&self.engine.model) && i.text(&self.engine.model).is_none();
                    match if has_none { Ok("null".into()) } else { self.engine.text(i) } {
                        Ok(text) => rows.push(row(&i.type_name(&self.engine.model), text)),
                        Err(e) => {
                            rows.push(row("error", e.to_string()));
                            break;
                        }
                    }
                },
            }
            rows
        }).collect())
    }

    /// Parses content that has one part, or gives the messages about why it cannot be parsed.
    pub fn parse_source(
        &self,
        source: impl AsRef<[u8]>,
        format: Format,
        logical: Option<Structure>,
    ) -> std::result::Result<(Option<Arc<Tree>>, Vec<ValidationMessage>), String> {
        only_part(self.parse_fragments(source.as_ref(), format, logical, false)?)
    }

    fn parse_fragments(
        &self,
        source: &[u8],
        format: Format,
        logical: Option<Structure>,
        unchecked: bool,
    ) -> std::result::Result<formats::Parsed, String> {
        let condition = |tree: &Tree, id: Id, expression: &str| self.decides(tree, id, expression);
        let options = formats::Options {
            allow_comments: self.settings.allow_comments,
            logical,
            condition: Some(&condition),
            unchecked,
            web: &*self.web,
        };
        formats::parse(&self.context, source, format, &options)
    }

    /// Reads content and validates each of its parts. Files are best given as the bytes they have: XML can have
    /// other encodings than UTF-8, and Java says so if there are bytes that do not fit. A logical model among the
    /// profiles decides how it is read, and a profile that the content claims to conform to is added to the others.
    pub fn validate_source(
        &self,
        source: impl AsRef<[u8]>,
        format: Format,
        profiles: &[Structure],
    ) -> std::result::Result<Vec<ValidationMessage>, String> {
        self.validate_early(None, source, format, profiles)
    }

    /// The same for content that was read to choose the packages. It is read again if that was with other definitions.
    pub fn validate_early(
        &self,
        reading: Option<EarlyReading>,
        source: impl AsRef<[u8]>,
        format: Format,
        profiles: &[Structure],
    ) -> std::result::Result<Vec<ValidationMessage>, String> {
        let (mut all, parts) = self.validate_parts(reading, source, format, profiles)?;
        for part in parts {
            // There is mostly one, and nothing else.
            if all.is_empty() {
                all = part.messages;
            } else {
                crate::budget::extend(&mut all, part.messages);
            }
        }
        Ok(all)
    }

    /// The same, with the messages about the whole and those about each part.
    pub fn validate_parts(
        &self,
        reading: Option<EarlyReading>,
        source: impl AsRef<[u8]>,
        format: Format,
        profiles: &[Structure],
    ) -> std::result::Result<(Vec<ValidationMessage>, Vec<Part>), String> {
        crate::context::mending(|| self.validate_parts_now(reading, source, format, profiles))
    }

    fn validate_parts_now(
        &self,
        reading: Option<EarlyReading>,
        source: impl AsRef<[u8]>,
        format: Format,
        profiles: &[Structure],
    ) -> std::result::Result<(Vec<ValidationMessage>, Vec<Part>), String> {
        // Java has the snapshot by now, or none at all. The one that content is read by is also what it is checked against.
        let readable = |p: &Structure| {
            let again = || self.context.fetch_structure(&p.versioned_url(), p.package.as_deref());
            let find = || if crate::context::is_mended() { again() } else { None }.or_else(|| Some(p.clone()));
            Some(p).filter(|p| p.lacks_snapshot() && p.kind == SdKind::Logical).and_then(|_| crate::context::find_readable(find))
        };
        let profiles: Vec<Structure> = profiles.iter().map(|p| readable(p).unwrap_or_else(|| p.clone())).collect();
        let logicals: Vec<&Structure> = profiles.iter().filter(|p| p.kind == SdKind::Logical).collect();
        let mut m = self.messages();
        if logicals.len() > 1 {
            let urls: Vec<String> = logicals.iter().map(|l| l.versioned_url()).collect();
            let id = "MULTIPLE_LOGICAL_MODELS";
            rule_plural!(m, "business-rule", "Configuration", false, logicals.len(), id, urls.join(", "));
        }
        let logical = if let [only] = logicals.as_slice() { Some((*only).clone()) } else { None };
        // What the parsers cannot read at all makes Java's throw, but for what ours lack.
        let failure = |e: String| match self.refusal() {
            Some(refusal) => format!("exception: {refusal}"),
            None if e.contains("not supported") => e,
            None => format!("exception: {e}"),
        };
        let early = reading.filter(|_| logical.is_none() && !self.settings.allow_comments).and_then(|r| r.for_context(&self.context));
        let parsed = match early {
            Some(parsed) => parsed,
            None => self.parse_fragments(source.as_ref(), format, logical, false).map_err(failure)?,
        };
        let mut profiles = profiles.clone();
        if let Some(url) = parsed.implied_profile.filter(|_| !parsed.fragments.is_empty()) {
            match self.find_profile(url, None) {
                Some(sd) => profiles.push(sd),
                None => {
                    let text = format!("Implied profile {url} not known to validator");
                    let at = Some("Payload".to_string());
                    m.list.push(ValidationMessage {
                        message_id: Some(text.clone().into()),
                        ..ValidationMessage::new(Severity::Error, "not-found", (-1, -1), at, text)
                    });
                }
            }
        }
        let mut parts = Vec::new();
        for formats::Fragment { name, extension, content, tree, messages, .. } in parsed.fragments {
            let messages = match tree {
                None => messages,
                Some(tree) => self.validate(Arc::new(tree), messages, &profiles)?,
            };
            crate::budget::push(&mut parts, Part { name, extension, content, messages });
        }
        let faults = self.advisor().take_faults();
        faults.into_iter().for_each(|(path, text)| m.list.push(ValidationMessage::new(Severity::Error, "exception", (-1, -1), Some(path), text)));
        Ok((m.list.into_vec(), parts))
    }
}
