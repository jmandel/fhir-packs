//! Validating content from its source: parsing it, then validating what was parsed.

use super::host::Functions;
use super::node::El;
use super::scope::Scope;
use super::{Structure, Validator};
use crate::definitions::SdKind;
use crate::element::{Format, Id, Tree};
use crate::fhirpath::Focus;
use crate::message::{Severity, ValidationMessage};
use crate::{formats, rule_plural};
use std::sync::Arc;

impl Validator {
    /// Whether a condition that decides an element's type holds. The content is still being read.
    fn holds(&self, tree: &Tree, id: Id, expression: &str) -> std::result::Result<bool, String> {
        let el = El { tree: Arc::new(tree.clone()), id };
        let root = el.at(0);
        let scope = Scope::new(root.clone());
        let host = super::host::ScopeHost { validator: self, scope: &scope };
        let e = self.engine.parse(expression, &Functions).map_err(|e| e.to_string())?;
        let focus = Focus::new(el.item(), root.item(), root.item());
        self.engine.evaluate_to_bool(&e, &focus, &host).map(|(holds, _)| holds).map_err(|e| e.to_string())
    }

    /// Whether an expression holds for content as a whole.
    pub fn satisfies(&self, tree: &Arc<Tree>, expression: &str) -> std::result::Result<bool, String> {
        self.holds(tree, 0, expression)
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
        let (tree, messages) = self.parse_source(source, format, None)?;
        if let Some(m) = messages.iter().find(|m| m.severity == Severity::Fatal) {
            // Java reads XML without places here.
            let (line, col) = if format == Format::Xml { (0, 0) } else { (m.line, m.col) };
            // Another parser gives this error, and with it no name of a class.
            let text = m.text.strip_prefix("org.xml.sax.SAXException: ").filter(|_| format == Format::Xml).unwrap_or(&m.text);
            return Err(format!("{text} at line {line} col {col}"));
        }
        if format == Format::Xml {
            // The parser that Java uses here keeps CDATA sections, and narrative may not have any then.
            if let Ok(doc) = crate::xml::parse(source.as_bytes())? {
                let is_div = |e: &crate::xml::Element| e.local() == "div" && e.ns.as_deref() == Some("http://www.w3.org/1999/xhtml");
                if (0..doc.nodes.len()).any(|i| doc.element(i).is_some_and(is_div) && doc.has_cdata(i)) {
                    return Err("Unhandled XHTML feature: 4 at line 1 column 0".into());
                }
            }
        }
        let root = El::root(tree.ok_or("There is no resource")?);
        self.clear(&root);
        let scope = Scope::new(root.clone());
        let host = super::host::ScopeHost { validator: self, scope: &scope };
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
        let mut fragments = self.parse_fragments(source.as_ref(), format, logical)?.fragments;
        let first = if fragments.len() == 1 { fragments.pop() } else { None };
        let part = first.ok_or("Parsing FHIR content returned multiple elements in a context where only one element is allowed")?;
        Ok((part.tree.map(Arc::new), part.messages))
    }

    fn parse_fragments(
        &self,
        source: &[u8],
        format: Format,
        logical: Option<Structure>,
    ) -> std::result::Result<formats::Parsed, String> {
        let condition = |tree: &Tree, id: Id, expression: &str| self.holds(tree, id, expression);
        let options = formats::Options {
            allow_comments: self.settings.allow_comments,
            logical,
            condition: Some(&condition),
            unchecked: false,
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
        let logicals: Vec<&Structure> = profiles.iter().filter(|p| p.kind == SdKind::Logical).collect();
        let mut m = self.messages();
        if logicals.len() > 1 {
            let urls: Vec<String> = logicals.iter().map(|l| l.versioned_url()).collect();
            let id = "MULTIPLE_LOGICAL_MODELS";
            rule_plural!(m, "business-rule", "Configuration", false, logicals.len(), id, urls.join(", "));
        }
        let logical = if let [only] = logicals.as_slice() { Some((*only).clone()) } else { None };
        // What the parsers cannot read at all makes Java's throw, but for what ours lack.
        let failure = |e: String| if e.contains("not supported") { e } else { format!("exception: {e}") };
        let parsed = self.parse_fragments(source.as_ref(), format, logical).map_err(failure)?;
        let mut profiles = profiles.to_vec();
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
        for part in parsed.fragments {
            m.list.extend(match part.tree {
                None => part.messages,
                Some(tree) => self.validate(Arc::new(tree), part.messages, &profiles)?,
            });
        }
        Ok(m.list.into_vec())
    }
}
