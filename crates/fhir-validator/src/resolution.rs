//! Which version of a definition a reference means: Java's `VersionResolutionRules`, which an extension on the reference states.

use crate::json::Node;
use crate::tree;

pub const METHOD: &str = "http://hl7.org/fhir/StructureDefinition/version-resolution-method";

/// Only `latest` changes how a reference is resolved, by ignoring the package it was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rule {
    #[default]
    Default,
    Latest,
}

impl Rule {
    /// The rule that an element states. Java refuses codes it does not know, and several of them.
    pub fn read(element: &Node) -> Result<Rule, String> {
        tree::only_extension_text(element, METHOD).and_then(Rule::from_code)
    }

    /// The same while content is validated, where an extension without a value is like none: see `tree::stated_extension_text`.
    pub fn stated(element: &Node) -> Result<Rule, String> {
        tree::stated_extension_text(element, METHOD).and_then(Rule::from_code)
    }

    /// The rule on a primitive element, while content is validated.
    pub fn stated_of(owner: &Node, name: &str) -> Result<Rule, String> {
        tree::extra(owner, name).map_or(Ok(Rule::Default), Rule::stated)
    }

    pub fn from_code(code: Option<&str>) -> Result<Rule, String> {
        match code {
            Some("latest") => Ok(Rule::Latest),
            None | Some("package" | "manifest") => Ok(Rule::Default),
            Some(other) => Err(format!("Unknown VersionResolutionRules code: {other}")),
        }
    }

    /// The rule on a primitive element.
    pub fn of(owner: &Node, name: &str) -> Result<Rule, String> {
        tree::extra(owner, name).map_or(Ok(Rule::Default), Rule::read)
    }

    /// The rule on one of several primitive elements with the same name.
    pub fn at(owner: &Node, name: &str, index: usize) -> Result<Rule, String> {
        extra_at(owner, name, index).map_or(Ok(Rule::Default), Rule::read)
    }

    /// The rule on one of several primitive elements, while content is validated.
    pub fn stated_at(owner: &Node, name: &str, index: usize) -> Result<Rule, String> {
        extra_at(owner, name, index).map_or(Ok(Rule::Default), Rule::stated)
    }

    /// What the reference is made from, if that matters.
    pub fn from<T>(self, source: T) -> Option<T> {
        Some(source).filter(|_| self != Rule::Latest)
    }
}

fn extra_at<'a>(owner: &'a Node, name: &str, index: usize) -> Option<&'a Node> {
    tree::extra(owner, name)?.as_array()?.get(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let of = |extensions: &str| {
            let text = format!(r#"{{"profile":["http://a","http://b"],"_profile":[null,{{"extension":[{extensions}]}}]}}"#);
            let node = crate::json::parse(&text).unwrap();
            assert_eq!(Rule::at(&node, "profile", 0), Ok(Rule::Default));
            Rule::at(&node, "profile", 1)
        };
        let one = |value: &str| format!(r#"{{"url":"{METHOD}",{value}}}"#);
        assert_eq!(of(""), Ok(Rule::Default));
        assert_eq!(of(&one(r#""valueCode":"latest""#)), Ok(Rule::Latest));
        assert_eq!(of(&one(r#""valueCode":"package""#)), Ok(Rule::Default));
        assert_eq!(of(&one(r#""valueBoolean":true"#)), Err("Unknown VersionResolutionRules code: true".into()));
        let twice = [one(r#""valueCode":"latest""#), one(r#""valueCode":"latest""#)].join(",");
        assert_eq!(of(&twice), Err(format!("Multiple matching extensions found for extension '{METHOD}'")));
        let without = format!(r#"{{"url":"{METHOD}"}}"#);
        assert_eq!(of(&without), Err(tree::WITHOUT_VALUE.into()));
        let node = crate::json::parse(&format!(r#"{{"_valueSet":{{"extension":[{without}]}},"_profile":[{{"extension":[{without}]}}]}}"#)).unwrap();
        assert_eq!((Rule::stated_of(&node, "valueSet"), Rule::stated_at(&node, "profile", 0)), (Ok(Rule::Default), Ok(Rule::Default)));
    }
}
