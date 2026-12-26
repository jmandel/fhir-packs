//! Checks of the properties that a code system defines and that its concepts have.

use crate::validator::nulls::{ELEMENT, null_pointer};
use super::code_system::{Seen, Subject};
use crate::terminology::java::is_absolute_url;
use crate::terminology::model::{Rule, ValueSet};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};
use crate::{hint, rule, tree, warning};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

const STANDARD: &str = "http://hl7.org/fhir/concept-properties#";
/// Properties that FHIR defines, and their types.
const KNOWN: [(&str, &str); 12] = [
    ("status", "code"),
    ("inactive", "boolean"),
    ("effectiveDate", "dateTime"),
    ("deprecationDate", "dateTime"),
    ("retirementDate", "dateTime"),
    ("notSelectable", "boolean"),
    ("parent", "code"),
    ("child", "code"),
    ("partOf", "code"),
    ("synonym", "code"),
    ("comment", "string"),
    ("itemWeight", "decimal"),
];
/// More that versions before R5 can use although they do not define them.
const LATER: [&str; 3] = ["alternateCode", "order", "definition"];
/// Names the value set for the values of a property.
const VALUE_SET: [&str; 2] = [
    "http://hl7.org/fhir/StructureDefinition/codesystem-property-valueset",
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-CodeSystem.property.valueSet",
];

fn known(code: &str) -> Option<(&'static str, &'static str)> {
    KNOWN.iter().find(|(c, _)| *c == code).copied()
}

/// How the values of a property of type code are checked.
#[derive(Clone)]
enum Values {
    Unchecked,
    /// They are codes of the code system itself.
    Internal,
    /// They should be, but many are not.
    InternalMaybe,
    /// They are in a value set, if that is known.
    Of(Option<Arc<ValueSet>>),
}

struct Definition {
    kind: Option<String>,
    values: Values,
}

/// The properties defined so far, and the codes that have been checked for them.
#[derive(Default)]
pub(super) struct Properties {
    list: Vec<Definition>,
    /// By code and by URI.
    names: HashMap<String, usize>,
    checked: HashSet<String>,
}

/// What the URI of a property says about it.
enum Meaning {
    Unknown,
    /// Defined, perhaps with a value set.
    Defined(Option<String>),
}

impl Validator {
    /// Messages about properties have the position of the code system.
    pub(super) fn check_property_definition(
        &self,
        m: &mut Messages,
        s: &Subject,
        property: &El,
        path: &Rc<Path>,
        all: &mut Properties,
    ) -> Result<bool> {
        let kind = "business-rule";
        let at = || (s.el, path.literal());
        let (uri, code, type_name) = (property.text("uri"), property.text("code"), property.text("type"));
        let own = all.list.len();
        all.list.push(Definition { kind: type_name.clone(), values: Values::Unchecked });
        let mut ok = true;
        let mut meaning = Meaning::Unknown;
        let mut by_uri = None;
        if let Some(uri) = &uri {
            if !rule!(m, kind, at(), is_absolute_url(uri), "CODESYSTEM_PROPERTY_ABSOLUTE_URI", uri) {
                ok = false;
            } else {
                let is_new = !all.names.contains_key(uri);
                if rule!(m, kind, at(), is_new, "CODESYSTEM_PROPERTY_DUPLICATE_URI", uri) {
                    all.names.insert(uri.clone(), own);
                    meaning = self.look_up_property(m, s, path, uri, code.as_deref(), type_name.as_deref())?;
                } else {
                    ok = false;
                }
                // JAVA-BUG(property-of-the-specification): The list of these lacks `deprecated`.
                by_uri = uri.strip_prefix(STANDARD).and_then(known);
                if by_uri.is_none() && uri.contains("://hl7.org/fhir") {
                    let url = s.url.as_deref().ok_or_else(|| null_pointer("String.startsWith(String)", "\"url\""))?;
                    let rest = url.strip_prefix("http://hl7.org/fhir/");
                    let is_own = rest.is_some_and(|r| !r.contains('/')) || uri.starts_with(url);
                    // JAVA-BUG(errors-that-do-not-count): this overrides what was found before. Right would be to join the two.
                    ok = rule!(m, kind, at(), is_own, "CODESYSTEM_PROPERTY_BAD_HL7_URI", uri);
                }
            }
        }
        let by_code = code.as_deref().and_then(known);
        if let Some(code) = &code {
            let is_new = !all.names.contains_key(code);
            if rule!(m, kind, at(), is_new, "CODESYSTEM_PROPERTY_DUPLICATE_CODE", code) {
                all.names.insert(code.clone(), own);
            } else {
                ok = false;
            }
        }
        let is_code = type_name.as_deref() == Some("code");
        // Java ends at an extension without a value. Here it does not count.
        let bound = property.first_extension(&VALUE_SET).and_then(|e| e.child("value")).map(|v| v.primitive_value());
        if let Some((name, expected)) = by_uri {
            let agrees = by_code.is_none_or(|(c, _)| c == name);
            let id = "CODESYSTEM_PROPERTY_URI_CODE_MISMATCH";
            ok &= rule!(m, kind, at(), agrees, id, uri.clone(), name, code.clone());
            if let Some(t) = &type_name {
                let id = "CODESYSTEM_PROPERTY_URI_TYPE_MISMATCH";
                ok &= rule!(m, kind, at(), t == expected, id, uri.clone(), expected, t);
            }
            // JAVA-BUG(parent-outside-of-the-fragment): right would be not to ask for the code in a fragment.
            if matches!(name, "child" | "parent" | "partOf" | "synonym") {
                all.list[own].values = Values::Internal;
            }
        } else if is_code {
            let from_uri = match meaning {
                Meaning::Defined(vs) => vs,
                Meaning::Unknown => None,
            };
            if let Some(url) = bound.or(from_uri.map(Some)) {
                all.list[own].values = Values::Of(self.find_property_values(m, s, path, url.as_deref())?);
            } else if self.context.version.starts_with('6') {
                hint!(m, kind, at(), false, "CODESYSTEM_PROPERTY_CODE_WARNING");
            } else {
                all.list[own].values = Values::InternalMaybe;
                hint!(m, kind, at(), false, "CODESYSTEM_PROPERTY_CODE_DEFAULT_WARNING", "code");
            }
        } else if let (Some("Coding"), Some(url)) = (type_name.as_deref(), bound) {
            all.list[own].values = Values::Of(self.find_property_values(m, s, path, url.as_deref())?);
        }
        if uri.is_none() {
            match by_code {
                None => {
                    hint!(m, kind, at(), false, "CODESYSTEM_PROPERTY_UNKNOWN_CODE", code);
                }
                Some((name, expected)) => {
                    let id = "CODESYSTEM_PROPERTY_KNOWN_CODE_SUGGESTIVE";
                    warning!(m, kind, at(), false, id, name, format!("{STANDARD}{name}"));
                    if let Some(t) = type_name {
                        let id = "CODESYSTEM_PROPERTY_CODE_TYPE_MISMATCH";
                        warning!(m, kind, at(), t == expected, id, name, expected, t);
                    }
                }
            }
        }
        Ok(ok)
    }

    /// Looks for the definition of a property: a property or a concept of the code system that its URI
    /// names.
    fn look_up_property(
        &self,
        m: &mut Messages,
        s: &Subject,
        path: &Rc<Path>,
        uri: &str,
        code: Option<&str>,
        type_name: Option<&str>,
    ) -> Result<Meaning> {
        let at = || (s.el, path.literal());
        let is_code = type_name == Some("code");
        let Some((base, name)) = uri.split_once('#') else {
            if is_code {
                warning!(m, "not-found", at(), false, "CODESYSTEM_PROPERTY_URI_UNKNOWN_TYPE", uri);
            } else {
                hint!(m, "not-found", at(), false, "CODESYSTEM_PROPERTY_URI_UNKNOWN", uri);
            }
            return Ok(Meaning::Unknown);
        };
        let Some(cs) = self.terminology.find_code_system(base, Rule::Default, None)? else {
            warning!(m, "not-found", at(), false, "CODESYSTEM_PROPERTY_URI_UNKNOWN_BASE", base, code);
            return Ok(Meaning::Unknown);
        };
        let defined = cs.node.as_deref().map_or(&[][..], |n| n.list("property"));
        if let Some(p) = defined.iter().find(|p| p.str_at("uri") == Some(uri)) {
            let extension = p.list("extension").iter().find(|e| e.str_at("url").is_some_and(|u| VALUE_SET.contains(&u)));
            let vs = extension.and_then(|e| tree::choice(e, "value")?.text().map(str::to_string));
            return Ok(Meaning::Defined(vs));
        }
        let concept = cs.find(name).map(|i| &cs.concepts[i]);
        let is_official = !self.is_r5_plus()
            && uri.strip_prefix(STANDARD).is_some_and(|n| known(n).is_some() || LATER.contains(&n));
        let holds = concept.is_some() || is_official;
        let id = "CODESYSTEM_PROPERTY_URI_INVALID";
        warning!(m, "invalid", at(), holds, id, name, base, tree::present(cs.meta.resource_type, &cs.meta.versioned_url(), cs.node.as_deref()), uri, code);
        Ok(match concept {
            None => Meaning::Unknown,
            Some(c) => Meaning::Defined(c.property("binding").and_then(|p| p.text()).map(str::to_string)),
        })
    }

    fn find_property_values(
        &self,
        m: &mut Messages,
        s: &Subject,
        path: &Rc<Path>,
        url: Option<&str>,
    ) -> Result<Option<Arc<ValueSet>>> {
        let Some(url) = url else { return Ok(None) };
        let found = self.terminology.find_value_set(url, Rule::Default, None)?;
        let at = (s.el, path.literal());
        warning!(m, "not-found", at, found.is_some(), "CODESYSTEM_PROPERTY_VALUESET_NOT_FOUND", url);
        Ok(found)
    }

    pub(super) fn check_concept_properties(
        &self,
        m: &mut Messages,
        s: &Subject,
        concept: &El,
        path: &Rc<Path>,
        seen: &Seen,
        all: &mut Properties,
    ) -> Result<bool> {
        let mut ok = true;
        for (i, p) in concept.children_named("property").iter().enumerate() {
            ok &= self.check_property_value(m, s, p, &self.step(path, p, Some(i)), seen, all)?;
        }
        for (i, c) in concept.children_named("concept").iter().enumerate() {
            ok &= self.check_concept_properties(m, s, c, &self.step(path, c, Some(i)), seen, all)?;
        }
        Ok(ok)
    }

    fn check_property_value(
        &self,
        m: &mut Messages,
        s: &Subject,
        property: &El,
        path: &Rc<Path>,
        seen: &Seen,
        all: &mut Properties,
    ) -> Result<bool> {
        let kind = "business-rule";
        let at = || (s.el, path.literal());
        let Some(code) = property.text("code") else { return Ok(true) };
        let value = property.child("value");
        let own = all.names.get(&code).copied();
        warning!(m, kind, at(), own.is_some(), "CODESYSTEM_PROPERTY_UNDEFINED", &code);
        let mut ok = rule!(m, kind, at(), value.is_some(), "CODESYSTEM_PROPERTY_NO_VALUE", &code);
        if let (Some(value), Some(own)) = (&value, own) {
            let actual = value.fhir_type(&self.context);
            let expected = all.list[own].kind.clone();
            let agrees = expected.as_deref() == Some(actual.as_str());
            ok = rule!(m, kind, at(), agrees, "CODESYSTEM_PROPERTY_WRONG_TYPE", &code, &actual, expected);
            if ok && actual == "code" {
                self.check_code_value(m, s, path, value.value.as_deref(), own, seen, all)?;
            }
        }
        if code == "synonym" {
            let other = value.ok_or_else(|| null_pointer(&format!("{ELEMENT}.isPrimitive()"), "\"value\""))?.value.clone();
            let is_defined = seen.codes.contains(&other);
            warning!(m, kind, at(), is_defined, "CODESYSTEM_PROPERTY_SYNONYM_CHECK", other);
        }
        Ok(ok)
    }

    /// Checks the value of a property, once for each value.
    #[allow(clippy::too_many_arguments)]
    fn check_code_value(
        &self,
        m: &mut Messages,
        s: &Subject,
        path: &Rc<Path>,
        code: Option<&str>,
        own: usize,
        seen: &Seen,
        all: &mut Properties,
    ) -> Result<()> {
        let values = all.list[own].values.clone();
        let set = match &values {
            Values::Unchecked | Values::Of(None) => return Ok(()),
            Values::Of(Some(vs)) => vs.versioned_url(),
            Values::Internal | Values::InternalMaybe => "null".into(),
        };
        if !all.checked.insert(format!("{set}#{}", code.unwrap_or("null"))) {
            return Ok(());
        }
        let at = (s.el, path.literal());
        let options = &self.settings.terminology;
        if let Values::Of(vs) = &values {
            let a = self.terminology.validate_plain_code(options, code.unwrap_or_default(), vs.as_ref())?;
            rule!(m, "invalid", at, a.is_ok(), "CODESYSTEM_PROPERTY_BAD_PROPERTY_CODE", code);
            return Ok(());
        }
        let id = "CODESYSTEM_PROPERTY_BAD_INTERNAL_REFERENCE";
        if let Some(system) = s.supplements.as_deref() {
            let coding = crate::terminology::model::Coding::new(Some(system), None, code);
            let a = self.terminology.validate_coding(options, &coding, None)?;
            rule!(m, "invalid", at, a.is_ok(), id, code);
            return Ok(());
        }
        let is_defined = seen.codes.contains(&code.map(str::to_string));
        match values {
            Values::Internal => rule!(m, "invalid", at, is_defined, id, code),
            _ => warning!(m, "invalid", at, is_defined, id, code),
        };
        Ok(())
    }
}
