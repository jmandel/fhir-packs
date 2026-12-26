//! Observation, as in Java's `ObservationValidator`: what it should have, and whether it fits its LOINC
//! code.

use super::loinc_rules::{is_hours, LoincCode, Scale, LOINC, UCUM};
use crate::message::Severity;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::settings::Advice;
use crate::validator::{Result, Validator};
use crate::{check_as, hint, warning};
use std::rc::Rc;

impl Validator {
    pub(super) fn check_observation(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        let has_subject = el.has_child("subject");
        ok &= self.advise_observer(m, el, path, has_subject, "All_observations_should_have_a_subject", "");
        let has_performer = !el.children_named("performer").is_empty();
        ok &= self.advise_observer(m, el, path, has_performer, "All_observations_should_have_a_performer", "");
        let times = ["effectiveDateTime", "effectivePeriod", "effectiveTiming", "effectiveInstant"];
        let has_time = times.iter().any(|t| el.has_child(t));
        let id = "All_observations_should_have_an_effectiveDateTime_or_an_effectivePeriod";
        ok &= self.advise_observer(m, el, path, has_time, id, &el.property.type_summary());

        let codes = self.loinc_codes(el)?;
        for code in &codes {
            self.check_against_loinc(m, el, path, code)?;
        }
        self.check_loinc_value(m, el, path, &codes)?;
        for (i, component) in el.children_named("component").iter().enumerate() {
            let path = path.push(&self.context, component.clone(), Some(i), None, None);
            self.check_loinc_value(m, component, &path, &self.loinc_codes(component)?)?;
        }
        Ok(ok)
    }

    /// Reports something that is not best practice. Only an error makes the content invalid.
    fn advise_observer(&self, m: &mut Messages, el: &El, path: &Path, holds: bool, id: &str, arg: &str) -> bool {
        let severity = match self.settings.best_practice {
            Advice::Ignore => return true,
            Advice::Hint => Severity::Information,
            Advice::Warning => Severity::Warning,
            Advice::Error => Severity::Error,
        };
        check_as!(severity, m, "invalid", (el, path.literal()), holds, id, arg) || severity != Severity::Error
    }

    /// The LOINC codes that the terminology server knows in the code of an observation or component,
    /// with the code element.
    fn loinc_codes(&self, owner: &El) -> Result<Vec<(El, LoincCode)>> {
        let mut found = Vec::new();
        let Some(concept) = owner.child("code") else { return Ok(found) };
        for coding in concept.children_named("coding") {
            let Some(code) = coding.text("code") else { continue };
            if coding.text("system").as_deref() == Some(LOINC) {
                let known = self.loinc_code(&code, coding.text("version"), coding.text("display"))?;
                found.extend(known.map(|k| (concept.clone(), k)));
            }
        }
        Ok(found)
    }

    /// Checks that a panel has its results in other observations or components, that the code is for
    /// results, and that the time is a point or a period as the code says.
    fn check_against_loinc(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        (concept, code): &(El, LoincCode),
    ) -> Result<()> {
        let at = (concept, format!("{}.code", path.literal()));
        let place = |child: &El| path.push(&self.context, child.clone(), None, None, None);
        if let Some(panel) = code.panel_type() {
            if let Some(value) = el.child("value") {
                let id = "OBSERVATION_LOINC_PANEL_VALUE";
                warning!(m, "business-rule", &place(&value), false, id, &code.label, panel);
            } else {
                let results = ["hasMember", "component", "dataAbsentReason"];
                let has_results = results.iter().any(|r| !el.children_named(r).is_empty());
                warning!(m, "business-rule", at, has_results, "OBSERVATION_LOINC_PANEL_EMPTY", &code.label, panel);
            }
        } else {
            warning!(m, "business-rule", at, !code.is_order_only(), "OBSERVATION_LOINC_ORDER_ONLY", &code.label);
        }

        let Some(effective) = el.child("effective") else { return Ok(()) };
        let time = || self.loinc_time(code);
        match effective.fhir_type(&self.context).as_str() {
            "Period" if time()?.as_deref() == Some("Pt") => {
                // One that starts and ends at the same time, or is open, is a point in time.
                let (start, end) = (effective.text("start"), effective.text("end"));
                let is_point = start.is_none() || end.is_none() || start == end;
                hint!(m, "business-rule", &place(&effective), is_point, "OBSERVATION_LOINC_TIME_POINT", &code.label);
            }
            "dateTime" | "instant" => {
                if let Some(period) = time()?.filter(|t| is_hours(t)) {
                    let id = "OBSERVATION_LOINC_TIME_PERIOD";
                    hint!(m, "business-rule", &place(&effective), false, id, &code.label, period);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Checks the type and unit of the value of an observation or component. A panel should not have a
    /// value at all, which is reported elsewhere.
    fn check_loinc_value(&self, m: &mut Messages, owner: &El, path: &Rc<Path>, codes: &[(El, LoincCode)]) -> Result<()> {
        let Some(value) = owner.child("value") else { return Ok(()) };
        let path = path.push(&self.context, value.clone(), None, None, None);
        let kind = value.fhir_type(&self.context);
        for (_, code) in codes.iter().filter(|(_, c)| c.panel_type().is_none()) {
            if self.check_loinc_scale(m, &path, &kind, code)? && kind == "Quantity" {
                self.check_loinc_unit(m, &path, &value, code)?;
            }
        }
        Ok(())
    }

    fn check_loinc_scale(&self, m: &mut Messages, path: &Rc<Path>, kind: &str, code: &LoincCode) -> Result<bool> {
        let Some(name) = self.loinc_scale(code)? else { return Ok(true) };
        let Some(scale) = Scale::read(&name).filter(|s| !s.allows(kind)) else { return Ok(true) };
        let (r, label) = ("business-rule", &code.label);
        Ok(match scale {
            Scale::Quantitative => warning!(m, r, path, false, "OBSERVATION_LOINC_SCALE_QN", label, kind),
            Scale::Coded => warning!(m, r, path, false, "OBSERVATION_LOINC_SCALE_CODED", label, name, kind),
            Scale::Narrative => warning!(m, r, path, false, "OBSERVATION_LOINC_SCALE_NAR", label, kind),
            Scale::Document => warning!(m, r, path, false, "OBSERVATION_LOINC_SCALE_DOC", label),
        })
    }

    fn check_loinc_unit(&self, m: &mut Messages, path: &Rc<Path>, value: &El, code: &LoincCode) -> Result<()> {
        let r = "business-rule";
        let unit = value.text("code").filter(|_| value.text("system").as_deref() == Some(UCUM));
        let given = unit.is_some() || !code.needs_units();
        warning!(m, r, path, given, "OBSERVATION_LOINC_UNITS_REQUIRED", &code.label);
        let Some(unit) = unit else { return Ok(()) };
        if let Some(p) = self.unit_problem(code, &unit)? {
            match p.property {
                Some((name, property)) => {
                    let id = "OBSERVATION_LOINC_UNITS_PROPERTY";
                    warning!(m, r, path, false, id, &code.label, name, property, p.expected, unit)
                }
                None => {
                    warning!(m, r, path, false, "OBSERVATION_LOINC_UNITS_EXAMPLE", &code.label, p.expected, unit)
                }
            };
        }
        Ok(())
    }
}
