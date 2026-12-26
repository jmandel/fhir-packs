//! The enumerations of Java's models: for elements with these codes its parsers refuse others.

use crate::convert::Release;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The elements with enumerations, from `tools/enumerations.py`.
static SOURCE: &str = include_str!("../resources/enumerations.txt");

/// The name that Java has for the codes of an element, and the codes.
pub type Enumeration = (&'static str, Vec<&'static str>);

fn models() -> &'static HashMap<&'static str, HashMap<&'static str, Enumeration>> {
    static MODELS: OnceLock<HashMap<&str, HashMap<&str, Enumeration>>> = OnceLock::new();
    MODELS.get_or_init(|| {
        let mut models: HashMap<_, HashMap<_, Enumeration>> = HashMap::new();
        for model in SOURCE.split("# ").skip(1) {
            let mut lines = model.lines();
            let paths = models.entry(lines.next().unwrap_or_default()).or_default();
            let mut known = HashMap::new();
            for line in lines {
                let mut words = line.split(' ');
                match (words.next(), words.next()) {
                    (Some("="), Some(name)) => drop(known.insert(name, words.collect::<Vec<_>>())),
                    (Some(path), Some(name)) => {
                        let codes = known.get(name).cloned().unwrap_or_default();
                        paths.insert(path, (name.rsplit('.').next().unwrap_or(name), codes));
                    }
                    _ => {}
                }
            }
        }
        models
    })
}

/// The codes that Java knows for the element that is defined at a path, if its model has an enumeration.
pub fn find(path: &str, release: Release) -> Option<&'static Enumeration> {
    let model = match release {
        Release::R2 => "R2",
        Release::R2B => "R2B",
        Release::R3 => "R3",
        Release::R4 => "R4",
        Release::R4B => "R4B",
        Release::R5 => "R5",
        Release::R6 => "R6",
    };
    let model = models().get(model)?;
    model.get(path).or_else(|| match path.split_once('.')? {
        // What is special about a kind of quantity is not in the model.
        ("Age" | "Count" | "Distance" | "Duration" | "Money", rest) => model.get(format!("Quantity.{rest}").as_str()),
        _ => None,
    })
}

/// Whether Java's current model has a code for the element that is defined at a path.
pub fn is_known_code(path: &str, code: &str) -> bool {
    is_code_of(path, code, Release::R6)
}

pub fn is_code_of(path: &str, code: &str, release: Release) -> bool {
    find(path, release).is_some_and(|(_, known)| known.contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_of_a_version_are_known() {
        let knows = |v: &str, release| find("StructureDefinition.fhirVersion", release).unwrap().1.contains(&v);
        assert!(knows("4.3.0-cibuild", Release::R4) && knows("4.3.0-cibuild", Release::R4B) && !knows("4.3.1", Release::R4B));
    }
}
