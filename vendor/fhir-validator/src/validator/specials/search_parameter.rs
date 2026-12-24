//! SearchParameter, as in Java's `SearchParameterValidator`: its code, its expression, and whether it
//! fits the parameter it is derived from.

use super::definition::Checking;
use crate::fhirpath::node::{Expression, Id, Kind, Operation};
use crate::validator::nulls::{null_result, ELEMENT};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result, Validator};
use crate::{rule, tree, warning};
use std::rc::Rc;

const BASE_TYPE: &str = "http://hl7.org/fhir/tools/StructureDefinition/searchparameter-base-type";

impl Validator {
    pub(super) fn check_search_parameter(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let at = path.literal();
        let at = &*at;
        let mut ok = true;
        if let Some(code) = el.text("code") {
            for c in [".", "$", "|"] {
                warning!(m, "invalid", at, !code.contains(c), "SEARCHPARAMETER_BAD_CHAR", &code, c);
            }
        }
        // A parameter can have bases that only exist in other versions.
        let bases: Vec<El> =
            el.children_named("base").into_iter().filter_map(|b| self.is_for_this_version(&b).map(|is| is.then_some(b)).transpose()).collect::<Result<_>>()?;
        if let Some(expression) = el.child("expression") {
            let base = |b: &El| match b.extension(BASE_TYPE) {
                None => Ok(b.primitive_value()),
                Some(e) => {
                    let missing = || null_result("org.hl7.fhir.model.Base.primitiveValue()", &format!("{ELEMENT}.getExtensionValue(String[])"));
                    Ok(e.child("value").ok_or_else(missing)?.primitive_value())
                }
            };
            let types: Vec<Option<String>> = bases.iter().map(base).collect::<Result<_>>()?;
            if !types.is_empty() {
                let path = path.push(&self.context, expression.clone(), None, None, None);
                ok &= self.check_search_expression(m, &expression, &types, &path);
            }
        }
        if let Some(master) = el.text("derivedFrom").filter(|d| !d.is_empty()) {
            ok &= self.check_derived_parameter(m, el, &bases, &master, at)?;
        }
        if el.text("type").as_deref() == Some("composite") {
            let several = el.children_named("component").len() > 1;
            ok &= rule!(m, "business-rule", at, several, "SEARCHPARAMETER_MISSING_COMPONENTS");
        }
        Ok(ok)
    }

    fn check_search_expression(&self, m: &mut Messages, el: &El, types: &[Option<String>], path: &Rc<Path>) -> bool {
        let source = el.value.clone();
        let host = Checking { has_context: false };
        let resource = match types {
            [only] => only.as_deref(),
            _ => Some("Resource"),
        };
        let checked = self.engine.parse(source.as_deref().unwrap_or_default(), &host).and_then(|e| {
            let types: Vec<Option<&str>> = types.iter().map(Option::as_deref).collect();
            self.engine.check_on(&e, Some("Resource"), resource, &types, &host)
        });
        match self.caught(checked) {
            Ok(checked) => {
                for w in checked.warnings {
                    self.warn_text(m, path, w.id, w.message);
                }
                true
            }
            Err(e) => rule!(m, "invalid", path, false, "ED_SEARCH_EXPRESSION_ERROR", source, e),
        }
    }

    fn check_derived_parameter(&self, m: &mut Messages, el: &El, bases: &[El], master: &str, at: &str) -> Result<bool> {
        let found = self.context.fetch_resource("SearchParameter", master, None);
        warning!(m, "business-rule", at, found.is_some(), "SEARCHPARAMETER_NOTFOUND", master);
        let Some(sp) = found else { return Ok(true) };
        let sp = &*sp.node;
        let mut ok = true;
        let allowed = tree::texts(sp, "base");
        let bases: Vec<Option<String>> = bases.iter().map(|b| b.primitive_value()).collect();
        for b in &bases {
            let fits = allowed.contains(&"Resource") || b.as_deref().is_some_and(|b| allowed.contains(&b));
            ok &= rule!(m, "business-rule", at, fits, "SEARCHPARAMETER_BASE_WRONG", master, b);
        }
        let (own, wanted) = (el.text("type"), sp.str_at("type"));
        let same = !el.has_child("type") || own.as_deref() == wanted;
        ok &= rule!(m, "business-rule", at, same, "SEARCHPARAMETER_TYPE_WRONG", master, wanted, own);
        if let (Some(wanted), Some(own)) = (sp.str_at("expression"), el.text("expression")) {
            if wanted != own {
                let bases: Vec<String> = bases.into_iter().flatten().collect();
                let (a, b) = (self.simplified(&own, &bases)?, self.simplified(wanted, &bases)?);
                let Some(a) = a else {
                    let e = "Cannot invoke \"String.equals(Object)\" because \"expThis\" is null";
                    return Err(Failure::Exception(e.into()));
                };
                let same = Some(a) == b;
                warning!(m, "business-rule", at, same, "SEARCHPARAMETER_EXP_WRONG", master, wanted, own);
            }
        }
        Ok(ok)
    }

    /// An expression without what is about other resources, and with its alternatives sorted. One that
    /// is not a union of paths is given as it is.
    fn simplified(&self, source: &str, bases: &[String]) -> Result<Option<String>> {
        let e = self.engine.parse(source, &Checking { has_context: false })?;
        let Some(paths) = union_of_paths(&e) else { return Ok(Some(source.to_string())) };
        let resources = self.context.resource_names();
        let is_relevant = |name: &str| {
            !resources.iter().any(|r| r == name) || bases.iter().any(|b| b == name)
        };
        let mut kept: Vec<String> = paths.into_iter().filter(|(n, _)| is_relevant(n)).map(|(_, p)| p).collect();
        kept.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        Ok((!kept.is_empty()).then(|| kept.join(" | ")))
    }
}

/// The first name of each alternative, and its text.
fn union_of_paths(e: &Expression) -> Option<Vec<(String, String)>> {
    let mut found = Vec::new();
    let mut next: Option<Id> = Some(e.root);
    while let Some(id) = next {
        let node = &e[id];
        let name = match &node.kind {
            Kind::Name(name) => name,
            Kind::Group(group) => match &e[*group].kind {
                Kind::Name(name) => name,
                _ => return None,
            },
            _ => return None,
        };
        if node.operation.is_some_and(|o| o != Operation::Union) {
            return None;
        }
        found.push((name.clone(), e.operand_text(id)));
        next = node.next;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fhirpath::parser::{parse, Options};

    #[test]
    fn splits_unions() {
        let options = || Options { allow_double_quotes: false, allow_unknown_functions: false, host_function: None };
        let e = parse("Patient.name | (Person.name as X).y | Z", options()).unwrap();
        let found = union_of_paths(&e).unwrap();
        assert_eq!(found[0], ("Patient".into(), "Patient.name".into()));
        assert_eq!((found[1].0.as_str(), found.len()), ("Person", 3));
        assert_eq!(found[2].1, "Z");
        assert!(union_of_paths(&parse("a and b", options()).unwrap()).is_none());
        assert!(union_of_paths(&parse("a | b()", Options { allow_unknown_functions: true, ..options() }).unwrap()).is_none());
    }
}
