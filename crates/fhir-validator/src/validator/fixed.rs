//! Comparing content with fixed values and patterns.

use super::node::El;
use super::report::{Messages, Place};
use super::text::java_list;
use super::{Result, Validator};
use crate::convert::{self, Release};
use crate::json::Node;
use crate::validator::nulls::null_pointer;
use crate::message::ValidationMessage;
use crate::tree::{self, Choice};
use crate::rule;

/// Where a fixed value or pattern comes from.
#[derive(Clone, Copy)]
pub struct Fixed<'a> {
    /// The profile, as `url|version`.
    pub source: &'a str,
    pub is_pattern: bool,
    /// The definition with the value, as `url|version#id`.
    pub context: &'a str,
}

/// The parts of data types that Java compares: the name of each, the type of its value, and the
/// name that paths in messages have for it.
// JAVA-BUG(fields-written-by-hand): Java has these lists by hand, and some parts are missing: `type`, `district` and
// `period` of an address, `rank`, `creation`,
// `code` of a timing, and in R5 those of an attachment for its size. Right would be to go through the parts of the
// pattern.
const PARTS: &[(&str, &[(&str, &str, &str)])] = &[
    ("Quantity", &[
        ("value", "decimal", "value"),
        ("comparator", "code", "comparator"),
        ("unit", "string", "unit"),
        ("system", "uri", "system"),
        ("code", "code", "code"),
    ]),
    ("Address", &[
        ("use", "code", "use"),
        ("text", "string", "text"),
        ("city", "string", "city"),
        ("state", "string", "state"),
        ("country", "string", "country"),
        // JAVA-BUG(fixed-postal-code): the child `zip` is looked for, which does not exist. Right would be
        // `postalCode`.
        ("zip", "string", "postalCode"),
    ]),
    ("ContactPoint", &[
        ("system", "code", "system"),
        ("value", "string", "value"),
        ("use", "code", "use"),
        ("period", "Period", "period"),
    ]),
    ("Attachment", &[
        ("contentType", "code", "contentType"),
        ("language", "code", "language"),
        ("data", "base64Binary", "data"),
        ("url", "uri", "url"),
        ("size", "integer64", "size"),
        ("hash", "base64Binary", "hash"),
        ("title", "string", "title"),
    ]),
    ("Identifier", &[
        ("use", "code", "use"),
        ("type", "CodeableConcept", "type"),
        ("system", "uri", "system"),
        ("value", "string", "value"),
        ("period", "Period", "period"),
        ("assigner", "Reference", "assigner"),
    ]),
    ("Coding", &[
        ("system", "uri", "system"),
        ("version", "string", "version"),
        ("code", "code", "code"),
        ("display", "string", "display"),
        ("userSelected", "boolean", "userSelected"),
    ]),
    ("HumanName", &[("use", "code", "use"), ("text", "string", "text"), ("period", "Period", "period")]),
    ("Period", &[("start", "dateTime", "start"), ("end", "dateTime", "end")]),
    ("Range", &[("low", "Quantity", "low"), ("high", "Quantity", "high")]),
    ("Ratio", &[("numerator", "Quantity", "numerator"), ("denominator", "Quantity", "denominator")]),
    ("Reference", &[
        ("reference", "string", "reference"),
        ("type", "uri", "type"),
        ("identifier", "Identifier", "identifier"),
        ("display", "string", "display"),
    ]),
    ("Timing", &[("repeat", "Timing.repeat", "value")]),
];

const SAMPLED_DATA: &[(&str, &str)] = &[
    ("factor", "decimal"),
    ("lowerLimit", "decimal"),
    ("upperLimit", "decimal"),
    ("dimensions", "positiveInt"),
    ("data", "string"),
];

/// The element `name` of a value held as JSON.
fn part<'a>(value: &'a Node, name: &'a str, type_name: &'a str) -> Option<Choice<'a>> {
    let choice = Choice { property: name, type_name, value: value.get(name), extra: tree::extra(value, name) };
    (choice.value.is_some() || choice.extra.is_some()).then_some(choice)
}

/// The items of a repeating element.
fn items<'a>(value: &'a Node, name: &'a str, type_name: &'a str) -> Vec<Choice<'a>> {
    let (values, extras) = (value.list(name), tree::extra(value, name).map_or(&[][..], |e| e.as_array().unwrap_or(&[])));
    (0..values.len().max(extras.len()))
        .map(|i| Choice { property: name, type_name, value: values.get(i), extra: extras.get(i) })
        .collect()
}

fn is_absent(fixed: Option<&Choice>) -> bool {
    fixed.is_none_or(|f| f.value.is_none_or(tree::is_empty) && f.extra.is_none_or(tree::is_empty))
}

impl Validator {
    /// Checks that an element has a fixed value, or fits a pattern. `name` is what a missing
    /// element is called, and `parent` where to report that it is missing.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_fixed(
        &self,
        m: &mut Messages,
        path: &str,
        el: Option<&El>,
        fixed: Option<Choice>,
        from: &Fixed,
        name: Option<&str>,
        parent: Option<&El>,
    ) -> Result<bool> {
        let Some(el) = el else {
            if is_absent(fixed.as_ref()) {
                return Ok(true);
            }
            let (line, col) = parent.map_or((-1, -1), |p| (p.line, p.col));
            let at = Place::new(line, col, path);
            return Ok(rule!(m, "value", at, false, "Profile_VAL_MissingElement", name, from.source));
        };
        let Some(fixed) = fixed.filter(|f| !is_absent(Some(f))) else {
            let what = if from.is_pattern { "pattern" } else { "fixed value" };
            return Ok(rule!(m, "value", (el, path), from.is_pattern, "Profile_VAL_NotAllowed", &el.name, what));
        };
        let ok = if fixed.type_name == "integer64" {
            // JAVA-BUG(fixed-money-and-integer64): there is no case for integer64, so a fixed value always is an error.
            // Right would be to compare the values.
            rule!(m, "exception", (el, path), false, "Internal_INT_Bad_Type", fixed.type_name)
        } else if fixed.is_primitive() {
            let actual = el.primitive_value();
            let wanted = fixed.text();
            let same = match wanted {
                None => actual.as_deref().is_none_or(str::is_empty) || wanted.is_none(),
                Some(w) => actual.as_deref() == Some(w),
            };
            rule!(m, "value", (el, path), same, "_DT_Fixed_Wrong", actual, wanted, from.context)
        } else {
            self.check_fixed_parts(m, path, el, &fixed, from)?
        };
        Ok(self.check_fixed_extensions(m, path, el, &fixed, from)? && ok)
    }

    fn check_fixed_parts(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        fixed: &Choice,
        from: &Fixed,
    ) -> Result<bool> {
        let empty = tree::object();
        let value = fixed.value.unwrap_or(&empty);
        let mut ok = true;
        // SimpleQuantity and the like are written as what they specialize.
        let type_name = match fixed.type_name {
            "Age" | "Distance" | "Duration" | "Count" | "SimpleQuantity" => "Quantity",
            t => t,
        };
        if let Some((_, parts)) = PARTS.iter().find(|(t, _)| *t == type_name) {
            for (step, part_type, wanted) in *parts {
                let at = format!("{path}.{step}");
                let child = el.child(step);
                ok &= self.check_fixed(
                    m, &at, child.as_ref(), part(value, if *step == "repeat" { step } else { wanted }, part_type), from, Some(wanted), Some(el),
                )?;
            }
        }
        match type_name {
            "Address" => ok &= self.check_fixed_lines(m, path, el, value, from)?,
            "CodeableConcept" => ok &= self.check_fixed_concept(m, path, el, value, from)?,
            "HumanName" => ok &= self.check_fixed_name(m, path, el, value, from)?,
            "SampledData" => ok &= self.check_fixed_samples(m, path, el, value, from)?,
            "Timing" => {
                let (events, wanted) = (el.children_named("event"), items(value, "event", "dateTime"));
                let converted: Vec<Option<Node>> = wanted.iter().map(|w| self.stu3_event(w)).collect();
                let wanted: Vec<Choice> = match Release::of(&self.context.version).is_some_and(|r| r <= Release::R3) {
                    true => wanted.iter().zip(&converted)
                        .map(|(w, value)| Choice { value: value.as_ref(), extra: None, ..*w })
                        .collect(),
                    false => wanted,
                };
                let same = events.len() == wanted.len();
                let id = "Bundle_MSG_Event_Count";
                let counts = (wanted.len().to_string(), events.len().to_string());
                ok &= rule!(m, "value", (el, path), same, id, counts.0, counts.1);
                if same {
                    ok &= self.check_each(m, &format!("{path}.event"), el, &events, wanted, from, "event")?;
                }
            }
            t if PARTS.iter().any(|(n, _)| *n == t) => {}
            // JAVA-BUG(fixed-money-and-integer64): there is no case for Money either.
            t => ok &= rule!(m, "exception", (el, path), false, "Internal_INT_Bad_Type", t),
        }
        Ok(ok)
    }

    /// An event of a Timing in a profile for STU3 as Java's conversion leaves it: a moment to the second, in the time
    /// zone that it runs in, without extensions.
    fn stu3_event(&self, event: &Choice) -> Option<Node> {
        convert::event_in(event.text()?, self.context.time_zone).map(|t| tree::string(&t))
    }

    #[allow(clippy::too_many_arguments)]
    fn check_each(
        &self,
        m: &mut Messages,
        path: &str,
        parent: &El,
        found: &[El],
        wanted: Vec<Choice>,
        from: &Fixed,
        name: &str,
    ) -> Result<bool> {
        let mut ok = true;
        for (el, w) in found.iter().zip(wanted) {
            ok &= self.check_fixed(m, path, Some(el), Some(w), from, Some(name), Some(parent))?;
        }
        Ok(ok)
    }

    /// Looks for an element that fits the wanted value. If there is none, says why for each.
    #[allow(clippy::too_many_arguments)]
    fn any_fits(
        &self,
        m: &Messages,
        path: &str,
        parent: &El,
        found: &[El],
        wanted: Choice,
        from: &Fixed,
        name: &str,
    ) -> Result<std::result::Result<(), String>> {
        let mut why = Vec::new();
        for el in found {
            let mut own = m.fork();
            self.check_fixed(&mut own, path, Some(el), Some(wanted), from, Some(name), Some(parent))?;
            if !own.has_errors() {
                return Ok(Ok(()));
            }
            why.extend(own.list.iter().map(java_text));
        }
        Ok(Err(java_list(&why)))
    }

    fn check_fixed_lines(&self, m: &mut Messages, path: &str, el: &El, value: &Node, from: &Fixed) -> Result<bool> {
        let (lines, wanted) = (el.children_named("line"), items(value, "line", "string"));
        let enough = if from.is_pattern { lines.len() >= wanted.len() } else { lines.len() == wanted.len() };
        let counts = (wanted.len().to_string(), lines.len().to_string());
        if !rule!(m, "value", (el, path), enough, "Fixed_Type_Checks_DT_Address_Line", counts.0, counts.1) {
            return Ok(false);
        }
        let at = format!("{path}.line");
        if !from.is_pattern {
            return self.check_each(m, &at, el, &lines, wanted, from, "line");
        }
        // Java reports a line that is not found to a list that it then drops.
        let mut ok = true;
        for w in wanted {
            ok &= self.any_fits(m, &at, el, &lines, w, from, "line")?.is_ok();
        }
        Ok(ok)
    }

    fn check_fixed_concept(&self, m: &mut Messages, path: &str, el: &El, value: &Node, from: &Fixed) -> Result<bool> {
        let at = format!("{path}.text");
        let text = el.child("text");
        let mut ok =
            self.check_fixed(m, &at, text.as_ref(), part(value, "text", "string"), from, Some("text"), Some(el))?;
        let (codings, wanted) = (el.children_named("coding"), items(value, "coding", "Coding"));
        let enough = if from.is_pattern { codings.len() >= wanted.len() } else { codings.len() == wanted.len() };
        let counts = (wanted.len().to_string(), codings.len().to_string());
        if !rule!(m, "value", (el, path), enough, "Terminology_TX_Coding_Count", counts.0, counts.1) {
            return Ok(false);
        }
        let at = format!("{path}.coding");
        if !from.is_pattern {
            return Ok(self.check_each(m, &at, el, &codings, wanted, from, "coding")? && ok);
        }
        for w in wanted {
            let Err(why) = self.any_fits(m, &at, el, &codings, w, from, "coding")? else { continue };
            let text = |name: &str| w.value.and_then(|v| v.get(name)?.primitive_text());
            let (system, code, display) = (text("system"), text("code"), text("display"));
            ok = match text("userSelected") {
                Some(selected) => {
                    let id = "TYPE_CHECKS_PATTERN_CC_US";
                    rule!(m, "value", (el, path), false, id, system, code, display, from.source, why, selected)
                }
                None => {
                    let id = "TYPE_CHECKS_PATTERN_CC";
                    rule!(m, "value", (el, path), false, id, system, code, display, from.source, why)
                }
            };
        }
        Ok(ok)
    }

    fn check_fixed_name(&self, m: &mut Messages, path: &str, el: &El, value: &Node, from: &Fixed) -> Result<bool> {
        let mut ok = true;
        // Java adds each kind of part to the same list, so the later counts include the earlier.
        let mut found: Vec<El> = Vec::new();
        let family = part(value, "family", "string").filter(|f| !is_absent(Some(f)));
        if !from.is_pattern || family.is_some() {
            found.extend(el.children_named("family"));
            let counts = (if family.is_some() { "1" } else { "0" }, found.len().to_string());
            let same = !found.is_empty() == family.is_some();
            if rule!(m, "value", (el, path), same, "Fixed_Type_Checks_DT_Name_Family", counts.0, counts.1) {
                let wanted = found.iter().filter_map(|_| family).collect();
                ok &= self.check_each(m, &format!("{path}.family"), el, &found, wanted, from, "family")?;
            } else {
                ok = false;
            }
        }
        for (name, id) in [
            ("given", "Fixed_Type_Checks_DT_Name_Given"),
            ("prefix", "Fixed_Type_Checks_DT_Name_Prefix"),
            ("suffix", "Fixed_Type_Checks_DT_Name_Suffix"),
        ] {
            let wanted = items(value, name, "string");
            if from.is_pattern && wanted.iter().all(|w| is_absent(Some(w))) {
                continue;
            }
            found.extend(el.children_named(name));
            let same = found.len() == wanted.len();
            let counts = (wanted.len().to_string(), found.len().to_string());
            if rule!(m, "value", (el, path), same, id, counts.0, counts.1) {
                ok &= self.check_each(m, &format!("{path}.{name}"), el, &found, wanted, from, name)?;
            } else {
                ok = false;
            }
        }
        Ok(ok)
    }

    fn check_fixed_samples(&self, m: &mut Messages, path: &str, el: &El, value: &Node, from: &Fixed) -> Result<bool> {
        let mut parts = vec![("origin", "origin", part(value, "origin", "Quantity"))];
        // The definition has the R6 names whatever the version of the content is.
        let interval = part(value, "interval", "decimal").or_else(|| part(value, "period", "decimal"));
        if self.is_r5_plus() {
            parts.push(("period", "interval", interval));
            parts.push(("period", "intervalUnit", part(value, "intervalUnit", "code")));
        } else {
            parts.push(("period", "period", interval));
        }
        parts.extend(SAMPLED_DATA.iter().map(|(name, t)| (*name, *name, part(value, name, t))));
        let mut ok = true;
        for (step, name, wanted) in parts {
            let at = format!("{path}.{name}");
            ok &= self.check_fixed(m, &at, el.child(step).as_ref(), wanted, from, Some(name), Some(el))?;
        }
        Ok(ok)
    }

    fn check_fixed_extensions(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        fixed: &Choice,
        from: &Fixed,
    ) -> Result<bool> {
        let found = el.children_named("extension");
        let holder = if fixed.is_primitive() { fixed.extra } else { fixed.value };
        let wanted = holder.map_or(&[][..], |h| h.list("extension"));
        if wanted.is_empty() {
            let allowed = found.is_empty() || from.is_pattern;
            return Ok(rule!(m, "value", (el, path), allowed, "Extension_EXT_Fixed_Banned"));
        }
        let counts = (wanted.len().to_string(), found.len().to_string());
        let same = found.len() == wanted.len();
        if !rule!(m, "value", (el, path), same, "Extension_EXT_Count_Mismatch", counts.0, counts.1) {
            return Ok(false);
        }
        let mut ok = true;
        for e in wanted {
            let url = e.str_at("url").filter(|u| !u.is_empty());
            if url.is_none() && !found.is_empty() {
                return Err(null_pointer("String.equals(Object)", "\"urlSimple\""));
            }
            let match_ = found.iter().find(|f| f.text("url").as_deref() == url);
            ok &= rule!(m, "value", (el, path), match_.is_some(), "Extension_EXT_Count_NotFound", url);
            let Some(found) = match_ else { continue };
            // JAVA-BUG(fixed-value-with-an-extension): the value is looked for in the first extension of this one. Java stops if
            // there is none, and ours goes on with the right one, that of the extension itself.
            let inner = found.child("extension");
            let holder = inner.as_ref().unwrap_or(found);
            let own = Fixed { is_pattern: false, ..*from };
            let value = holder.child("value");
            ok &= self.check_fixed(m, path, value.as_ref(), tree::choice(e, "value"), &own, Some("extension.value"), Some(holder))?;
        }
        Ok(ok)
    }
}

/// A message as Java's `toString` writes it.
fn java_text(m: &ValidationMessage) -> String {
    let level = m.severity.code().to_uppercase();
    let code = m.code.replace('-', "").to_uppercase();
    let location = m.location.as_deref().unwrap_or("<null>");
    format!("ValidationMessage[level={level},type={code},location={location},message={}]", m.text)
}
