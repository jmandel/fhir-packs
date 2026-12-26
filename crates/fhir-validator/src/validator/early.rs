//! Content that is read before there is a validator for it, because what it links to decides which packages the validator has. If it gets the
//! definitions that the content was read with, nothing would come out differently the second time, and what was read is validated.

use crate::context::{is_mended, is_refused, mending, Context, Mark, Needed};
use crate::definitions::SdKind;
use crate::element::{Format, Tree};
use crate::formats::{self, web::NoWeb, Options, Parsed};
use crate::message::Severity;

pub struct EarlyReading {
    parsed: Parsed,
    /// The definitions that it was read with, and which snapshots that needed.
    mark: Mark,
    needed: Needed,
    /// Whether whoever has the same definitions reads the same.
    is_final: bool,
}

impl EarlyReading {
    /// Reads JSON or XML as [`Validator::validate_source`](super::Validator::validate_source) does if no logical model is asked for. Other formats
    /// can need the web, and an error says nothing here that the validator does not find out as well.
    pub fn of(context: &Context, content: &[u8], format: Format) -> Option<EarlyReading> {
        let is_known = matches!(format, Format::Json | Format::Xml);
        // Only the validator can tell whether a condition holds.
        // No text: the reading ends there, and nobody sees the error.
        let condition = |_: &Tree, _, _: &str| Err("not known yet".to_string());
        let options = Options { condition: Some(&condition), unchecked: !is_known, ..Options::quiet(&NoWeb) };
        let mark = context.mark();
        let ((parsed, is_mended), needed) = context.noting(|| mending(|| (formats::parse(context, content, format, &options), is_mended())));
        let parsed = parsed.ok()?;
        // For a logical model, definitions are looked for in another way, which leaves more notes.
        let is_logical = |t: &Tree| t.elements.first().is_some_and(|e| e.property.structure.kind == SdKind::Logical);
        let is_final = is_known && !is_mended && !is_refused() && !parsed.fragments.iter().filter_map(|f| f.tree.as_ref()).any(is_logical);
        Some(EarlyReading { parsed, mark, needed, is_final })
    }

    /// What can be used although nobody has looked at the messages: nothing of JSON with a fatal one.
    pub fn trees(&self) -> impl Iterator<Item = &Tree> {
        let is_usable = |f: &&formats::Fragment| f.extension != "json" || f.messages.iter().all(|m| m.severity != Severity::Fatal);
        self.parsed.fragments.iter().filter(is_usable).filter_map(|f| f.tree.as_ref())
    }

    /// What was read, for a validator with this context, unless it has to read for itself.
    pub(super) fn for_context(self, context: &Context) -> Option<Parsed> {
        if !self.is_final || !context.is_at(&self.mark) {
            return None;
        }
        context.note_needed(&self.needed);
        Some(self.parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;
    use crate::parse_xml::tests::context;

    #[test]
    fn serves_only_who_has_the_same_definitions() {
        let context = context();
        let read = |content: &str| EarlyReading::of(&context, content.as_bytes(), Format::Json).unwrap();
        let copy = context.clone();
        assert!(read(r#"{"resourceType":"Thing"}"#).for_context(&copy).is_some_and(|p| p.fragments[0].tree.is_some()));
        let mut more = context.clone();
        more.add_resource(json::parse(r#"{"resourceType":"ValueSet","url":"http://x.org/v"}"#).unwrap()).unwrap();
        assert!(read(r#"{"resourceType":"Thing"}"#).for_context(&more).is_none());
        // What cannot be read links to nothing, but the messages about it are those of the validator.
        let broken = read("{");
        assert_eq!(broken.trees().count(), 0);
        assert_eq!(broken.for_context(&copy).unwrap().fragments[0].messages.len(), 1);
    }
}
