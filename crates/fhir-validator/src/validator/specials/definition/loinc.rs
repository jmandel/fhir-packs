//! `ObservationProfileValidator`: what a profile on Observation allows, against what LOINC says about
//! the codes that it fixes. Only contradictions are reported, as instances are checked anyway.

use super::super::super::report::Messages;
use super::super::super::{Result, Structure, Validator};
use super::super::loinc_rules::{is_hours, LoincCode, Scale, LOINC, UCUM};
use super::fixed_codes::{fixed_value, FixedCodes};
use crate::definitions::ElementDefinition;
use crate::tree;
use crate::{hint, warning};

const RULE: &str = "business-rule";

fn types(e: &ElementDefinition) -> Vec<&str> {
    let mut codes: Vec<&str> = Vec::new();
    for t in &e.types {
        if !codes.contains(&t.code.as_str()) {
            codes.push(&t.code);
        }
    }
    codes
}

impl Validator {
    pub(super) fn check_loinc_profile(&self, m: &mut Messages, sd: &Structure, at: &str) -> Result<()> {
        let fixed = FixedCodes::new(sd);
        for c in self.fixed_loinc_codes(&fixed, "Observation.code")? {
            self.check_loinc_use(m, &fixed, &c, at)?;
            self.check_loinc_profile_value(m, &fixed, "Observation", &c, at)?;
        }
        for component in fixed.slices("Observation.component") {
            for c in self.fixed_loinc_codes(&fixed, &format!("{}.code", component.id))? {
                self.check_loinc_profile_value(m, &fixed, &component.id, &c, at)?;
            }
        }
        Ok(())
    }

    fn fixed_loinc_codes(&self, fixed: &FixedCodes, id: &str) -> Result<Vec<LoincCode>> {
        let mut found = Vec::new();
        for c in fixed.codes(id, LOINC, true) {
            found.extend(self.loinc_code(c.code.as_deref().unwrap_or_default(), c.version, c.display)?);
        }
        Ok(found)
    }

    /// Checks panels, codes for orders and the time.
    fn check_loinc_use(&self, m: &mut Messages, fixed: &FixedCodes, code: &LoincCode, at: &str) -> Result<()> {
        let label = &code.label;
        if let Some(panel) = code.panel_type() {
            let has_value = fixed.get("Observation.value[x]").is_some_and(|v| v.min() > 0);
            warning!(m, RULE, at, !has_value, "SD_LOINC_PANEL_VALUE", label, panel);
            let closed = |id: &str| fixed.get(id).is_some_and(|e| e.prohibited());
            let is_empty = closed("Observation.hasMember") && closed("Observation.component");
            warning!(m, RULE, at, !is_empty, "SD_LOINC_PANEL_EMPTY", label, panel);
        } else {
            warning!(m, RULE, at, !code.is_order_only(), "SD_LOINC_ORDER_ONLY", label);
        }
        let effective = fixed.get("Observation.effective[x]").filter(|e| !e.prohibited() && !e.types.is_empty());
        let Some(effective) = effective else { return Ok(()) };
        let types = types(effective);
        match self.loinc_time(code)?.as_deref() {
            Some("Pt") => {
                hint!(m, RULE, at, types != ["Period"], "SD_LOINC_TIME_POINT", label);
            }
            Some(time) if is_hours(time) => {
                let fits = types.contains(&"Period") || !types.iter().any(|t| matches!(*t, "dateTime" | "instant"));
                hint!(m, RULE, at, fits, "SD_LOINC_TIME_PERIOD", label, time);
            }
            _ => {}
        }
        Ok(())
    }

    /// Checks the type and unit of the value of the observation, or of a component.
    fn check_loinc_profile_value(
        &self,
        m: &mut Messages,
        fixed: &FixedCodes,
        owner: &str,
        code: &LoincCode,
        at: &str,
    ) -> Result<()> {
        let id = format!("{owner}.value[x]");
        let value = fixed.get(&id).filter(|v| !v.prohibited() && !v.types.is_empty());
        let Some(value) = value.filter(|_| code.panel_type().is_none()) else { return Ok(()) };
        let (label, types) = (&code.label, types(value));
        if let Some(name) = self.loinc_scale(code)? {
            if let Some(scale) = Scale::read(&name).filter(|s| !types.iter().any(|t| s.allows(t))) {
                let list = types.join(" or ");
                match scale {
                    Scale::Quantitative => warning!(m, RULE, at, false, "SD_LOINC_SCALE_QN", label, list),
                    Scale::Coded => warning!(m, RULE, at, false, "SD_LOINC_SCALE_CODED", label, name, list),
                    Scale::Narrative => warning!(m, RULE, at, false, "SD_LOINC_SCALE_NAR", label, list),
                    Scale::Document => warning!(m, RULE, at, false, "SD_LOINC_SCALE_DOC", label),
                };
                return Ok(());
            }
        }
        if !types.contains(&"Quantity") {
            return Ok(());
        }
        let (system, unit) = fixed_unit(fixed, &id);
        if let Some(system) = system.as_ref().filter(|s| *s != UCUM) {
            warning!(m, RULE, at, !code.needs_units(), "SD_LOINC_UNITS_REQUIRED", label, system);
        } else if let Some(unit) = &unit {
            if let Some(p) = self.unit_problem(code, unit)? {
                match &p.property {
                    Some((name, property)) => {
                        let id = "SD_LOINC_UNITS_PROPERTY";
                        warning!(m, RULE, at, false, id, label, *name, property, &p.expected, unit)
                    }
                    None => warning!(m, RULE, at, false, "SD_LOINC_UNITS_EXAMPLE", label, &p.expected, unit),
                };
            }
        }
        Ok(())
    }
}

/// The system and code of the unit that a profile fixes, on the Quantity or in it.
fn fixed_unit(fixed: &FixedCodes, id: &str) -> (Option<String>, Option<String>) {
    let (mut system, mut unit) = (None, None);
    for e in fixed.list {
        crate::budget::look();
        let rest = e.id.strip_prefix(id);
        if !rest.is_some_and(|r| r.is_empty() || r.starts_with('.') || r.starts_with(":valueQuantity")) {
            continue;
        }
        let Some(value) = fixed_value(e) else { continue };
        if value.type_name == "Quantity" {
            let part = |name: &str, known: Option<String>| match value.value {
                // One with only an id or extensions takes away what was known, as it is there for Java.
                Some(v) if tree::has(v, name) => v.str_at(name).map(str::to_string),
                _ => known,
            };
            (system, unit) = (part("system", system), part("code", unit));
        } else if let Some(text) = value.text().filter(|_| value.is_primitive()) {
            if e.path.ends_with(".value[x].system") {
                system = Some(text.to_string());
            } else if e.path.ends_with(".value[x].code") {
                unit = Some(text.to_string());
            }
        }
    }
    (system, unit)
}
