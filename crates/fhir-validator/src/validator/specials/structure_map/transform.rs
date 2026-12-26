//! The targets of rules, and the transforms that make their values.

use super::paths::{fhir_type_name, is_plain};
use super::variables::{MapHost, Place, Variable, Variables};
use super::{is_name, types_of, Map, RuleInfo, AUTO_VARIABLE};
use crate::element::Format;
use crate::fhirpath::Checked;
use crate::validator::node::El;
use crate::validator::nulls::null_pointer;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result};
use crate::{rule, warning};
use std::rc::Rc;

/// The fewest and most parameters of a transform, as messages have them, and whether a count is right.
type Range = (&'static str, &'static str, fn(usize) -> bool);

/// What a parameter of a transform is for, and whether it has to be there.
type Role = (&'static str, bool);

fn value_of(parameters: &[El], index: usize) -> Option<El> {
    parameters.get(index)?.child("value")
}

impl Map<'_> {
    pub(super) fn check_target(
        &mut self,
        m: &mut Messages,
        r: &El,
        el: &El,
        path: &Rc<Path>,
        variables: &mut Variables,
        info: &RuleInfo,
    ) -> Result<bool> {
        let context = el.text("context");
        let variable = el.text("variable");
        let mut transform = el.text("transform");
        let parameters = el.children_named("parameter");
        let mut ok = true;
        // First, what the rule is about to set.
        let mut from: Option<Variable> = None;
        if let Some(context) = &context {
            if !rule!(m, "invalid", path, is_name(Some(context)), "SM_NAME_INVALID", context) {
                return Ok(false);
            }
            from = variables.get(context, false).cloned();
            if !rule!(m, "unknown", path, from.is_some(), "SM_TARGET_CONTEXT_UNKNOWN", context) {
                return Ok(false);
            }
        }
        let is_typed = from.as_ref().is_none_or(|v| v.place.is_some());
        if from.is_some() && is_typed {
            check_list_mode(m, el, path, info);
        }
        let mut output: Option<(String, Option<String>)> = None;
        if let Some(name) = variable.as_ref().filter(|_| is_typed) {
            if rule!(m, "invalid", path, is_name(Some(name)), "SM_NAME_INVALID", name) {
                let mode = from.as_ref().map_or(Some("target".to_string()), |v| v.mode.clone());
                variables.add(name, mode.as_deref())?;
                output = Some((name.clone(), mode));
            } else {
                ok = false;
            }
        }
        let steps = if from.is_some() && is_typed { self.steps(el, false) } else { Vec::new() };
        let mut target: Option<Place> = None;
        let mut expected: Option<String> = None;
        if let (Some(from), false) = (&from, steps.is_empty()) {
            let Some(found) = self.resolve(m, &steps, path, from, false)? else { return Ok(false) };
            let place = found.place.expect("a place");
            if transform.is_none() {
                transform = Some("create".into());
                let id = "SM_TARGET_NO_TRANSFORM_NO_CHECKED";
                rule!(m, "invalid", path, parameters.is_empty(), id, transform.as_ref());
            }
            expected = match place.ed.types.as_slice() {
                [only] => only.stated_code().map(str::to_string),
                _ => {
                    let source = info.variable.as_ref().and_then(|n| variables.get(n, true));
                    self.infer_type(source, r, transform.as_deref().unwrap_or_default(), &parameters)
                }
            };
            target = Some(place);
        }
        if context.is_some() && target.is_none() {
            return Ok(ok);
        }

        // Then, what the transform makes of it.
        let transform = transform.as_deref();
        let call = Call { path, transform, parameters: &parameters, from: from.as_ref(), target: target.as_ref() };
        let (fits, mut made) = self.check_transform(m, &call, variables, expected.clone())?;
        ok &= fits;
        let is_implied = target.is_some()
            && transform == Some("create")
            && parameters.is_empty()
            && variable.as_deref() == Some(AUTO_VARIABLE)
            && info.variable.as_deref() == Some(AUTO_VARIABLE);
        let single = target.as_ref().is_some_and(|t| t.ed.types.len() == 1);
        let mut copies = is_implied;
        if is_implied && (expected.is_none() || single) {
            let place = target.as_ref().expect("a target");
            match variables.get(AUTO_VARIABLE, true).filter(|v| v.place.is_some()).cloned() {
                None => copies = false,
                Some(source) => {
                    let types = source.type_name.clone().map_or_else(|| types_of(&source), |t| vec![Some(t)]);
                    if types.len() > 1 && types.contains(&None) {
                        // Java cannot put nothing in order.
                        return Err(null_pointer("java.lang.Comparable.compareTo(Object)", "\"a[runHi++]\""));
                    }
                    for t in &types {
                        let fits = self.has_type(&place.ed, t.as_deref())?;
                        let summary = place.ed.type_summary();
                        ok &= rule!(m, "invalid", path, fits, "SM_TARGET_TYPE_INVALID", t.as_deref().unwrap_or("null"), &place.ed.path, summary);
                    }
                    if let [only] = types.as_slice() {
                        made = only.clone();
                    } else if let Some(v) = find(variables, &output) {
                        v.set_type(info.max, Some(place.clone()), None);
                    }
                }
            }
        }

        // Last, what is known of the variable for it.
        if let (Some(v), Some(made)) = (find(variables, &output), &made) {
            ok &= self.set_output(m, path, v, made, target.as_ref(), info);
        }
        if let Some(t) = target.filter(|t| t.ed.types.len() > 1) {
            let known = made.is_some() || copies;
            warning!(m, "invalid", path, known, "SM_TARGET_TYPE_MULTIPLE_POSSIBLE", t.ed.type_summary());
        }
        Ok(ok)
    }

    fn set_output(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        v: &mut Variable,
        made: &str,
        target: Option<&Place>,
        info: &RuleInfo,
    ) -> bool {
        // Any resource can be in an element of type Resource, so the variable has the resource's own type.
        let is_any = |t: &&Place| matches!(t.ed.types.as_slice(), [only] if only.raw_code == "Resource");
        if let Some(t) = target.filter(|t| !is_any(t)) {
            v.set_type(info.max, Some(t.clone()), Some(made.to_string()));
            return true;
        }
        let id = if target.is_none() { "SM_TARGET_TYPE_UNKNOWN" } else { "SM_TARGET_TRANSFORM_TYPE_UNKNOWN" };
        let sd = self.v.fetch_named_type(made);
        rule!(m, "invalid", path, sd.is_some(), id, made);
        match (sd, target) {
            (Some(sd), _) => {
                v.set_type(info.max, Some(self.root_of(sd)), None);
                true
            }
            (None, None) => false,
            (None, Some(t)) => {
                v.set_type(info.max, Some(t.clone()), Some(made.to_string()));
                true
            }
        }
    }

    /// Checks the parameters of a transform. Also gives the type of what it makes, if that is known.
    fn check_transform(
        &mut self,
        m: &mut Messages,
        c: &Call,
        variables: &Variables,
        expected: Option<String>,
    ) -> Result<(bool, Option<String>)> {
        let count = c.parameters.len();
        let Some(name) = c.transform else {
            warning!(m, "invalid", c.path, false, "SM_TARGET_TRANSFORM_NOT_CHECKED", None::<&str>);
            return Ok((true, expected));
        };
        let range = |m: &mut Messages, (low, high, fits): Range| {
            let id = "SM_TARGET_TRANSFORM_PARAM_COUNT_RANGE";
            rule!(m, "invalid", c.path, fits(count), id, name, low, high, count)
        };
        let missing = |m: &mut Messages, fits: bool| {
            rule!(m, "invalid", c.path, fits, "SM_TARGET_TRANSFORM_MISSING_PARAMS", name)
        };
        let made = |t: &str| Some(t.to_string());
        let numbered = |is_required: bool| -> Vec<(String, bool)> {
            (0..count).map(|i| (format!("parameter {i}"), is_required)).collect()
        };
        let named = |roles: &[Role]| roles.iter().map(|(n, r)| (n.to_string(), *r)).collect::<Vec<_>>();
        let (ok, roles, result) = match name {
            "create" | "copy" => {
                let ok = range(m, ("0", "1", |n| n < 2));
                if count != 1 {
                    return Ok((ok, expected));
                }
                let t = match name {
                    "create" => self.created_type(c.parameters[0].text("value")),
                    _ => self.copied_type(value_of(c.parameters, 0), variables)?,
                };
                warning!(m, "invalid", c.path, t.is_some(), "SM_TARGET_TRANSFORM_TYPE_UNPROCESSIBLE", name);
                return Ok((ok, t));
            }
            "evaluate" => return self.check_evaluate(m, c, variables, expected),
            "translate" => return Ok((self.check_translate(m, c, variables)?, expected)),
            "reference" => (range(m, ("1", "1", |n| n == 1)), Vec::new(), made("string")),
            "uuid" => (missing(m, count == 0), Vec::new(), made("string")),
            "append" => (missing(m, count > 0), numbered(false), made("string")),
            "cc" => {
                let roles: &[Role] = match count {
                    1 => &[("text", true)],
                    _ => &[("system", true), ("code", true), ("display", false)],
                };
                (missing(m, (1..=3).contains(&count)), named(roles), made("CodeableConcept"))
            }
            "truncate" => {
                (range(m, ("2", "2", |n| n == 2)), named(&[("source", true), ("length", true)]), made("string"))
            }
            "cast" => (range(m, ("1", "2", |n| n == 1 || n == 2)), named(&[("source", true), ("type", false)]), expected),
            "c" => {
                let roles = named(&[("system", true), ("code", true), ("display", false)]);
                (range(m, ("2", "3", |n| n == 2 || n == 3)), roles, made("Coding"))
            }
            "cp" => (range(m, ("1", "2", |n| n == 1 || n == 2)), numbered(true), made("ContactPoint")),
            "id" => {
                let roles = named(&[("system", true), ("value", true), ("type", false)]);
                (range(m, ("2", "3", |n| n == 2 || n == 3)), roles, made("Identifier"))
            }
            "qty" => (range(m, ("1", "2 or 4", |n| matches!(n, 1 | 2 | 4))), numbered(true), made("Quantity")),
            _ => {
                warning!(m, "invalid", c.path, false, "SM_TARGET_TRANSFORM_NOT_CHECKED", name);
                return Ok((true, expected));
            }
        };
        let mut ok = ok;
        for (i, (role, is_required)) in roles.iter().enumerate() {
            ok &= self.check_parameter(m, c, variables, value_of(c.parameters, i), name, role, *is_required)?;
        }
        Ok((ok, result))
    }

    /// A parameter has to be a variable or a primitive value.
    #[allow(clippy::too_many_arguments)]
    fn check_parameter(
        &self,
        m: &mut Messages,
        c: &Call,
        variables: &Variables,
        value: Option<El>,
        transform: &str,
        role: &str,
        is_required: bool,
    ) -> Result<bool> {
        let Some(value) = value else {
            return Ok(!is_required || rule!(m, "invalid", c.path, false, "SM_TARGET_TRANSFORM_TRANSLATE_NO_PARAM", role));
        };
        let context = &self.v.context;
        let type_name = value.fhir_type(context);
        if type_name == "id" {
            let known = variables.any(value.value.as_deref())?.is_some();
            let id = "SM_TARGET_TRANSFORM_OP_UNKNOWN_SOURCE";
            return Ok(rule!(m, "invalid", c.path, known, id, transform, role, &value.value));
        }
        let id = "SM_TARGET_TRANSFORM_OP_INVALID_TYPE";
        Ok(rule!(m, "invalid", c.path, context.is_primitive(&type_name), id, transform, role, type_name))
    }

    fn created_type(&self, name: Option<String>) -> Option<String> {
        if !is_plain(name.as_deref()) {
            return name;
        }
        let name = self.resolve_alias(name, Some("target"))?;
        if !is_plain(Some(&name)) {
            return Some(name);
        }
        Some(self.v.fetch_named_type(&name).map_or(name, |sd| sd.type_name.clone()))
    }

    /// The type of a variable or value that is copied, if that is known.
    fn copied_type(&self, value: Option<El>, variables: &Variables) -> Result<Option<String>> {
        let Some(value) = value else { return Ok(None) };
        let type_name = value.fhir_type(&self.v.context);
        if type_name != "id" {
            return Ok(Some(type_name));
        }
        let v = variables.any(value.primitive_value().as_deref())?;
        Ok(v.and_then(|v| Some((v, v.place.as_ref()?))).and_then(|(v, place)| {
            v.type_name.clone().or_else(|| match place.ed.types.as_slice() {
                [only] => only.stated_code().map(str::to_string),
                _ => None,
            })
        }))
    }

    fn check_evaluate(
        &mut self,
        m: &mut Messages,
        c: &Call,
        variables: &Variables,
        expected: Option<String>,
    ) -> Result<(bool, Option<String>)> {
        let count = c.parameters.len();
        let id = "SM_TARGET_TRANSFORM_PARAM_COUNT_RANGE";
        if !rule!(m, "invalid", c.path, count == 1 || count == 2, id, "evaluate", "1", "2", count) {
            return Ok((false, expected));
        }
        let el = &c.parameters[count - 1];
        let at = (el, c.path.literal());
        let source = el.text("value");
        let id = "SM_TARGET_TRANSFORM_PARAM_UNPROCESSIBLE";
        rule!(m, "invalid", at.clone(), source.is_some(), id, (count - 1).to_string(), count);
        let Some(source) = source else { return Ok((false, expected)) };
        // The first of two parameters is what to evaluate the expression on.
        let named = c.parameters[0].text("value");
        let on = match count {
            2 => variables.find(named.as_deref(), true).map(|_| named.and_then(|n| variables.only(&n))),
            _ => Ok(c.from),
        };
        let checked = self.v.caught(on).and_then(|on| self.type_check(variables, el, &source, on));
        if let Err(e) = checked {
            return Ok((rule!(m, "invalid", at, false, "SM_TARGET_TRANSFORM_EXPRESSION_ERROR", e), expected));
        }
        // To find the type, Java always evaluates it on the target.
        let checked = self.type_check(variables, el, &source, c.from).ok();
        let made = checked.and_then(|c| match c.types.uris()[..] {
            [uri] => {
                let name = fhir_type_name(uri);
                let sd = self.v.fetch_type(&name).filter(|_| name != uri);
                Some(sd.map_or(name, |sd| sd.type_name.clone()))
            }
            _ => None,
        });
        Ok((true, made))
    }

    fn type_check(
        &mut self,
        variables: &Variables,
        el: &El,
        source: &str,
        on: Option<&Variable>,
    ) -> std::result::Result<Checked, String> {
        // Elements that were read from the mapping language have no path.
        self.engine.settings.location = (el.tree.format != Format::Fml).then(|| el.path.clone());
        let place = match on {
            None => None,
            Some(v) => Some(v.place.as_ref().ok_or_else(|| {
                let call = "org.hl7.fhir.validation.instance.type.StructureMapValidator$VariableDefn.getSd()";
                let why = format!("the return value of \"{call}\"");
                let e: Failure = null_pointer("org.hl7.fhir.model.core.StructureDefinition.getUrl()", &why);
                e.text().to_string()
            })?),
        };
        let host = MapHost { validator: self.v, variables };
        let checked = self.engine.parse(source, &host).and_then(|e| {
            // The empty element of a structure without a snapshot has no path.
            let path = place.filter(|p| !p.is_empty()).map(|p| p.ed.path.as_str());
            let url = place.map(|p| p.sd.url.as_str());
            self.engine.check(&e, None, url, path, &host)
        });
        self.v.caught(checked)
    }
}

/// A transform with everything about its target.
pub struct Call<'a> {
    pub path: &'a Rc<Path>,
    transform: Option<&'a str>,
    pub parameters: &'a [El],
    /// The variable whose element is set.
    pub from: Option<&'a Variable>,
    pub target: Option<&'a Place>,
}

impl Call<'_> {
    pub fn value(&self, index: usize) -> Option<El> {
        value_of(self.parameters, index)
    }
}

fn find<'v>(variables: &'v mut Variables, wanted: &Option<(String, Option<String>)>) -> Option<&'v mut Variable> {
    let (name, mode) = wanted.as_ref()?;
    variables.0.iter_mut().find(|v| v.name == *name && v.mode == *mode)
}

/// How to add to a list only matters if the rule can run more than once.
fn check_list_mode(m: &mut Messages, el: &El, path: &Rc<Path>, info: &RuleInfo) {
    let mode = el.text("listMode");
    let id = el.text("listRuleId");
    let fits = id.is_none() || mode.as_deref() == Some("share");
    warning!(m, "invalid", path, fits, "SM_LIST_RULE_ID_ONLY_WHEN_SHARE");
    if info.max <= 1 {
        warning!(m, "invalid", path, mode.is_none(), "SM_NO_LIST_MODE_NEEDED");
        warning!(m, "invalid", path, id.is_none(), "SM_NO_LIST_RULE_ID_NEEDED");
    }
}
