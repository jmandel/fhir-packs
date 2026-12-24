//! What SNOMED CT says about a concept, and whether that fits where the concept is used, as in Java's
//! `SnomedRules`.

use super::SNOMED;
use crate::i18n::Arg;
use crate::message::Severity;
use crate::terminology::cache::Properties;
use crate::terminology::model::Coding;
use crate::validator::{Result, Validator};

const FULL_NAME: &str = "designation:900000000000003001";
const LATERALITY: &str = "272741003";
const FINDING_CONTEXT: &str = "408729009";
const PROCEDURE_CONTEXT: &str = "408730004";
/// Finding site, procedure site, and its direct and indirect forms.
const SITES: [&str; 4] = ["363698007", "363704007", "405813007", "405814001"];
const LOOKUP: [&str; 9] = [
    "designation", "inactive", FINDING_CONTEXT, SITES[0], SITES[1], SITES[2], SITES[3], LATERALITY,
    PROCEDURE_CONTEXT,
];
/// Known absent, its children, and No known, which later editions use instead.
const KNOWN_ABSENT: [&str; 4] = ["410516002", "410593006", "410594000", "1381510001"];
const PLANNED: &str = "397943006";
const PRODUCT: &str = "373873005";
/// National editions can have branded products without strength or form under this.
const PRODUCT_NAME: &str = "774167006";
const NO_KNOWN_MEDICATIONS: &str = "787481004";

const YES_NO: &str = "http://terminology.hl7.org/CodeSystem/v2-0136";
const DATA_ABSENT: &str = "http://terminology.hl7.org/CodeSystem/data-absent-reason";

/// Which side a body structure is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Bilateral,
    Midline,
    /// It can be on either side, and does not say which.
    Unstated,
    /// It has no side.
    None,
}

impl Side {
    pub fn of_qualifier(code: &str) -> Option<Side> {
        Some(match code {
            "7771000" => Side::Left,
            "24028007" => Side::Right,
            "51440002" => Side::Bilateral,
            "399488007" => Side::Midline,
            "182353008" => Side::Unstated,
            _ => return None,
        })
    }

    pub fn is_stated(self) -> bool {
        !matches!(self, Side::Unstated | Side::None)
    }

    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "Left",
            Side::Right => "Right",
            Side::Bilateral => "Right and left",
            Side::Midline => "Midline",
            Side::Unstated => "UNSTATED",
            Side::None => "NONE",
        }
    }
}

/// A concept, with what the terminology server says about it.
pub struct Concept {
    pub code: String,
    version: Option<String>,
    /// The code and its display, for messages.
    pub label: String,
    properties: Properties,
}

fn values<'a>(properties: &'a Properties, name: &str) -> &'a [String] {
    properties.iter().find(|(n, _)| n == name).map_or(&[], |(_, v)| v)
}

/// Java's `trim`.
fn trim(s: &str) -> &str {
    s.trim_matches(|c| c <= ' ')
}

impl Concept {
    fn new(code: &str, version: Option<&str>, display: Option<&str>, properties: Properties) -> Concept {
        let name = values(&properties, FULL_NAME).first();
        let display = display.map(str::to_string).or_else(|| {
            let name = name?;
            let end = name.rfind(" (").filter(|_| trim(name).ends_with(')'));
            Some(end.map_or(name.as_str(), |end| trim(&name[..end])).to_string())
        });
        let label = display.map_or_else(|| code.to_string(), |d| format!("{code} ('{d}')"));
        Concept { code: code.into(), version: version.map(str::to_string), label, properties }
    }

    fn all(&self, name: &str) -> &[String] {
        values(&self.properties, name)
    }

    /// What kind of concept it is, such as `disorder`: the end of its full name.
    pub fn tag(&self) -> Option<&str> {
        let name = trim(self.all(FULL_NAME).first()?).strip_suffix(')')?;
        Some(trim(&name[name.rfind('(')? + 1..]))
    }

    pub fn side(&self) -> Side {
        match self.all(LATERALITY) {
            [] => Side::None,
            [one] => Side::of_qualifier(one).unwrap_or(Side::Unstated),
            _ => Side::Unstated,
        }
    }

    /// Whether it says that the patient does not have something.
    pub fn is_known_absent(&self) -> bool {
        self.all(FINDING_CONTEXT).iter().any(|v| KNOWN_ABSENT.contains(&v.as_str()))
    }

    pub fn is_planned(&self) -> bool {
        self.all(PROCEDURE_CONTEXT).iter().any(|v| v == PLANNED)
    }

    /// The site of a finding or procedure, if there is only one.
    fn site(&self) -> Option<&str> {
        let mut sites: Vec<&String> = SITES.iter().flat_map(|a| self.all(a)).collect();
        sites.sort();
        sites.dedup();
        match sites.as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }
}

/// What an observation has as its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    None,
    /// A boolean, or a code that qualifies the observation's code.
    YesNo,
    Result,
    Unknown,
}

/// Where a code is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Condition,
    Procedure,
    Observation,
    BodySite,
    Specimen,
    Allergy,
    Medication,
    /// This can also say that there are no known medications.
    MedicationStatement,
}

/// What is wrong with a concept where it is used.
pub struct Judgement {
    pub severity: Severity,
    pub id: &'static str,
    pub args: Vec<Arg>,
}

impl Validator {
    /// A concept that the terminology server knows, whether or not it is active.
    pub(super) fn snomed_concept(
        &self,
        code: &str,
        version: Option<&str>,
        display: Option<&str>,
    ) -> Result<Option<Concept>> {
        let options = &self.settings.terminology;
        let found = self.terminology.lookup_properties(options, SNOMED, version, code, &LOOKUP)?;
        Ok(found.map(|p| Concept::new(code, version, display, p)))
    }

    /// As [`Validator::snomed_concept`], for an active concept. One that is inactive has no attributes
    /// to judge_concept it by.
    pub(super) fn active_concept(
        &self,
        code: &str,
        version: Option<&str>,
        display: Option<&str>,
    ) -> Result<Option<Concept>> {
        let found = self.snomed_concept(code, version, display)?;
        Ok(found.filter(|c| !c.all("inactive").iter().any(|v| v == "true")))
    }

    /// The body structure that a finding or procedure is about.
    pub(super) fn concept_site(&self, concept: &Concept) -> Result<Option<Concept>> {
        match concept.site() {
            Some(site) => self.active_concept(site, concept.version.as_deref(), None),
            None => Ok(None),
        }
    }

    /// What kind of value a CodeableConcept is: a result if it has a SNOMED CT code that is not a
    /// qualifier.
    pub(super) fn classify_value(&self, codings: &[Coding]) -> Result<ValueKind> {
        let mut kind = ValueKind::Unknown;
        for coding in codings {
            let Some(code) = coding.code.as_deref().filter(|c| !c.is_empty()) else { continue };
            match coding.system.as_deref() {
                Some(SNOMED) if !code.contains([':', '|']) => {
                    let version = coding.version.as_deref().filter(|v| !v.is_empty());
                    let concept = self.active_concept(trim(code), version, None)?;
                    match concept.as_ref().and_then(Concept::tag) {
                        Some("qualifier value") => kind = ValueKind::YesNo,
                        Some(_) => return Ok(ValueKind::Result),
                        None => {}
                    }
                }
                Some(YES_NO | DATA_ABSENT) => kind = ValueKind::YesNo,
                _ => {}
            }
        }
        Ok(kind)
    }

    /// Whether a concept is included in another; `None` if that is not known.
    fn is_snomed_child(&self, concept: &Concept, parent: &str) -> Result<Option<bool>> {
        let parent = Coding::new(Some(SNOMED), None, Some(parent));
        let child = Coding::new(Some(SNOMED), concept.version.as_deref(), Some(&concept.code));
        Ok(self.terminology.subsumes(&self.settings.terminology, &parent, &child)?)
    }

    /// Whether a concept fits where it is used, going by the tag in its full name. Conditions coded by
    /// their procedure, and the reverse, are common practice. `value` is what an observation has as
    /// its value: a finding is only wrong as the code if the value is a result.
    pub(super) fn judge_concept(
        &self,
        place: Use,
        concept: &Concept,
        value: impl Fn() -> Result<ValueKind>,
    ) -> Result<Option<Judgement>> {
        let Some(tag) = concept.tag() else { return Ok(None) };
        let is_procedure = matches!(tag, "procedure" | "regime/therapy");
        let is_finding = matches!(tag, "disorder" | "finding");
        let (severity, id) = match place {
            Use::Condition => match tag {
                "disorder" | "finding" | "situation" | "event" | "context-dependent category" => return Ok(None),
                _ if is_procedure => (Severity::Information, "SCT_CONDITION_CODE_PROXY"),
                _ => (Severity::Warning, "SCT_CONDITION_CODE_WRONG"),
            },
            Use::Procedure if is_procedure || tag == "situation" => return Ok(None),
            Use::Procedure if is_finding => (Severity::Information, "SCT_PROCEDURE_CODE_PROXY"),
            Use::Procedure => (Severity::Warning, "SCT_PROCEDURE_CODE_WRONG"),
            Use::Observation if is_finding && value()? == ValueKind::Result => {
                (Severity::Warning, "SCT_OBSERVATION_CODE_FINDING")
            }
            Use::Observation => return Ok(None),
            Use::BodySite if matches!(tag, "body structure" | "cell structure") => return Ok(None),
            Use::BodySite => (Severity::Warning, "SCT_BODYSITE_WRONG"),
            Use::Specimen if tag == "specimen" => return Ok(None),
            Use::Specimen => (Severity::Warning, "SCT_SPECIMEN_TYPE_WRONG"),
            Use::Allergy => match tag {
                "substance" | "product" | "medicinal product" | "medicinal product form" | "clinical drug"
                | "real clinical drug" | "disorder" | "finding" | "situation" | "organism" => return Ok(None),
                _ => (Severity::Warning, "SCT_ALLERGY_CODE_WRONG"),
            },
            Use::MedicationStatement if concept.code == NO_KNOWN_MEDICATIONS => return Ok(None),
            // Products are told by the hierarchy, as national editions have tags of their own.
            Use::Medication | Use::MedicationStatement => {
                let is_product = self.is_snomed_child(concept, PRODUCT)?;
                if is_product != Some(false) || self.is_snomed_child(concept, PRODUCT_NAME)? == Some(true) {
                    return Ok(None);
                }
                if tag == "substance" {
                    let args = vec![(&concept.label).into()];
                    return Ok(Some(Judgement { severity: Severity::Information, id: "SCT_MEDICATION_SUBSTANCE", args }));
                }
                match place {
                    Use::Medication => (Severity::Warning, "SCT_MEDICATION_WRONG"),
                    _ => (Severity::Warning, "SCT_MEDICATION_STATEMENT_WRONG"),
                }
            }
        };
        Ok(Some(Judgement { severity, id, args: vec![(&concept.label).into(), tag.into()] }))
    }
}

/// Reads an expression that only refines a concept's laterality, such as
/// `69695003:272741003=7771000`: the concept and the laterality. Codes can have a `|term|`.
pub fn laterality_refinement(expression: &str) -> Option<(&str, &str)> {
    let mut rest = expression;
    let focus = read_code(&mut rest)?;
    let rest = &mut skip_term(rest)?.strip_prefix(':')?;
    if read_code(rest)? != LATERALITY {
        return None;
    }
    let rest = &mut skip_term(rest)?.strip_prefix('=')?;
    let laterality = read_code(rest)?;
    skip_term(rest)?.is_empty().then_some((focus, laterality))
}

fn skip_space(s: &str) -> &str {
    s.trim_start_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r'])
}

fn read_code<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let s = skip_space(rest);
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    *rest = &s[end..];
    (end > 0).then(|| &s[..end])
}

/// Skips a term and the space around it. Fails if the term has no end.
fn skip_term(s: &str) -> Option<&str> {
    let s = skip_space(s);
    match s.strip_prefix('|') {
        Some(term) => term.split_once('|').map(|(_, rest)| skip_space(rest)),
        None => Some(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_laterality_refinements() {
        let read = laterality_refinement;
        assert_eq!(read("69695003:272741003=7771000"), Some(("69695003", "7771000")));
        assert_eq!(read(" 1 |a (b)| : 272741003 |c| = 2 |d| "), Some(("1", "2")));
        assert_eq!(read("1:272741003=2,3=4"), None);
        assert_eq!(read("1:363698007=2"), None);
        assert_eq!(read("1|a:272741003=2"), None);
        assert_eq!(read("69695003"), None);
    }

    #[test]
    fn takes_the_tag_and_label_from_the_full_name() {
        let concept = |name: &str, display| {
            Concept::new("1", None, display, vec![(FULL_NAME.to_string(), vec![name.to_string()])])
        };
        let c = concept("Fracture of arm (left) (disorder)", None);
        assert_eq!((c.tag(), c.label.as_str()), (Some("disorder"), "1 ('Fracture of arm (left)')"));
        let c = concept("Fracture", Some("Broken"));
        assert_eq!((c.tag(), c.label.as_str()), (None, "1 ('Broken')"));
        assert_eq!(concept("(x)", None).label, "1 ('(x)')");
    }

    #[test]
    fn a_side_that_is_not_clear_is_unstated() {
        let side = |values: &[&str]| {
            let values = values.iter().map(|v| v.to_string()).collect();
            Concept::new("1", None, None, vec![(LATERALITY.to_string(), values)]).side()
        };
        assert_eq!(side(&[]), Side::None);
        assert_eq!(side(&["7771000"]), Side::Left);
        assert_eq!(side(&["7771000", "24028007"]), Side::Unstated);
        assert_eq!(side(&["1"]), Side::Unstated);
    }
}
