//! What a LOINC code says about the observation that uses it, as in Java's `LoincObservationRules`.

use crate::fhirpath::ucum;
use crate::terminology::cache::Properties;
use crate::terminology::model::Coding;
use crate::validator::{Result, Validator};

pub const LOINC: &str = "http://loinc.org";
pub const UCUM: &str = "http://unitsofmeasure.org";
const LOOKUP: [&str; 7] =
    ["PROPERTY", "EXAMPLE_UCUM_UNITS", "SCALE_TYP", "ORDER_OBS", "PanelType", "UNITSREQUIRED", "TIME_ASPCT"];

/// What a value of the PROPERTY axis measures.
struct Property {
    /// A unit it is measured in. Others can be converted to it.
    unit: &'static str,
    name: &'static str,
    /// Whether its units are of moles. UCUM treats a mole as a number, so it cannot tell mmol/L from
    /// 10*9/L.
    is_substance: Option<bool>,
}

fn property(code: &str) -> Option<Property> {
    let (unit, name, is_substance) = match code {
        "MCnc" => ("g/L", "mass concentration", Some(false)),
        "SCnc" => ("mol/L", "substance concentration", Some(true)),
        "NCnc" => ("/L", "number concentration", Some(false)),
        "CCnc" => ("kat/L", "catalytic concentration", None),
        "MCnt" => ("g/kg", "mass content", Some(false)),
        "SCnt" => ("mol/kg", "substance content", Some(true)),
        "CCnt" => ("kat/kg", "catalytic content", None),
        "Mass" => ("g", "mass", Some(false)),
        "Sub" => ("mol", "amount of substance", Some(true)),
        "Vol" => ("L", "volume", None),
        "Len" => ("m", "length", None),
        "Area" => ("m2", "area", None),
        "Time" => ("s", "time", None),
        "Pres" => ("Pa", "pressure", None),
        "MRat" => ("g/s", "mass rate", Some(false)),
        "SRat" => ("mol/s", "substance rate", Some(true)),
        "VRat" => ("L/s", "volume rate", None),
        "CRat" => ("kat", "catalytic rate", None),
        "Vel" => ("m/s", "velocity", None),
        "Freq" => ("/s", "frequency", None),
        "Visc" => ("Pa.s", "viscosity", None),
        "MFr" | "SFr" | "NFr" | "VFr" | "CFr" | "MRto" | "SRto" | "NRto" | "VRto" => {
            ("1", "a ratio or fraction", None)
        }
        _ => return None,
    };
    Some(Property { unit, name, is_substance })
}

/// Scales that limit the type of the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Quantitative,
    Coded,
    Narrative,
    Document,
}

impl Scale {
    pub fn allows(self, kind: &str) -> bool {
        let is_measured = matches!(kind, "Quantity" | "Range" | "Ratio" | "SampledData");
        match self {
            Scale::Quantitative => !matches!(kind, "CodeableConcept" | "string" | "boolean"),
            Scale::Coded => !is_measured,
            Scale::Narrative => !is_measured && !matches!(kind, "boolean" | "integer"),
            Scale::Document => matches!(kind, "SampledData" | "Attachment"),
        }
    }

    pub fn read(name: &str) -> Option<Scale> {
        Some(match name {
            "Qn" => Scale::Quantitative,
            "Ord" | "Nom" => Scale::Coded,
            "Nar" => Scale::Narrative,
            "Doc" => Scale::Document,
            _ => return None, // others take more than one type of value
        })
    }
}

/// A LOINC code, with what the terminology server says about it.
pub struct LoincCode {
    version: Option<String>,
    /// The code and its display, for messages.
    pub label: String,
    properties: Properties,
}

impl LoincCode {
    fn all(&self, name: &str) -> &[String] {
        self.properties.iter().find(|(n, _)| n == name).map_or(&[], |(_, v)| v)
    }

    fn first(&self, name: &str) -> Option<&str> {
        self.all(name).first().map(String::as_str)
    }

    /// What kind of panel this is, if it is one.
    pub fn panel_type(&self) -> Option<&str> {
        self.first("PanelType")
    }

    pub fn is_order_only(&self) -> bool {
        self.first("ORDER_OBS") == Some("Order") && self.panel_type().is_none()
    }

    pub fn needs_units(&self) -> bool {
        self.first("UNITSREQUIRED") == Some("Y")
    }
}

/// A unit that does not go with a code. The property and its name are absent if only the example unit
/// says so.
pub struct UnitProblem {
    pub property: Option<(&'static str, String)>,
    pub expected: String,
}

impl Validator {
    /// Asks the terminology server about a code; `None` if it is not known.
    pub(super) fn loinc_code(
        &self,
        code: &str,
        version: Option<String>,
        display: Option<String>,
    ) -> Result<Option<LoincCode>> {
        let options = &self.settings.terminology;
        let found = self.terminology.lookup_properties(options, LOINC, version.as_deref(), code, &LOOKUP)?;
        let label = display.map_or_else(|| code.to_string(), |d| format!("{code} ('{d}')"));
        Ok(found.map(|properties| LoincCode { version, label, properties }))
    }

    /// The name of the LOINC Part on an axis, such as `Qn` for the scale LP7753-9. Servers give the
    /// Part's code or its name.
    fn loinc_part(&self, code: &LoincCode, axis: &str) -> Result<Option<String>> {
        let Some(value) = code.first(axis) else { return Ok(None) };
        if !value.starts_with("LP") {
            return Ok(Some(value.to_string()));
        }
        let part = Coding::new(Some(LOINC), code.version.as_deref(), Some(value));
        let result = self.terminology.validate_coding(&self.settings.terminology, &part, None)?;
        Ok(result.display().filter(|_| result.is_ok()).map(str::to_string))
    }

    pub(super) fn loinc_scale(&self, code: &LoincCode) -> Result<Option<String>> {
        self.loinc_part(code, "SCALE_TYP")
    }

    /// The time aspect, such as `Pt` for a point in time or `24H`.
    pub(super) fn loinc_time(&self, code: &LoincCode) -> Result<Option<String>> {
        self.loinc_part(code, "TIME_ASPCT")
    }

    /// Checks that a UCUM unit is of what the code measures, going by the example units if there are
    /// any, and by the property. `None` if it is, or if that cannot be told.
    pub(super) fn unit_problem(&self, code: &LoincCode, unit: &str) -> Result<Option<UnitProblem>> {
        if is_arbitrary(unit) {
            return Ok(None);
        }
        let examples = code.all("EXAMPLE_UCUM_UNITS").iter().flat_map(|s| s.split(';'));
        let examples: Vec<&str> =
            examples.map(|u| u.trim_matches(|c| c <= ' ')).filter(|u| !u.is_empty() && !is_arbitrary(u)).collect();
        let name = self.loinc_part(code, "PROPERTY")?;
        let property = name.as_deref().and_then(property);
        let problem = |expected: &str| UnitProblem {
            property: property.as_ref().map(|p| (p.name, name.clone().unwrap_or_default())),
            expected: expected.to_string(),
        };
        let comparable: Vec<bool> = examples.iter().filter_map(|e| ucum::is_comparable(e, unit).ok()).collect();
        if !comparable.is_empty() && !comparable.contains(&true) {
            return Ok(Some(problem(examples[0])));
        }
        let Some(p) = &property else { return Ok(None) };
        let fits = !examples.is_empty() || ucum::is_comparable(p.unit, unit).unwrap_or(true);
        let same_kind = p.is_substance.is_none_or(|s| s == is_moles(unit));
        let expected = examples.first().unwrap_or(&p.unit);
        Ok((!fits || !same_kind).then(|| problem(expected)))
    }
}

/// Units such as `[IU]` measure nothing that can be compared.
fn is_arbitrary(unit: &str) -> bool {
    unit.contains("U]")
}

/// A number of hours, such as `24H`.
pub fn is_hours(time: &str) -> bool {
    time.strip_suffix('H').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a unit is of moles, equivalents or osmoles, apart from its annotations.
fn is_moles(unit: &str) -> bool {
    let unit = remove_delimited(&remove_delimited(unit, '{', '}'), '[', ']');
    unit.contains("mol") || unit.contains("eq") || unit.contains("osm")
}

fn remove_delimited(s: &str, open: char, close: char) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once(open) {
        let Some((_, end)) = after.split_once(close) else { break };
        out += before;
        rest = end;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_moles_from_counts() {
        assert!(is_moles("mmol/L") && is_moles("meq/L") && !is_moles("10*9/L"));
        assert!(!is_moles("{mol}/L") && !is_moles("[eq]") && is_moles("{mol"));
        assert_eq!(remove_delimited("a{b}c{d}e{f", '{', '}'), "ace{f");
    }

    #[test]
    fn reads_scales_and_times() {
        assert!(is_hours("24H") && !is_hours("H") && !is_hours("12Mo") && !is_hours("Pt"));
        assert!(Scale::Quantitative.allows("dateTime") && !Scale::Quantitative.allows("string"));
        assert!(Scale::Document.allows("SampledData") && !Scale::Document.allows("string"));
        assert_eq!(Scale::read("OrdQn"), None);
    }
}
