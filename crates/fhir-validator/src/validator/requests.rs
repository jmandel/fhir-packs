//! What Java's `ValidationEngine` can do for one resource besides validating it: evaluating and checking
//! expressions, comparing with a matchetype, and generating a snapshot.

use super::host::{Functions, ScopeHost};
use super::node::El;
use super::scope::Scope;
use super::{specials, Validator};
use crate::compose;
use crate::convert::{to_current, Release};
use crate::definitions::StructureDefinition;
use crate::element::{Format, Tree};
use crate::fhirpath::host::{CodeResult, Coded, ConstantMode, Identifier};
use crate::fhirpath::types::Status;
use crate::fhirpath::{self, Focus, Host, Item};
use crate::json::{as_older_parser, Node};
use crate::message::{Severity, ValidationMessage};
use crate::validator::text::is_absolute_url;
use crate::{formats, snapshot};
use std::sync::Arc;

/// Why an expression has no result.
#[derive(Debug, Clone, PartialEq)]
pub enum PathFailure {
    /// The expression cannot be read: Java's `FHIRLexerException`.
    Expression(String),
    /// It does not fit the resource, or its use is wrong: Java's `PathEngineException`.
    Evaluation(String),
    /// Java throws something else, with this message.
    Other(String),
    /// Something that is not implemented.
    Missing(String),
}

type Result<T, E = String> = std::result::Result<T, E>;

/// For evaluating expressions outside of a validation. Java then has no root resource, which `conformsTo` needs.
struct Rootless<'a>(ScopeHost<'a>);

impl Host for Rootless<'_> {
    fn has_context(&self) -> bool {
        self.0.has_context()
    }

    fn constant(&self, name: &str, mode: ConstantMode) -> fhirpath::Result<Vec<Item>> {
        self.0.constant(name, mode)
    }

    fn function(&self, name: &str) -> Option<(usize, usize)> {
        self.0.function(name)
    }

    fn execute_function(&self, name: &str, focus: &[Item], parameters: &[Vec<Item>]) -> fhirpath::Result<Vec<Item>> {
        self.0.execute_function(name, focus, parameters)
    }

    fn resolve_reference(&self, url: Option<&str>, id: Option<&Identifier>, from: &Item) -> fhirpath::Result<Option<Item>> {
        self.0.resolve_reference(url, id, from)
    }

    fn containing_resource(&self, item: &Item) -> Option<Item> {
        self.0.containing_resource(item)
    }

    fn conforms_to(&self, item: &Item, url: &str) -> fhirpath::Result<bool> {
        match self.0.validator.find_profile(url, None) {
            // JAVA-BUG(conforms-to-on-the-server): `conformsTo` needs a resource that was prepared for validation, which
            // `/fhirpath` does not do. Right would be the answer that a validation gives.
            Some(_) if item.as_element().is_some() => Err(fhirpath::Error::new("No parent on root resource")),
            _ => self.0.conforms_to(item, url),
        }
    }

    fn coding_of_code(&self, item: &Item) -> fhirpath::Result<Option<crate::fhirpath::host::Coding>> {
        self.0.coding_of_code(item)
    }

    fn has_value_set(&self, url: &str) -> fhirpath::Result<bool> {
        self.0.has_value_set(url)
    }

    fn validate_code(&self, code: &Coded, value_set: &str) -> fhirpath::Result<Option<CodeResult>> {
        self.0.validate_code(code, value_set)
    }
}

impl Validator {
    /// Reads content that has one part, without checking it. The error is the text of Java's exception.
    pub fn read_one(&self, source: &[u8], format: Format) -> Result<Arc<Tree>> {
        let options = formats::Options {
            allow_comments: false,
            logical: None,
            condition: None,
            unchecked: true,
            web: &*self.web,
        };
        let mut fragments = formats::parse(&self.context, source, format, &options)?.fragments;
        let only = if fragments.len() == 1 { fragments.pop() } else { None };
        let part = only.ok_or("Parsing FHIR content returned multiple elements in a context where only one element is allowed")?;
        let read = part.tree.map(|mut tree| {
            // Java only keeps where things are in XML when it checks them.
            if format == Format::Xml {
                tree.elements.iter_mut().for_each(|e| (e.line, e.col) = (0, 0));
            }
            Arc::new(tree)
        });
        read.ok_or_else(|| {
            // Java stops at the first one that is fatal.
            match part.messages.iter().find(|m| m.severity == Severity::Fatal) {
                // XML that is not well-formed has no position here.
                Some(m) if m.location.as_deref() == Some("(xml)") => format!("{} at line 0 col 0", m.text),
                Some(m) => format!("{} at line {} col {}", m.text, m.line, m.col),
                None => "Parsing FHIR content failed".into(),
            }
        })
    }

    /// The result of an expression on a resource, as text.
    pub fn evaluate(&self, resource: &Arc<Tree>, expression: &str) -> std::result::Result<String, PathFailure> {
        let failure = |e: fhirpath::Error| match (e.message.strip_prefix("Not implemented: "), e.id) {
            (Some(what), _) => PathFailure::Missing(what.to_string()),
            (None, Some(_)) => PathFailure::Evaluation(e.message),
            (None, None) => PathFailure::Other(e.message),
        };
        let parsed = self.engine.parse(expression, &Functions).map_err(|e| PathFailure::Expression(e.message))?;
        let root = El::root(resource.clone());
        let scope = Scope::new(root.clone());
        let focus = Focus::new(root.item(), root.item(), root.item());
        let host = Rootless(ScopeHost { validator: self, scope: &scope });
        let result = self.engine.evaluate_to_string(&parsed, &focus, &host);
        match self.state.borrow().missing.first() {
            Some(what) => Err(PathFailure::Missing(what.clone())),
            None => result.map_err(failure),
        }
    }

    /// Checks an expression against the type it would be evaluated on: the name of a type, a path in one, or
    /// the URL of a structure. The last message says what it returns, unless there is an error.
    pub fn check_path(&self, type_name: &str, expression: &str) -> Vec<ValidationMessage> {
        let message = |severity, code, at: Option<fhirpath::error::Location>, text: String| {
            let at = at.map_or((-1, -1), |l| (l.line as i32, l.column as i32));
            ValidationMessage::new(severity, code, at, None, text)
        };
        let parsed = match self.engine.parse(expression, &Functions) {
            Ok(e) => e,
            Err(e) => return vec![message(Severity::Error, "invalid", e.location, e.message)],
        };
        let root = match type_name.split_once('.') {
            _ if is_absolute_url(type_name) => None,
            Some((first, _)) => Some(first),
            None => Some(type_name),
        };
        match self.engine.check_on(&parsed, root, root, &[Some(type_name)], &Functions) {
            Err(e) => {
                // The text says where it is, and Java leaves it at that.
                let text = match e.id {
                    Some(_) => e.message,
                    // Java's text: ValidationEngine.fhirPathFailure, in three parts.
                    None => format!("The expression could not be checked: {}", e.message),
                };
                vec![message(Severity::Error, "invalid", None, text)]
            }
            Ok(checked) => {
                let warning = |w: &fhirpath::Warning| ValidationMessage {
                    message_id: Some(w.id.to_string()),
                    ..message(Severity::Warning, "invalid", None, w.message.clone())
                };
                let mut all: Vec<_> = checked.warnings.iter().map(warning).collect();
                let what = match (checked.types.is_empty(), checked.types.status) {
                    (true, _) => "nothing".to_string(),
                    (_, Some(Status::Singleton)) => format!("a single {}", checked.types.describe_short()),
                    _ => format!("a collection of {}", checked.types.describe_short()),
                };
                all.push(message(Severity::Information, "informational", None, format!("The expression returns {what}")));
                all
            }
        }
    }

    /// Compares a resource with a matchetype, both as they were read.
    pub fn compare_resources(&self, resource: &Arc<Tree>, matchetype: &Arc<Tree>) -> Result<Vec<ValidationMessage>> {
        let (actual, expected) = (El::root(resource.clone()), El::root(matchetype.clone()));
        let path = actual.fhir_type(&self.context).to_string();
        self.compare_at(&path, &expected, &actual)
    }

    /// A `StructureDefinition` with a snapshot, in the form of R6, from one that is written for R6, whatever the version
    /// of the context: so Java's server reads it.
    pub fn generate_snapshot_of(&self, resource: &Arc<Tree>) -> Result<Node> {
        let root = El::root(resource.clone());
        // Java shows the class of an exception that it has put into another.
        let as_wrapped = |e: String| if e.starts_with("property ") { format!("java.io.IOException: {e}") } else { e };
        specials::typed::check(&root, &self.context, Release::R6).map_err(as_wrapped)?;
        // JAVA-BUG(snapshot-of-stu3-definitions): `/snapshot` reads a definition of any version with the parser for R6,
        // which refuses much of STU3. Right would be to convert it from the version of the context.
        let node = root.to_node(&self.context, Some(Release::R6));
        if node.str_at("resourceType") == Some("StructureDefinition") {
            specials::typed::check_lists(&node)?;
        }
        let node = compose::known_content(node);
        if node.str_at("resourceType") != Some("StructureDefinition") {
            return Err("Require a StructureDefinition for generating a snapshot".into());
        }
        let sd = StructureDefinition::read(node, None);
        let missing = format!("Unable to find base definition: {}", sd.base.as_deref().unwrap_or("null"));
        self.with_snapshot(sd)?.ok_or(missing)
    }

    /// The same for a file that is written for the version of the context, as Java's command line reads it. The result
    /// is in the form of R6 too. `None` if what it is based on is not known. The inner error is that there is no snapshot
    /// for what was read.
    pub fn snapshot_of_file(&self, text: &str, is_xml: bool) -> Result<Result<Option<Node>, snapshot::Error>> {
        let node = specials::typed::read_definition(&self.context, text, is_xml).map_err(|e| match is_xml {
            true => e,
            false => as_older_parser(e.replace("Error parsing JSON: ", ""), text),
        })?;
        let node = to_current(node, &self.context.version)?;
        if node.str_at("resourceType") != Some("StructureDefinition") {
            return Err("Require a StructureDefinition for generating a snapshot".into());
        }
        Ok(self.with_snapshot(StructureDefinition::read(compose::known_content(node), None)))
    }

    fn with_snapshot(&self, sd: StructureDefinition) -> Result<Option<Node>, snapshot::Error> {
        let sd = Arc::new(sd);
        let Some(base) = sd.base.as_deref().and_then(|b| self.context.fetch_structure(b, None)) else { return Ok(None) };
        let options = snapshot::Options { fix_slice_names: true, fail_on_error: true, ..snapshot::Options::default() };
        let done = snapshot::generate_with_base(&self.context, &base, &sd, &options, Some(&specials::definition::generate::Answers(self)))?;
        Ok(Some(compose::known_content(done.resource())))
    }
}
