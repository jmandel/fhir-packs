//! The resource types that Java's model for R6 has although they are not in its core package. Java's parsers read them
//! without a definition, and no package that is always loaded defines them, so their elements come from these parsers.

use crate::definitions::StructureDefinition;
use crate::json;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// A path, the largest number and the types in each line, from `tools/own_types.py`.
static ELEMENTS: &str = include_str!("../../../resources/own-types.txt");

/// What the parser for a type reads, in its order, if it is one of these types.
pub(super) fn definition(name: &str) -> Option<Arc<StructureDefinition>> {
    static KNOWN: OnceLock<HashMap<&str, Arc<StructureDefinition>>> = OnceLock::new();
    let read = || {
        let lines: Vec<&str> = ELEMENTS.lines().collect();
        let types = lines.chunk_by(|_, next| next.split(' ').next().is_some_and(|path| path.contains('.')));
        types.filter_map(|all| Some((all.first()?.split(' ').next()?, Arc::new(structure(all))))).collect()
    };
    KNOWN.get_or_init(read).get(name).cloned()
}

fn structure(lines: &[&str]) -> StructureDefinition {
    let elements = lines.iter().map(|line| {
        let mut words = line.split(' ');
        let (path, most) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        let types: Vec<&str> = words.collect();
        let content = match types.first() {
            Some(t) if t.starts_with('#') => format!(r#""contentReference":"{t}""#),
            _ => format!(r#""type":[{}]"#, types.iter().map(|t| format!(r#"{{"code":"{t}"}}"#)).collect::<Vec<_>>().join(",")),
        };
        format!(r#"{{"id":"{path}","path":"{path}","min":0,"max":"{most}",{content}}}"#)
    });
    let elements = elements.collect::<Vec<_>>().join(",");
    let name = lines.first().and_then(|l| l.split(' ').next()).unwrap_or_default();
    let text = format!(
        r#"{{"resourceType":"StructureDefinition","url":"http://hl7.org/fhir/StructureDefinition/{name}","name":"{name}","kind":"resource","abstract":false,"type":"{name}","derivation":"specialization","snapshot":{{"element":[{elements}]}}}}"#
    );
    StructureDefinition::read(json::parse(&text).unwrap_or_else(|e| unreachable!("the table has no quotes: {e}")), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_has_its_elements() {
        for name in ["GraphDefinition", "StructureMap", "TestPlan", "TestReport", "TestScript"] {
            let found = definition(name).unwrap();
            assert_eq!((found.type_name.as_str(), found.elements_or_none()[0].path.as_str()), (name, name));
            assert!(found.elements_or_none().len() > 40 && found.elements_or_none().iter().all(|e| e.path.split('.').next() == Some(name)));
            let is_there = |r: &str| found.elements_or_none().iter().any(|e| e.id == r[1..]);
            assert!(found.elements_or_none().iter().filter_map(|e| e.content_reference.as_deref()).all(is_there));
        }
        assert!(definition("Patient").is_none());
    }
}
