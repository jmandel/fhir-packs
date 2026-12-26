//! Generating the snapshot of the profile being validated.

use crate::validator::nulls::null_pointer;
use super::super::super::report::Messages;
use super::super::super::{Failure, Result, Structure, Validator};
use crate::context::Resource;
use crate::definitions::StructureDefinition;
use crate::message::ValidationMessage;
use crate::snapshot::{self, Code, Expansion};
use crate::terminology::model::{Coding, Contains, ValueSet};
use crate::tree;
use crate::terminology::{ExpansionOptions, ValidationOptions};
use std::sync::Arc;

const TOO_COSTLY: &str = "http://hl7.org/fhir/StructureDefinition/valueset-toocostly";

/// Answers the generator's questions with the validator's terminology service.
pub(crate) struct Answers<'a>(pub(crate) &'a Validator);

fn read_codes(list: &[Contains]) -> Vec<Code> {
    let read = |c: &Contains| Code {
        system: c.system.clone().unwrap_or_default(),
        version: c.version.clone(),
        code: c.code.clone().unwrap_or_else(|| "null".into()),
        contains: read_codes(&c.contains),
    };
    list.iter().map(read).collect()
}

impl snapshot::Terminology for Answers<'_> {
    fn find(&self, url: &str) -> std::result::Result<Option<Resource>, String> {
        self.0.caught(self.0.terminology.find_value_set_on_server(url))
    }

    fn expand(&self, value_set: &Resource) -> Option<Expansion> {
        let options = ExpansionOptions { cache_ok: true, ..ExpansionOptions::default() };
        let vs = Arc::new(ValueSet::read(value_set));
        let outcome = self.0.caught(self.0.terminology.expand(&options, &vs)).ok()?;
        let vs = outcome.value_set?;
        let expansion = vs.expansion.as_ref()?;
        let too_costly = expansion.extensions.iter().any(|e| e.str_at("url") == Some(TOO_COSTLY));
        Some(Expansion { too_costly, codes: read_codes(&expansion.contains) })
    }

    fn contains(&self, value_set: &Resource, code: &Code) -> bool {
        let vs = Arc::new(ValueSet::read(value_set));
        let coding = Coding::new(Some(&code.system), code.version.as_deref(), Some(&code.code));
        let options = ValidationOptions::default();
        let answer = self.0.terminology.validate_code(&options, &coding, Some(&vs));
        self.0.caught(answer).is_ok_and(|r| r.is_ok())
    }
}

impl Validator {
    /// Generates the snapshot, and reports what the generator says about the differential. If it fails, `left` gets what
    /// is left of the structure.
    pub(super) fn generate_snapshot(
        &self,
        m: &mut Messages,
        at: &str,
        base: &Structure,
        sd: &Structure,
        ok: &mut bool,
        left: &mut Option<Structure>,
    ) -> Result<StructureDefinition> {
        let version = sd.fhir_version.as_deref();
        if version.is_none() && tree::has(&sd.source, "fhirVersion") {
            let what = "the return value of \"org.hl7.fhir.model.core.StructureDefinition.getFhirVersion()\"";
            return Err(null_pointer("org.hl7.fhir.model.core.Enumerations$FHIRVersion.toCode()", what));
        }
        let options = snapshot::Options {
            for_publication: self.settings.for_publication,
            new_slicing: version.is_none_or(|v| super::super::super::is_version_from(v, 4)),
            web_url: Some("http://hl7.org/fhir/R4/".into()),
            ..snapshot::Options::default()
        };
        let done = snapshot::generate_or_leave(&self.context, base, sd, &options, Some(&Answers(self)));
        let done = done.map_err(|(error, sd)| {
            *left = Some(Arc::new(sd));
            // `error-in-a-snapshot` in docs/adjudications.json: Java ends at some of them.
            Failure::Exception(error.into())
        })?;
        for message in done.generated.iter().flat_map(|g| &g.messages) {
            // The generator names some places by the id of an element that has none, or by a URL that is missing.
            let Some(location) = &message.location else {
                *left = Some(Arc::new(done));
                return Err(null_pointer("String.startsWith(String)", "\"loc\""));
            };
            let inside = location.strip_prefix("StructureDefinition.");
            let place = inside.map_or(at.to_string(), |rest| format!("{at}.{rest}"));
            let text = message.text.clone();
            let snapshot = !message.in_its_name;
            let report = ValidationMessage::new(message.severity, message.code, (-1, -1), Some(place), text);
            m.list.push(ValidationMessage { snapshot, ignorable: message.ignorable, ..report });
            *ok &= !message.severity.is_error();
        }
        Ok(done)
    }
}
