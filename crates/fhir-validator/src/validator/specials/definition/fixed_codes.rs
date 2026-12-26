//! `ProfileFixedCodes`: the codes that a profile fixes, whichever way it states them.

use super::super::super::Structure;
use crate::definitions::ElementDefinition;
use crate::json::Node;
use crate::terminology::model::Coding;
use crate::tree::Choice;
use std::collections::HashMap;
use std::sync::Arc;

pub struct FixedCodes<'a> {
    pub list: &'a [Arc<ElementDefinition>],
    by_id: HashMap<&'a str, &'a ElementDefinition>,
}

pub fn fixed_value(e: &ElementDefinition) -> Option<Choice<'_>> {
    e.fixed().or(e.pattern())
}

fn read_coding(n: &Node) -> Coding {
    let coding = Coding::new(n.str_at("system"), n.str_at("version"), n.str_at("code"));
    coding.with_display(n.str_at("display"))
}

pub fn codings(concept: &Node) -> Vec<Coding> {
    concept.list("coding").iter().map(read_coding).collect()
}

impl<'a> FixedCodes<'a> {
    pub fn new(sd: &'a Structure) -> FixedCodes<'a> {
        let with_id = sd.elements_or_none().iter().filter(|e| !e.id.is_empty());
        FixedCodes { list: sd.elements_or_none(), by_id: with_id.map(|e| (e.id.as_str(), &**e)).collect() }
    }

    pub fn get(&self, id: &str) -> Option<&'a ElementDefinition> {
        self.by_id.get(id).copied()
    }

    pub fn value(&self, id: &str) -> Option<Choice<'a>> {
        fixed_value(self.get(id)?)
    }

    /// The fixed value of a primitive element.
    pub fn text(&self, id: &str) -> Option<&'a str> {
        self.value(id).filter(|v| v.is_primitive())?.text()
    }

    /// The codes of a system that are fixed for a CodeableConcept, or for the concept of a
    /// CodeableReference. A slice of the codings only means that the element has that code if it is
    /// required.
    pub fn codes(&self, id: &str, system: &str, required_slices_only: bool) -> Vec<Coding> {
        let mut found: Vec<Coding> = Vec::new();
        let mut add = |c: Coding| {
            if c.system.as_deref() == Some(system) && c.code.is_some() && !found.iter().any(|f| f.code == c.code) {
                found.push(c);
            }
        };
        for id in [id.to_string(), format!("{id}.concept")] {
            let Some(value) = self.value(&id) else { continue };
            let concept = match value.type_name {
                "CodeableReference" => value.value.and_then(|v| v.get("concept")),
                "CodeableConcept" => value.value,
                _ => None,
            };
            concept.into_iter().flat_map(codings).for_each(&mut add);
        }
        for e in self.list.iter().filter(|e| !e.id.is_empty()) {
            crate::budget::look();
            for base in [format!("{id}.coding"), format!("{id}.concept.coding")] {
                let slice = e.id.strip_prefix(&base).and_then(|r| r.strip_prefix(':'));
                let is_slice = slice.is_some_and(|s| !s.contains('.')) && (!required_slices_only || e.min() > 0);
                if e.id != base && !is_slice {
                    continue;
                }
                let part = |name: &str| self.text(&format!("{}.{name}", e.id));
                match fixed_value(e).filter(|v| v.type_name == "Coding").and_then(|v| v.value) {
                    Some(coding) => add(read_coding(coding)),
                    None => {
                        let coding = Coding::new(part("system"), part("version"), part("code"));
                        add(coding.with_display(part("display")));
                    }
                }
            }
        }
        found
    }

    /// The slices of an element that are not prohibited.
    pub fn slices(&self, path: &str) -> impl Iterator<Item = &'a ElementDefinition> {
        let is_slice = |e: &ElementDefinition| {
            e.path == path && e.has_slice_name() && !e.id.is_empty() && !e.prohibited()
        };
        let slices: Vec<&ElementDefinition> = self.list.iter().map(|e| &**e).filter(|e| is_slice(e)).collect();
        slices.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definitions::StructureDefinition;
    use crate::json::parse;

    #[test]
    fn finds_codes_in_every_form() {
        let source = r#"{"snapshot":{"element":[
            {"id":"O.code","path":"O.code","patternCodeableConcept":{"coding":[{"system":"s","code":"a"}]}},
            {"id":"O.code.coding","path":"O.code.coding"},
            {"id":"O.code.coding:x","path":"O.code.coding","sliceName":"x","min":1},
            {"id":"O.code.coding:x.system","path":"O.code.coding.system","fixedUri":"s"},
            {"id":"O.code.coding:x.code","path":"O.code.coding.code","fixedCode":"b"},
            {"id":"O.code.coding:y","path":"O.code.coding","sliceName":"y","min":0,
             "patternCoding":{"system":"s","code":"c"}}]}}"#;
        let sd = Arc::new(StructureDefinition::read(parse(source).unwrap(), None));
        let codes = |required| {
            let found = FixedCodes::new(&sd).codes("O.code", "s", required);
            found.into_iter().filter_map(|c| c.code).collect::<String>()
        };
        assert_eq!((codes(true), codes(false)), ("ab".into(), "abc".into()));
        assert_eq!(FixedCodes::new(&sd).slices("O.code.coding").count(), 2);
    }
}
