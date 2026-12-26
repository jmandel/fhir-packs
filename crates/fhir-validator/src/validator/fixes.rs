//! Corrections of expressions in published definitions that are known to be wrong, from Java's
//! `FHIRPathExpressionFixer`.

/// Which rules a correction comes before.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Order {
    /// The corrections for `txt-2`, `que-7` and `dom-6`.
    Early,
    /// Those for `eld-19` and `eld-20`.
    PreEld,
    Late,
}

use Order::{Early, Late, PreEld};

/// Expressions with their corrections. The first that matches applies.
const FIXES: &[(Order, &str, &str)] = &[
    (Early, r#"probability is decimal implies (probability as decimal) <= 100"#,
        r#"(probability.exists() and (probability is decimal)) implies ((probability as decimal) <= 100)"#),
    (Early, r#"enableWhen.count() > 2 implies enableBehavior.exists()"#,
        r#"enableWhen.count() >= 2 implies enableBehavior.exists()"#),
    (PreEld, r#"generated='generated' implies source.empty()"#,
        r#"generation='generated' implies source.empty()"#),
    (PreEld, r#"binding.empty() or type.code.empty() or type.code.contains(":") or type.select((code = 'code') or (code = 'Coding') or (code='CodeableConcept') or (code = 'Quantity') or (code = 'string') or (code = 'uri') or (code = 'Duration')).exists()"#,
        r#"binding.empty() or type.code.empty() or type.code.contains(':') or type.select((code = 'code') or (code = 'Coding') or (code='CodeableConcept') or (code = 'Quantity') or (code = 'string') or (code = 'uri') or (code = 'Duration')).exists()"#),
    (PreEld, r#"reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids')) or (reference='#' and %rootResource!=%resource)"#,
        // Java's text: FHIRPathExpressionFixer, in several parts.
        r#"reference.exists() implies (reference = '#/' or reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids')) or (reference='#' and %rootResource!=%resource))"#),
    (PreEld, r#"reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))"#,
        r#"reference.exists() implies (reference = '#' or reference = '#/' or (reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))))"#),
    (PreEld, r#"reference.startsWith('#').not() or (reference.substring(1).trace('url') in %resource.contained.id.trace('ids'))"#,
        r#"reference.exists() implies (reference = '#' or (reference.startsWith('#').not() or (reference.substring(1).trace('url') in %rootResource.contained.id.trace('ids'))))"#),
    (PreEld, r#"fullUrl.contains('/_history/').not()"#,
        r#"fullUrl.exists() implies fullUrl.contains('/_history/').not()"#),
    (PreEld, r#"name.matches('[A-Z]([A-Za-z0-9_]){0,254}')"#,
        r#"name.exists() implies name.matches('^[A-Z]([A-Za-z0-9_]){0,254}$')"#),
    // JAVA-BUG(rule-that-never-fails): the second expression can never be false, as `exists()` always gives a value.
    // Right would be that of R4B.
    (PreEld, r#"clinicalStatus.exists() or verificationStatus.coding.where(system='http://terminology.hl7.org/CodeSystem/condition-ver-status' and code = 'entered-in-error').exists() or category.select($this='problem-list-item').empty()"#,
        r#"(verificationStatus.coding.where(system='http://terminology.hl7.org/CodeSystem/condition-ver-status' and code = 'entered-in-error').exists() and category.coding.exists(system='http://terminology.hl7.org/CodeSystem/condition-category' and code ='problem-list-item').empty()) implies (clinicalStatus.exists())"#),
    (PreEld, r#"url.matches('([^|#])*')"#,
        r#"$this.matches('([^|#])*')"#),
    (PreEld, r#"((kind in 'resource' | 'complex-type') and (specialization = 'derivation')) implies differential.element.where((min != 0 and min != 1) or (max != '1' and max != '*')).empty()"#,
        r#"((kind in 'resource' | 'complex-type') and (derivation = 'specialization')) implies differential.element.where((min.exists() and min != 0 and min != 1) or (max.exists() and max != '1' and max != '*')).empty()"#),
    (Late, r#"(component.empty() and hasMember.empty()) implies (dataAbsentReason or value)"#,
        r#"(component.empty() and hasMember.empty()) implies (dataAbsentReason.exists() or value.exists())"#),
    (Late, r#"isModifier implies isModifierReason.exists()"#,
        r#"(isModifier.exists() and isModifier) implies isModifierReason.exists()"#),
    (Late, r#"(%resource.kind = 'logical' or element.first().path.startsWith(%resource.type)) and (element.tail().not() or  element.tail().all(path.startsWith(%resource.differential.element.first().path.replaceMatches('\\..*','')&'.')))"#,
        r#"(%resource.kind = 'logical' or element.first().path.startsWith(%resource.type)) and (element.tail().empty() or  element.tail().all(path.startsWith(%resource.differential.element.first().path.replaceMatches('\\..*','')&'.')))"#),
    (Late, r#"differential.element.all(id) and differential.element.id.trace('ids').isDistinct()"#,
        r#"differential.element.all(id.exists()) and differential.element.id.trace('ids').isDistinct()"#),
    (Late, r#"snapshot.element.all(id) and snapshot.element.id.trace('ids').isDistinct()"#,
        r#"snapshot.element.all(id.exists()) and snapshot.element.id.trace('ids').isDistinct()"#),
    (Late, r#"(code or value.empty()) and (system.empty() or system = 'urn:iso:std:iso:4217')"#,
        r#"(code.exists() or value.empty()) and (system.empty() or system = 'urn:iso:std:iso:4217')"#),
    (Late, r#"value.empty() or code!=component.code"#,
        r#"value.empty() or (code in component.code).not()"#),
    (Late, r#"(code or value.empty()) and (system.empty() or system = %ucum) and (value.empty() or value > 0)"#,
        r#"(code.exists() or value.empty()) and (system.empty() or system = %ucum) and (value.empty() or value > 0)"#),
    (Late, r#"element.all(definition and min and max)"#,
        r#"element.all(definition.exists() and min.exists() and max.exists())"#),
    // JAVA-BUG(role-with-two-locations): `us-core-13` of US Core 6.1.0 has the same mistake. Right would be to replace
    // its expression too.
    (Late, r#"telecom or endpoint"#,
        r#"telecom.exists() or endpoint.exists()"#),
    (Late, r#"searchType implies type = 'string'"#,
        r#"searchType.exists() implies type = 'string'"#),
    (Late, r#"abatement.empty() or (abatement as boolean).not()  or clinicalStatus='resolved' or clinicalStatus='remission' or clinicalStatus='inactive'"#,
        r#"abatement.empty() or (abatement is boolean).not() or (abatement as boolean).not() or (clinicalStatus = 'resolved') or (clinicalStatus = 'remission') or (clinicalStatus = 'inactive')"#),
    (Late, r#"(component.empty() and related.empty()) implies (dataAbsentReason or value)"#,
        r#"(component.empty() and related.empty()) implies (dataAbsentReason.exists() or value.exists())"#),
];

const OPD3_R5: &str = r#"targetProfile.exists() implies (type = 'Reference' or type = 'canonical' or type.memberOf('http://hl7.org/fhir/ValueSet/all-resource-types'))"#;
const OPD3_R4: &str = r#"targetProfile.exists() implies (type = 'Reference' or type = 'canonical' or type.memberOf('http://hl7.org/fhir/ValueSet/resource-types'))"#;
const TXT2: &str = r#"htmlChecks2()"#;
const QUE7: &str = r#"operator = 'exists' implies (answer is boolean)"#;
const DOM6: &str = r#"(%rootResource != $this) or text.`div`.exists()"#;
const ELD19: &str = r#"path.matches('^[^\\s\\.,:;\\\'"\\/|?!@#$%&*()\\[\\]{}]{1,64}(\\.[^\\s\\.,:;\\\'"\\/|?!@#$%&*()\\[\\]{}]{1,64}(\\[x\\])?(\\:[^\\s\\.]+)?)*$')"#;
const ELD20: &str = r#"path.matches('^[A-Za-z][A-Za-z0-9]*(\\.[a-z][A-Za-z0-9]*(\\[x])?)*$')"#;
const R4_OFFSET_EXPR: &str = r#"offset.empty() or (when.exists() and ((when in ('C' | 'CM' | 'CD' | 'CV')).not()))"#;
const R4_OFFSET_FIX: &str = r#"offset.empty() or (when.exists() and when.select($this in ('C' | 'CM' | 'CD' | 'CV')).allFalse())"#;
const RAS2_EXPR: &str = r#"probability is decimal implies probability.as(decimal) <= 100"#;
const RAS2_FIX: &str = r#"probability.empty() or (probability is decimal implies probability.as(decimal) <= 100)"#;

fn listed(source: &str, order: Order) -> Option<&'static str> {
    FIXES.iter().find(|(o, from, _)| *o <= order && *from == source).map(|(_, _, to)| *to)
}

/// The expression to evaluate for an invariant with this key, or for a slicing expression.
pub fn fix_expression(source: &str, key: Option<&str>, version: &str) -> String {
    let is = |versions: &[&str]| versions.iter().any(|v| version.starts_with(v));
    let r5 = is(&["4.5", "5.0"]);
    let r4 = is(&["4.0", "4.1", "4.3", "3.2", "3.3", "3.5"]);
    let offset = || (source == R4_OFFSET_EXPR && r4).then_some(R4_OFFSET_FIX);
    let or_else = |fix: &'static str| listed(source, Early).unwrap_or(fix);
    let fixed = match key {
        Some("opd-3") if r5 => Some(OPD3_R5),
        Some("opd-3") if r4 => Some(OPD3_R4),
        Some("txt-2") => Some(or_else(TXT2)),
        // JAVA-BUG(enable-when-of-stu3): the rule of STU3 is another one. Right would be to do this only from R4 on.
        Some("que-7") => Some(or_else(QUE7)),
        Some("dom-6") => Some(or_else(DOM6)),
        Some(k @ ("eld-19" | "eld-20")) => {
            let fix = if k == "eld-19" { ELD19 } else { ELD20 };
            let late = || if r5 { listed(source, Late) } else { Some(fix) };
            listed(source, PreEld).or_else(offset).or_else(late)
        }
        Some("ras-2") if source == RAS2_EXPR => Some(RAS2_FIX),
        _ => listed(source, Late).or_else(offset),
    };
    fixed.unwrap_or(source).to_string()
}

/// Corrects the regular expressions that primitive types are published with.
pub fn fix_regex(regex: &str) -> &str {
    match regex {
        r"-?(0|[1-9][0-9]{0,17})(\.[0-9]{1,17})?([eE][+-]?[0-9]{1,9}})?" => {
            // JAVA-BUG(exponent-with-a-leading-zero): right would be `([eE][+-]?[0-9]{1,9})?`.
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
    fn corrects_by_expression_key_and_version() {
        assert_eq!(fix_expression("a", None, "4.0.1"), "a");
        assert_eq!(fix_expression("a", Some("dom-6"), "4.0.1"), DOM6);
        assert_eq!(fix_expression("a", Some("eld-19"), "5.0.0"), "a");
        assert_eq!(fix_expression("a", Some("eld-19"), "4.0.1"), ELD19);
        let fixed = "telecom.exists() or endpoint.exists()";
        assert_eq!(fix_expression("telecom or endpoint", None, "3.0.2"), fixed);
        assert_eq!(fix_expression(R4_OFFSET_EXPR, None, "5.0.0"), R4_OFFSET_EXPR);
        assert_eq!(fix_expression(R4_OFFSET_EXPR, None, "4.0.1"), R4_OFFSET_FIX);
    }
}
