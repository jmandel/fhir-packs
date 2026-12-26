//! Corrections to invariants that were published with mistakes, as Java's `FHIRPathExpressionFixer`
//! makes them before parsing.

use std::collections::HashMap;
use std::sync::OnceLock;

const OPD3_R5: &str =
    "targetProfile.exists() implies (type = 'Reference' or type = 'canonical' or type.memberOf('http://hl7.org/fhir/ValueSet/all-resource-types'))";
const OPD3_R4: &str =
    "targetProfile.exists() implies (type = 'Reference' or type = 'canonical' or type.memberOf('http://hl7.org/fhir/ValueSet/resource-types'))";
const TXT2: &str = "htmlChecks2()";
const QUE7: &str = "operator = 'exists' implies (answer is boolean)";
const DOM6: &str = "(%rootResource != $this) or text.`div`.exists()";
const ELD19: &str =
    r#"path.matches('^[^\\s\\.,:;\\\'"\\/|?!@#$%&*()\\[\\]{}]{1,64}(\\.[^\\s\\.,:;\\\'"\\/|?!@#$%&*()\\[\\]{}]{1,64}(\\[x\\])?(\\:[^\\s\\.]+)?)*$')"#;
const ELD20: &str =
    r#"path.matches('^[A-Za-z][A-Za-z0-9]*(\\.[a-z][A-Za-z0-9]*(\\[x])?)*$')"#;
const R4_OFFSET_EXPR: &str =
    "offset.empty() or (when.exists() and ((when in ('C' | 'CM' | 'CD' | 'CV')).not()))";
const R4_OFFSET_FIX: &str =
    "offset.empty() or (when.exists() and when.select($this in ('C' | 'CM' | 'CD' | 'CV')).allFalse())";
const RAS2_EXPR: &str =
    "probability is decimal implies probability.as(decimal) <= 100";
const RAS2_FIX: &str =
    "probability.empty() or (probability is decimal implies probability.as(decimal) <= 100)";

/// These take precedence over the rules for txt-2, que-7 and dom-6.
const BEFORE_TXT_2: &[(&str, &str)] = &[
    (
        r#"probability is decimal implies (probability as decimal) <= 100"#,
        r#"(probability.exists() and (probability is decimal)) implies ((probability as decimal) <= 100)"#,
    ),
    (
        r#"enableWhen.count() > 2 implies enableBehavior.exists()"#,
        r#"enableWhen.count() >= 2 implies enableBehavior.exists()"#,
    ),
];

/// These take precedence over the rules for eld-19 and eld-20.
const BEFORE_ELD_19: &[(&str, &str)] = &[
    (
        r#"generated='generated' implies source.empty()"#,
        r#"generation='generated' implies source.empty()"#,
    ),
    (
        r#"binding.empty() or type.code.empty() or type.code.contains(":") or type.select((code = 'code') or (code = 'Coding') or (code='CodeableConcept') or (code = 'Quantity') or (code = 'string') or (code = 'uri') or (code = 'Duration')).exists()"#,
        r#"binding.empty() or type.code.empty() or type.code.contains(':') or type.select((code = 'code') or (code = 'Coding') or (code='CodeableConcept') or (code = 'Quantity') or (code = 'string') or (code = 'uri') or (code = 'Duration')).exists()"#,
    ),
    (
        r#"reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids')) or (reference='#' and %rootResource!=%resource)"#,
        // Java's text: FHIRPathExpressionFixer, in several parts.
        r#"reference.exists() implies (reference = '#/' or reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids')) or (reference='#' and %rootResource!=%resource))"#,
    ),
    (
        r#"reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))"#,
        r#"reference.exists() implies (reference = '#' or reference = '#/' or (reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))))"#,
    ),
    (
        r#"reference.startsWith('#').not() or (reference.substring(1).trace('url') in %resource.contained.id.trace('ids'))"#,
        r#"reference.exists() implies (reference = '#' or (reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))))"#,
    ),
    (
        r#"fullUrl.contains('/_history/').not()"#,
        r#"fullUrl.exists() implies fullUrl.contains('/_history/').not()"#,
    ),
    (
        r#"name.matches('[A-Z]([A-Za-z0-9_]){0,254}')"#,
        r#"name.exists() implies name.matches('^[A-Z]([A-Za-z0-9_]){0,254}$')"#,
    ),
    (
        r#"clinicalStatus.exists() or verificationStatus.coding.where(system='http://terminology.hl7.org/CodeSystem/condition-ver-status' and code = 'entered-in-error').exists() or category.select($this='problem-list-item').empty()"#,
        r#"(verificationStatus.coding.where(system='http://terminology.hl7.org/CodeSystem/condition-ver-status' and code = 'entered-in-error').exists() and category.coding.exists(system='http://terminology.hl7.org/CodeSystem/condition-category' and code ='problem-list-item').empty()) implies (clinicalStatus.exists())"#,
    ),
    (
        r#"url.matches('([^|#])*')"#,
        r#"$this.matches('([^|#])*')"#,
    ),
    (
        r#"((kind in 'resource' | 'complex-type') and (specialization = 'derivation')) implies differential.element.where((min != 0 and min != 1) or (max != '1' and max != '*')).empty()"#,
        r#"((kind in 'resource' | 'complex-type') and (derivation = 'specialization')) implies differential.element.where((min.exists() and min != 0 and min != 1) or (max.exists() and max != '1' and max != '*')).empty()"#,
    ),
];

/// The rest.
// JAVA-BUG(period-within-its-last-day): `per-1` of R4 is missing here.
const OTHERS: &[(&str, &str)] = &[
    (
        r#"(component.empty() and hasMember.empty()) implies (dataAbsentReason or value)"#,
        r#"(component.empty() and hasMember.empty()) implies (dataAbsentReason.exists() or value.exists())"#,
    ),
    (
        r#"isModifier implies isModifierReason.exists()"#,
        r#"(isModifier.exists() and isModifier) implies isModifierReason.exists()"#,
    ),
    (
        r#"(%resource.kind = 'logical' or element.first().path.startsWith(%resource.type)) and (element.tail().not() or  element.tail().all(path.startsWith(%resource.differential.element.first().path.replaceMatches('\\..*','')&'.')))"#,
        r#"(%resource.kind = 'logical' or element.first().path.startsWith(%resource.type)) and (element.tail().empty() or  element.tail().all(path.startsWith(%resource.differential.element.first().path.replaceMatches('\\..*','')&'.')))"#,
    ),
    (
        r#"differential.element.all(id) and differential.element.id.trace('ids').isDistinct()"#,
        r#"differential.element.all(id.exists()) and differential.element.id.trace('ids').isDistinct()"#,
    ),
    (
        r#"snapshot.element.all(id) and snapshot.element.id.trace('ids').isDistinct()"#,
        r#"snapshot.element.all(id.exists()) and snapshot.element.id.trace('ids').isDistinct()"#,
    ),
    (
        r#"(code or value.empty()) and (system.empty() or system = 'urn:iso:std:iso:4217')"#,
        r#"(code.exists() or value.empty()) and (system.empty() or system = 'urn:iso:std:iso:4217')"#,
    ),
    (
        r#"value.empty() or code!=component.code"#,
        r#"value.empty() or (code in component.code).not()"#,
    ),
    (
        r#"(code or value.empty()) and (system.empty() or system = %ucum) and (value.empty() or value > 0)"#,
        r#"(code.exists() or value.empty()) and (system.empty() or system = %ucum) and (value.empty() or value > 0)"#,
    ),
    (
        r#"element.all(definition and min and max)"#,
        r#"element.all(definition.exists() and min.exists() and max.exists())"#,
    ),
    (
        r#"telecom or endpoint"#,
        r#"telecom.exists() or endpoint.exists()"#,
    ),
    (
        r#"searchType implies type = 'string'"#,
        r#"searchType.exists() implies type = 'string'"#,
    ),
    (
        r#"abatement.empty() or (abatement as boolean).not()  or clinicalStatus='resolved' or clinicalStatus='remission' or clinicalStatus='inactive'"#,
        r#"abatement.empty() or (abatement is boolean).not() or (abatement as boolean).not() or (clinicalStatus = 'resolved') or (clinicalStatus = 'remission') or (clinicalStatus = 'inactive')"#,
    ),
    (
        r#"(component.empty() and related.empty()) implies (dataAbsentReason or value)"#,
        r#"(component.empty() and related.empty()) implies (dataAbsentReason.exists() or value.exists())"#,
    ),
];

/// Fixes by expression, with how strong each is: 0 is the strongest.
fn fixes() -> &'static HashMap<&'static str, (u8, &'static str)> {
    static FIXES: OnceLock<HashMap<&str, (u8, &str)>> = OnceLock::new();
    FIXES.get_or_init(|| {
        let mut all = HashMap::new();
        for (strength, table) in [BEFORE_TXT_2, BEFORE_ELD_19, OTHERS].into_iter().enumerate() {
            for (expression, fixed) in table {
                all.entry(*expression).or_insert((strength as u8, *fixed));
            }
        }
        all
    })
}

/// The expression to use for an invariant in a version of FHIR.
pub fn fix_expression<'a>(expression: &'a str, key: &str, version: &str) -> &'a str {
    let r5 = version.starts_with("4.5") || version.starts_with("5.0");
    let r4 = ["4.0", "4.1", "4.3"].iter().any(|v| version.starts_with(v));
    let fix = fixes().get(expression);
    let within = |strength: u8| fix.filter(|f| f.0 <= strength).map(|f| f.1);
    let offset = (expression == R4_OFFSET_EXPR && r4).then_some(R4_OFFSET_FIX);
    match key {
        "opd-3" if r5 => return OPD3_R5,
        "opd-3" if r4 => return OPD3_R4,
        "txt-2" => return within(0).unwrap_or(TXT2),
        "que-7" => return within(0).unwrap_or(QUE7),
        "dom-6" => return within(0).unwrap_or(DOM6),
        "eld-19" if !r5 => return within(1).or(offset).unwrap_or(ELD19),
        "eld-20" if !r5 => return within(1).or(offset).unwrap_or(ELD20),
        "ras-2" if expression == RAS2_EXPR => return RAS2_FIX,
        _ => {}
    }
    within(2).or(offset).unwrap_or(expression)
}

/// Corrects two published regular expressions for primitive types.
pub fn fix_regex(regex: &str) -> &str {
    match regex {
        r"-?(0|[1-9][0-9]{0,17})(\.[0-9]{1,17})?([eE][+-]?[0-9]{1,9}})?" => {
            r"-?(0|[1-9][0-9]{0,17})(\.[0-9]{1,17})?([eE](0|[+\-]?[1-9][0-9]{0,9}))?"
        }
        r"[ \r\n\t\S]+" => r"^[\s\S]+$",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_order_of_the_rules() {
        let ref1 = "reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))";
        let ref1_fixed = format!(
            "reference.exists() implies (reference = '#' or reference = '#/' or ({ref1}))"
        );
        for (expression, key, version, expected) in [
            ("telecom or endpoint", "org-1", "5.0.0", "telecom.exists() or endpoint.exists()"),
            (ref1, "ref-1", "3.0.2", &ref1_fixed),
            (ref1, "eld-19", "4.0.1", &ref1_fixed),
            ("x", "opd-3", "5.0.0", OPD3_R5),
            ("x", "opd-3", "4.3.0", OPD3_R4),
            ("x", "opd-3", "3.0.2", "x"),
            (R4_OFFSET_EXPR, "tim-9", "4.0.1", R4_OFFSET_FIX),
            (R4_OFFSET_EXPR, "tim-9", "5.0.0", R4_OFFSET_EXPR),
            (R4_OFFSET_EXPR, "eld-19", "4.0.1", R4_OFFSET_FIX),
            ("x", "eld-19", "4.0.1", ELD19),
            ("x", "eld-19", "5.0.0", "x"),
            ("telecom or endpoint", "txt-2", "4.0.1", "htmlChecks2()"),
            ("telecom or endpoint", "eld-19", "4.0.1", ELD19),
            ("telecom or endpoint", "eld-19", "5.0.0", "telecom.exists() or endpoint.exists()"),
            (RAS2_EXPR, "ras-2", "3.0.2", RAS2_FIX),
            (RAS2_EXPR, "", "3.0.2", RAS2_EXPR),
        ] {
            assert_eq!(fix_expression(expression, key, version), expected);
        }
    }
}
