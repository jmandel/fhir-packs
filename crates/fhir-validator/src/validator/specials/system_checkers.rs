//! What is known about particular code systems when checking the value sets that use them, from
//! Java's `CodeSystemChecker` and its subclasses.

use crate::hint;
use crate::terminology::model::CodeSystem;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::{is_empty, java_list, length};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

/// Operators of filters, in the order in which messages list them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Op {
    Equals,
    IsA,
    DescendentOf,
    IsNotA,
    Regex,
    In,
    NotIn,
    Generalizes,
    ChildOf,
    DescendentLeaf,
    Exists,
}

const OPS: [(Op, &str); 11] = [
    (Op::Equals, "="),
    (Op::IsA, "is-a"),
    (Op::DescendentOf, "descendent-of"),
    (Op::IsNotA, "is-not-a"),
    (Op::Regex, "regex"),
    (Op::In, "in"),
    (Op::NotIn, "not-in"),
    (Op::Generalizes, "generalizes"),
    (Op::ChildOf, "child-of"),
    (Op::DescendentLeaf, "descendent-leaf"),
    (Op::Exists, "exists"),
];

impl Op {
    pub fn code(self) -> &'static str {
        OPS.iter().find(|(op, _)| *op == self).expect("every operator has a code").1
    }

    pub fn read(code: &str) -> Option<Op> {
        OPS.iter().find(|(_, c)| *c == code).map(|(op, _)| *op)
    }
}

/// What the value of a filter has to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilterType {
    Boolean,
    Integer,
    Decimal,
    Code,
    DateTime,
    Coding,
    String,
}

impl FilterType {
    /// Java's name for it, used in messages.
    pub fn name(self) -> String {
        format!("{self:?}")
    }
}

/// How to report a code that is not valid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CodeRule {
    Unchecked,
    Warning,
    Error,
}

/// The rules for filters by one property.
#[derive(Debug, Clone)]
pub struct FilterRules {
    /// Absent if the value cannot be checked here.
    pub kind: Option<FilterType>,
    pub codes: CodeRule,
    /// Allowed operators; any if empty.
    pub ops: BTreeSet<Op>,
    /// The values used to be text, so that a value that is not a code needs an explanation.
    pub changed: bool,
}

impl FilterRules {
    fn new(kind: FilterType, codes: CodeRule, ops: BTreeSet<Op>) -> FilterRules {
        FilterRules { kind: Some(kind), codes, ops, changed: false }
    }
}

enum System {
    Snomed,
    Loinc,
    RxNorm,
    Ucum,
    Cpt,
    Languages,
    Defined(Arc<CodeSystem>),
    Unknown,
}

/// Checks the parts of an include that depend on its code system.
pub struct SystemChecker {
    system: System,
    is_r5_plus: bool,
    without_display: bool,
    with_display: bool,
    /// Displays with and without a semantic tag; the first few are kept for messages.
    tagged: Vec<String>,
    untagged: Vec<String>,
}

/// Properties that every code system has.
const COMMON: &[&str] = &[
    "concept", "code", "status", "inactive", "effectiveDate", "deprecationDate", "retirementDate",
    "notSelectable", "synonym", "comment", "itemWeight",
];
/// As many properties of LOINC come before those with text values in messages.
const LOINC_FIRST: usize = 11;
/// Displays listed in a message.
const EXAMPLES: usize = 5;

/// Properties whose values are codes.
// JAVA-BUG(loinc-by-copyright): LOINC also has the filter `copyright`.
const LOINC_PARTS: &[&str] = &[
    "ancestor", "descendent", "parent", "child", "COMPONENT", "PROPERTY", "TIME_ASPCT", "SYSTEM",
    "SCALE_TYP", "METHOD_TYP", "CLASS", "answer-list", "MAP_TO", "analyte", "analyte-core",
    "analyte-suffix", "analyte-numerator", "analyte-divisor", "analyte-divisor-suffix", "challenge",
    "adjustment", "count", "time-core", "time-modifier", "system-core", "super-system", "analyte-gene",
    "category", "search", "rad-modality-modality-type", "rad-modality-modality-subtype",
    "rad-anatomic-location-region-imaged", "rad-anatomic-location-imaging-focus",
    "rad-anatomic-location-laterality-presence", "rad-anatomic-location-laterality",
    "rad-view-aggregation", "rad-view-view-type", "rad-maneuver-maneuver-type", "rad-timing",
    "rad-pharmaceutical-substance-given", "rad-pharmaceutical-route", "rad-reason-for-exam",
    "rad-guidance-for-presence", "rad-guidance-for-approach", "rad-guidance-for-action",
    "rad-guidance-for-object", "rad-subject", "document-kind", "document-role", "document-setting",
    "document-subject-matter-domain", "document-type-of-service", "answers-for", "answer",
];
/// Properties whose values are text.
const LOINC_TEXTS: &[&str] = &[
    "VersionLastChanged", "CHNG_TYPE", "DefinitionDescription", "STATUS", "CLASSTYPE", "FORMULA",
    "EXMPL_ANSWERS", "SURVEY_QUEST_TEXT", "SURVEY_QUEST_SRC", "UNITSREQUIRED", "ORDER_OBS",
    "HL7_FIELD_SUBFIELD_ID", "EXTERNAL_COPYRIGHT_NOTICE", "EXAMPLE_UNITS", "EXAMPLE_UCUM_UNITS",
    "STATUS_REASON", "STATUS_TEXT", "CHANGE_REASON_PUBLIC", "COMMON_TEST_RANK", "COMMON_ORDER_RANK",
    "HL7_ATTACHMENT_STRUCTURE", "EXTERNAL_COPYRIGHT_LINK", "PanelType", "AskAtOrderEntry",
    "AssociatedObservations", "VersionFirstReleased", "ValidHL7AttachmentRequest",
];
const RXNORM: &[&str] = &[
    "STY", "SAB", "TTY", "SY", "SIB", "RN", "PAR", "CHD", "RB", "RO", "IN", "PIN", "MIN", "BN", "SCD",
    "SBD", "GPCK", "BPCK", "SCDC", "SCDF", "SCDFP", "SCDG", "SCDGP", "SBDC", "SBDF", "SBDFP", "SBDG",
    "DF", "DFG",
];
/// Concepts that can be the property of a filter, which are attributes.
const SNOMED_ATTRIBUTES: &[&str] = &[
    "410662002", "42752001", "47429007", "116676008", "116686009", "118168003", "118169006",
    "118170007", "118171006", "127489000", "131195008", "246075003", "246090004", "246093002",
    "246112005", "246454002", "246456000", "246501002", "246513007", "246514001", "255234002",
    "260507000", "260686004", "260870009", "263502005", "272741003", "288556008", "363589002",
    "363698007", "363699004", "363700003", "363701004", "363702006", "363703001", "363704007",
    "363705008", "363709002", "363710007", "363713009", "363714003", "370129005", "370130000",
    "370131001", "370132008", "370133003", "370134009", "370135005", "371881003", "405813007",
    "405814001", "405815000", "405816004", "408729009", "408730004", "408731000", "408732007",
    "410675002", "411116001", "418775008", "419066007", "424226004", "424244007", "424361007",
    "424876005", "425391005", "609096000", "704319004", "704320005", "704321009", "704322002",
    "704323007", "704324001", "704325000", "704326004", "704327008", "704346009", "704347000",
    "704647008", "718497002", "719715003", "719722006", "726542003", "726633004", "732943007",
    "732945000", "732947008", "733722007", "733725009", "733928003", "733930001", "733931002",
    "733932009", "733933004", "734136001", "734137005", "736472000", "736473005", "736474004",
    "736475003", "736476002", "736518005", "738774007", "762705008", "762706009", "762949000",
    "762951001", "763032000", "766939001", "774081006", "774158006", "774159003", "774160008",
    "774163005", "827081001", "836358009", "840560000", "860779006", "860781008", "1003703000",
    "1003735000", "1142135004", "1142136003", "1142137007", "1142138002", "1142139005", "1142140007",
    "1142141006", "1142142004", "1142143009", "1148793005", "1148965004", "1148967007", "1148968002",
    "1148969005", "1149366004", "1149367008", "1230370004", "320091000221107",
];

impl SystemChecker {
    /// `defined` finds the code system if there are no special rules for it.
    pub fn new(
        system: Option<&str>,
        is_r5_plus: bool,
        defined: impl FnOnce(&str) -> Option<Arc<CodeSystem>>,
    ) -> SystemChecker {
        let system = match system {
            None => System::Unknown,
            Some("http://snomed.info/sct") => System::Snomed,
            Some("http://loinc.org") => System::Loinc,
            Some("http://www.nlm.nih.gov/research/umls/rxnorm") => System::RxNorm,
            Some("http://unitsofmeasure.org") => System::Ucum,
            Some("http://www.ama-assn.org/go/cpt") => System::Cpt,
            Some("urn:ietf:bcp:47") => System::Languages,
            Some(s) => defined(s).map_or(System::Unknown, System::Defined),
        };
        SystemChecker {
            system,
            is_r5_plus,
            without_display: false,
            with_display: false,
            tagged: Vec::new(),
            untagged: Vec::new(),
        }
    }

    /// Notes how a listed concept is displayed.
    pub fn see(&mut self, display: Option<&str>) {
        let Some(display) = display.filter(|d| !is_empty(Some(d))) else {
            self.without_display = true;
            return;
        };
        self.with_display = true;
        if !matches!(self.system, System::Snomed) {
            return;
        }
        let ends_with_tag = display.ends_with(')')
            // JAVA-BUG(long-semantic-tag): A tag may be longer: `(morphologic abnormality)`.
            && display.rfind('(').is_some_and(|start| length(&display[start..]) < 20);
        let list = if ends_with_tag { &mut self.tagged } else { &mut self.untagged };
        if list.len() < EXAMPLES {
            list.push(display.to_string());
        }
    }

    /// Says where the listed concepts differ in how they are displayed.
    pub fn finish(&self, m: &mut Messages, include: &El, path: &Rc<Path>) {
        let at = || (include, path.literal());
        let mixed = self.without_display && self.with_display;
        hint!(m, "business-rule", at(), !mixed, "VALUESET_CONCEPT_DISPLAY_PRESENCE_MIXED");
        let mixed = !self.tagged.is_empty() && !self.untagged.is_empty();
        let id = "VALUESET_CONCEPT_DISPLAY_SCT_TAG_MIXED";
        hint!(m, "business-rule", at(), !mixed, id, java_list(&self.tagged), java_list(&self.untagged));
    }

    /// The properties that filters can use.
    pub fn properties(&self) -> Vec<String> {
        let mut names: Vec<String> = match self.system {
            System::Snomed => Vec::new(),
            _ => COMMON.iter().map(|n| n.to_string()).collect(),
        };
        let mut add = |list: &[&str]| {
            for name in list {
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
        };
        match &self.system {
            System::Snomed => {
                add(&["concept", "constraint", "expressions", "inactive"]);
                add(SNOMED_ATTRIBUTES);
            }
            System::Loinc => {
                add(&LOINC_PARTS[..LOINC_FIRST]);
                add(LOINC_TEXTS);
                add(LOINC_PARTS);
            }
            System::RxNorm => add(RXNORM),
            System::Ucum => add(&["property", "canonical"]),
            System::Cpt => add(&["modifier", "kind", "modified", "code", "telemedicine", "orthopox"]),
            System::Languages => {
                add(&["language", "region", "script", "variant", "extension", "ext-lang", "private-use"])
            }
            System::Defined(cs) => {
                if cs.hierarchy_meaning.is_some() {
                    add(&["parent", "child", "partOf"]);
                }
                let filters = cs.node.as_ref().map_or(&[][..], |n| n.list("filter"));
                add(&filters.iter().filter_map(|f| f.str_at("code")).collect::<Vec<_>>());
                add(&cs.properties.iter().filter_map(|p| p.code.as_deref()).collect::<Vec<_>>());
            }
            System::Unknown => {}
        }
        names
    }

    /// The rules for filters by a property, if there are any.
    pub fn rules(&self, property: &str) -> Option<FilterRules> {
        use FilterType::*;
        let rules = |kind, codes, ops: &[Op]| Some(FilterRules::new(kind, codes, ops.iter().copied().collect()));
        match &self.system {
            System::Snomed => match property {
                // An expression is checked by the terminology server, like other content.
                "constraint" => {
                    let ops = BTreeSet::from([Op::Equals]);
                    Some(FilterRules { kind: None, codes: CodeRule::Unchecked, ops, changed: false })
                }
                "expressions" | "inactive" => rules(Boolean, CodeRule::Unchecked, &[Op::Equals, Op::In]),
                "concept" => {
                    let ops = [Op::IsA, Op::IsNotA, Op::In, Op::DescendentOf, Op::DescendentLeaf];
                    rules(Code, CodeRule::Error, &ops)
                }
                _ => rules(Code, CodeRule::Error, &[Op::Equals, Op::In]),
            },
            System::Loinc => {
                let ops = [Op::Equals, Op::Exists, Op::Regex, Op::In, Op::NotIn];
                if LOINC_PARTS.contains(&property) {
                    let rules = rules(Code, CodeRule::Error, &ops)?;
                    Some(FilterRules { changed: true, ..rules })
                } else if LOINC_TEXTS.contains(&property) {
                    rules(String, CodeRule::Unchecked, &ops)
                } else if matches!(property, "concept" | "code") {
                    rules(Code, CodeRule::Unchecked, &[Op::Equals, Op::IsA, Op::IsNotA])
                } else {
                    None
                }
            }
            System::RxNorm | System::Ucum => rules(Code, CodeRule::Unchecked, &[]),
            System::Cpt => match property {
                "kind" => rules(Code, CodeRule::Unchecked, &[]),
                "modifier" | "modified" | "telemedicine" | "orthopox" => rules(Boolean, CodeRule::Unchecked, &[]),
                _ => None,
            },
            System::Defined(cs) => self.defined_rules(cs, property),
            System::Languages | System::Unknown => self.common_rules(property, BTreeSet::new()),
        }
    }

    fn defined_rules(&self, cs: &CodeSystem, property: &str) -> Option<FilterRules> {
        let node = cs.node.as_deref();
        let list = |name: &str| node.map_or(&[][..], |n| n.list(name)).iter();
        let named = |n: &&crate::json::Node| n.str_at("code") == Some(property);
        let operators = list("filter").filter(named).flat_map(|f| f.list("operator"));
        let ops: BTreeSet<Op> = operators.filter_map(|o| Op::read(o.as_str()?)).collect();
        let types = list("property").filter(named).filter_map(|p| p.str_at("type"));
        for kind in types {
            // Many properties of type code have codes that are defined nowhere, so that is a warning.
            let (kind, codes) = match kind {
                "boolean" => (FilterType::Boolean, CodeRule::Unchecked),
                "code" => (FilterType::Code, CodeRule::Warning),
                "Coding" => (FilterType::Coding, CodeRule::Unchecked),
                "dateTime" => (FilterType::DateTime, CodeRule::Unchecked),
                "decimal" => (FilterType::Decimal, CodeRule::Unchecked),
                "integer" => (FilterType::Integer, CodeRule::Unchecked),
                "string" => return None,
                _ => continue,
            };
            return Some(FilterRules::new(kind, codes, ops));
        }
        self.common_rules(property, ops)
    }

    fn common_rules(&self, property: &str, mut ops: BTreeSet<Op>) -> Option<FilterRules> {
        let (kind, codes) = match property {
            "concept" | "code" => {
                ops.extend([Op::Equals, Op::In, Op::IsA, Op::DescendentOf]);
                ops.extend([Op::IsNotA, Op::Generalizes, Op::NotIn]);
                if property == "code" {
                    ops.insert(Op::Regex);
                }
                if self.is_r5_plus {
                    ops.extend([Op::DescendentLeaf, Op::ChildOf]);
                }
                (FilterType::Code, CodeRule::Error)
            }
            "parent" | "child" | "partOf" => (FilterType::Code, CodeRule::Error),
            "status" | "synonym" => (FilterType::Code, CodeRule::Unchecked),
            "inactive" | "notSelectable" => (FilterType::Boolean, CodeRule::Unchecked),
            "effectiveDate" | "deprecationDate" | "retirementDate" => (FilterType::DateTime, CodeRule::Unchecked),
            "itemWeight" => (FilterType::Decimal, CodeRule::Unchecked),
            _ => return None,
        };
        Some(FilterRules::new(kind, codes, ops))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(system: &str) -> SystemChecker {
        SystemChecker::new(Some(system), false, |_| None)
    }

    #[test]
    fn lists_properties_in_order() {
        let loinc = checker("http://loinc.org").properties();
        let position = |n: &str| loinc.iter().position(|x| x == n).unwrap();
        assert!(position("CLASS") < position("STATUS") && position("STATUS") < position("answer-list"));
        assert_eq!(loinc.iter().filter(|n| *n == "answer-list").count(), 1);
        let snomed = checker("http://snomed.info/sct").properties();
        assert_eq!(snomed[..2], ["concept", "constraint"]);
        assert!(!snomed.contains(&"code".to_string()));
    }

    #[test]
    fn child_of_needs_r5() {
        let ops = |r5| {
            let rules = SystemChecker::new(None, r5, |_| None).rules("concept").unwrap();
            rules.ops.iter().map(|o| o.code()).collect::<Vec<_>>().join(",")
        };
        assert_eq!(ops(false), "=,is-a,descendent-of,is-not-a,in,not-in,generalizes");
        assert_eq!(ops(true), "=,is-a,descendent-of,is-not-a,in,not-in,generalizes,child-of,descendent-leaf");
    }

    #[test]
    fn recognises_semantic_tags() {
        let mut c = checker("http://snomed.info/sct");
        for d in ["Fever (finding)", "Fever", "(a) b", "Fever (a long remark in brackets)"] {
            c.see(Some(d));
        }
        assert_eq!((c.tagged.len(), c.untagged.len()), (1, 3));
    }
}
