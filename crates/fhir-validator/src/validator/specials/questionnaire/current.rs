//! The definition of Questionnaire that expressions about one follow.
//!
//! Java converts questionnaires to its R6 classes, so expressions can use elements that the version
//! being validated does not have.

use crate::definitions::{type_url, ElementDefinition, StructureDefinition};
use crate::json::Node;
use crate::tree::{array, string, with};
use crate::validator::{Structure, Validator};
use std::sync::Arc;

/// Elements that were added after R4: path, types and the element they come after.
const ADDED: [(&str, &[&str], &str); 4] = [
    ("Questionnaire.versionAlgorithm[x]", &["string", "Coding"], "Questionnaire.version"),
    ("Questionnaire.copyrightLabel", &["string"], "Questionnaire.copyright"),
    ("Questionnaire.item.disabledDisplay", &["code"], "Questionnaire.item.enableBehavior"),
    ("Questionnaire.item.answerConstraint", &["code"], "Questionnaire.item.maxLength"),
];

fn element(path: &str, types: &[&str]) -> ElementDefinition {
    let types: Vec<Node> = types.iter().map(|t| with(&[("code", string(t))])).collect();
    let fields = [("id", string(path)), ("path", string(path)), ("max", string("1")), ("type", array(types))];
    ElementDefinition::read(with(&fields))
}

fn update(old: &StructureDefinition, from_r4: bool) -> StructureDefinition {
    // Children are remembered by element, so none can be shared with the old definition.
    let mut elements: Vec<ElementDefinition> =
        old.elements_or_none().iter().map(|e| ElementDefinition::read(e.source.clone())).collect();
    for (path, types, before) in ADDED {
        let known = elements.iter().any(|e| e.path == path);
        if let Some(i) = elements.iter().position(|e| e.path == before).filter(|_| !known) {
            elements.insert(i + 1, element(path, types));
        }
    }
    for e in &mut elements {
        if e.path == "Questionnaire.item.text" && from_r4 {
            // Only the conversion from R4 makes this markdown.
            *e = element(&e.path, &["markdown"]);
        } else if let Some((_, id)) = e.content_reference.as_ref().and_then(|r| r.split_once('#')) {
            // This has to stay within the updated definition.
            e.content_reference = Some(format!("#{id}"));
        }
    }
    let elements = elements.into_iter().map(Arc::new).collect();
    old.with_elements(elements)
}

impl Validator {
    pub(super) fn current_questionnaire(&self) -> Option<Structure> {
        if let Some(found) = &self.state.borrow().questionnaire {
            return Some(found.clone());
        }
        // Java has classes for this and asks for no type, so a second definition of it does not matter.
        let known = self.context.fetch_structure(&type_url("Questionnaire"), None)?;
        let updated = Arc::new(update(&known, self.context.version.starts_with('4')));
        self.keep(|state| state.questionnaire = Some(updated.clone()));
        Some(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn adds_later_elements() {
        let old = r##"{"resourceType":"StructureDefinition","snapshot":{"element":[
            {"path":"Questionnaire"},{"path":"Questionnaire.item"},{"path":"Questionnaire.item.maxLength"},
            {"path":"Questionnaire.item.item","contentReference":"http://hl7.org/fhir/StructureDefinition/Questionnaire#Questionnaire.item"}]}}"##;
        let updated = update(&StructureDefinition::read(parse(old).unwrap(), None), true);
        let paths: Vec<&str> = updated.elements_or_none().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths[3..], ["Questionnaire.item.answerConstraint", "Questionnaire.item.item"]);
        assert_eq!(updated.elements_or_none()[4].content_reference.as_deref(), Some("#Questionnaire.item"));
    }
}
