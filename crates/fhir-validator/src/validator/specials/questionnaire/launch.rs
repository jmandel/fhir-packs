//! Resources that the caller supplies for the launch contexts a questionnaire declares.

use super::enable_when::Variables;
use super::model;
use crate::characters::unit;
use crate::element::Format;
use crate::json::Node;
use crate::message::Severity;
use crate::rule;
use crate::tree;
use crate::validator::node::El;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result, Validator};

const LAUNCH_CONTEXT: &str = "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaire-launchContext";

impl Validator {
    /// The launch contexts that are both declared and supplied. `at` is the response and its path.
    pub(super) fn launch_contexts(&self, m: &mut Messages, at: (&El, &str), questionnaire: &Node) -> Result<Variables> {
        let mut found = Variables::new();
        for declared in model::extensions(questionnaire, LAUNCH_CONTEXT) {
            let Some(name) = name_of(declared) else { continue };
            let Some(reference) = self.settings.launch_contexts.get(name) else { continue };
            let resource = match self.caught(self.load_launch_context(reference)) {
                Ok(resource) => resource,
                Err(e) => {
                    let id = "Questionnaire_QR_LaunchContext_NotLoaded";
                    rule!(m, "not-found", at, false, id, name, reference, e);
                    continue;
                }
            };
            let actual = resource.fhir_type(&self.context);
            let wanted = tree::extension_text(declared, "type");
            if wanted.is_some_and(|w| w != actual) {
                let id = "Questionnaire_QR_LaunchContext_WrongType";
                rule!(m, "invalid", at, false, id, name, reference, actual, wanted);
                continue;
            }
            found.retain(|(n, _)| n != name);
            found.push((name.to_string(), vec![resource.item()]));
        }
        Ok(found)
    }

    fn load_launch_context(&self, reference: &str) -> Result<El> {
        if reference.starts_with("http:") || reference.starts_with("https:") {
            return Err(self.missing("reading launch contexts from the web"));
        }
        let content = self.files.read(reference).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "The file was not found".to_string(),
            _ => e.to_string(),
        })?;
        let unknown = "Unable to tell what format the content is in - it is neither JSON nor XML";
        let format = match content.iter().map(|b| char::from(*b)).find(|c| !(c.is_ascii() && unit::is_whitespace(*c))) {
            Some('{') => Format::Json,
            Some('<') => Format::Xml,
            _ => return Err(Failure::Exception(unknown.into())),
        };
        let (parsed, messages) = self.parse_source(&content, format, None)?;
        // Java stops at the first problem that no content can have.
        if let Some(problem) = messages.iter().find(|m| m.severity == Severity::Fatal) {
            let text = format!("{} at line {} col {}", problem.text, problem.line, problem.col);
            return Err(Failure::Exception(text));
        }
        parsed.map(El::root).ok_or_else(|| self.missing("a launch context without a resource"))
    }
}

/// The name of a launch context: a Coding by the specification, but often a string.
fn name_of(declared: &Node) -> Option<&str> {
    let name = model::value(tree::extension(declared, "name")?)?;
    match name.type_name {
        "Coding" => name.value?.str_at("code"),
        _ => name.text(),
    }
}
