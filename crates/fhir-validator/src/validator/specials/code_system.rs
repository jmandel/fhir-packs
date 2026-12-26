//! Checks of code systems, as in Java's `CodeSystemValidator`. Properties and supplements have
//! modules of their own.

use crate::validator::nulls::{ELEMENT, null_pointer, null_result};
use super::code_system_properties::Properties;
use super::value_set::resolution_rule;
use crate::fhirpath::text::{is_integer, ParseNumber};
use crate::terminology::java::eq_ignore_case;
use crate::terminology::model::CodeSystem;
use crate::validator::advisor::SpecialRule;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::scope::Scope;
use crate::validator::{Result, Validator};
use crate::{hint, rule, warning};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

/// The code system being checked, with what most checks need.
pub(super) struct Subject<'a> {
    pub(super) el: &'a El,
    pub(super) path: &'a Rc<Path>,
    pub(super) url: Option<String>,
    pub(super) content: Option<String>,
    /// The code system that this one supplements.
    pub(super) supplements: Option<String>,
    /// Concepts at any level.
    count: usize,
}

impl Subject<'_> {
    pub(super) fn is(&self, content: &str) -> bool {
        self.content.as_deref() == Some(content)
    }
}

/// What has been seen while going through the concepts.
#[derive(Default)]
pub(super) struct Seen {
    pub(super) codes: HashSet<Option<String>>,
    /// Each of these is said once.
    no_display: bool,
    no_definition: bool,
}

fn count_concepts(el: &El) -> usize {
    let concepts = el.children_named("concept");
    concepts.len() + concepts.iter().map(count_concepts).sum::<usize>()
}

impl Validator {
    pub(super) fn check_code_system(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let subject = Subject {
            el,
            path,
            url: el.text("url"),
            content: el.text("content"),
            supplements: el.text("supplements"),
            count: count_concepts(el),
        };
        let applies = |rule| self.advisor().applies(rule, &path.literal());
        let mut ok = true;
        if applies(SpecialRule::CodeSystemMetadata) {
            self.check_metadata(m, &subject)?;
        }
        let mut base = None;
        if applies(SpecialRule::CodeSystemValueSet) {
            if let Some(value_set) = el.stated("valueSet") {
                if subject.is("supplement") {
                    base = self.supplemented(&subject)?;
                }
                ok &= self.check_all_codes(m, &subject, &value_set, base.as_deref())?;
            }
        }
        if applies(SpecialRule::CodeSystemSupplement)
            && (subject.is("supplement") || subject.supplements.is_some())
        {
            ok &= self.check_supplement(m, &subject)?;
        }
        if path.is_contained() {
            // JAVA-BUG(contained-code-system): the hint is given in a Questionnaire or a CodeSystem, where a contained
            // code system is fine, and not elsewhere. Right would be the opposite.
            let root = scope.root.fhir_type(&self.context);
            let fine = !matches!(root.as_str(), "Questionnaire" | "CodeSystem");
            hint!(m, "business-rule", path, fine, "CODESYSTEM_NOT_CONTAINED");
        } else {
            let needs_case = el.text("content").as_deref() != Some("supplement");
            let more: &[&str] = if needs_case { &["content", "caseSensitive"] } else { &["content"] };
            ok &= self.check_shareable(m, el, path, "CODESYSTEM", more);
        }
        let mut properties = None;
        if applies(SpecialRule::CodeSystemProperty) {
            let mut all = Properties::default();
            for (i, p) in el.children_named("property").iter().enumerate() {
                let path = self.step(path, p, Some(i));
                ok &= self.check_property_definition(m, &subject, p, &path, &mut all)?;
            }
            properties = Some(all);
        }
        let concepts = el.children_named("concept");
        let mut seen = Seen::default();
        for (i, c) in concepts.iter().enumerate() {
            ok &= self.check_defined_concept(m, &subject, c, &self.step(path, c, Some(i)), base.as_deref(), &mut seen)?;
        }
        if let Some(mut properties) = properties {
            for (i, c) in concepts.iter().enumerate() {
                let path = self.step(path, c, Some(i));
                ok &= self.check_concept_properties(m, &subject, c, &path, &seen, &mut properties)?;
            }
        }
        Ok(ok)
    }

    /// The code system that a supplement is for, if it is at hand.
    pub(super) fn supplemented(&self, s: &Subject) -> Result<Option<Arc<CodeSystem>>> {
        let rule = resolution_rule(s.el.child("supplements").as_ref())?;
        let Some(url) = s.supplements.as_deref() else { return Ok(None) };
        Ok(self.terminology.fetch_code_system(url, rule, None, None))
    }

    fn check_metadata(&self, m: &mut Messages, s: &Subject) -> Result<()> {
        let kind = "business-rule";
        // Messages about an element have its path, but not its position.
        let child = |name: &str| s.el.child(name).map(|e| self.step(s.path, &e, None).literal());
        let at = |name: &str| child(name).unwrap_or_else(|| s.path.literal());
        if let Some(url) = s.url.as_ref().filter(|u| self.settings.for_publication && u.contains("hl7.org")) {
            let is_shared = url.contains("terminology.hl7.org") || url.contains("hl7.org/cda/stds/core");
            hint!(m, kind, s.path, is_shared, "CODESYSTEM_THO_CHECK");
        }
        let case = s.el.stated("caseSensitive");
        let hierarchy = s.el.stated("hierarchyMeaning");
        if let Some(supplements) = s.supplements.as_ref().filter(|s| !s.is_empty()) {
            if !s.is("supplement") {
                // JAVA-BUG(supplement-without-content): the place of the message is that of `content`, without a look
                // whether it is there, which ends the validation. Right would be the place of the resource.
                let at = child("content").ok_or_else(|| null_pointer(&format!("{ELEMENT}.getProperty()"), "\"element\""))?;
                rule!(m, kind, &*at, false, "CODESYSTEM_CS_HL7_PRESENT_ELEMENT_SUPPL_WRONG");
            }
            if let Some(url) = s.url.as_ref().filter(|u| !u.is_empty()) {
                let differs = supplements.split('|').next() != Some(url.as_str());
                let version = s.el.stated("version").map(|v| format!("|{v}")).unwrap_or_default();
                rule!(m, kind, &*at("url"), differs, "CODESYSTEM_CS_SUPP_SAME_URL", format!("{url}{version}"));
            }
            let id = "CODESYSTEM_CS_HL7_PRESENT_ELEMENT_SUPPL";
            rule!(m, kind, &*at("caseSensitive"), case.is_none(), id, "caseSensitive");
        } else {
            let is_hl7 = s.url.as_ref().is_some_and(|u| u.contains("hl7.org") || u.contains("fhir.org"));
            let should = "CODESYSTEM_CS_HL7_MISSING_ELEMENT_SHOULD";
            let other = "CODESYSTEM_CS_NONHL7_MISSING_ELEMENT";
            match (s.content.as_ref().filter(|c| !c.is_empty()), is_hl7) {
                (None, true) => {
                    let id = "CODESYSTEM_CS_HL7_MISSING_ELEMENT_SHALL";
                    rule!(m, kind, &*at("content"), false, id, "content");
                }
                (None, false) => {
                    warning!(m, kind, &*at("content"), false, other, "content");
                }
                _ => {
                    let id = "CODESYSTEM_CS_HL7_PRESENT_ELEMENT_SUPPL_MISSING";
                    rule!(m, kind, &*at("content"), !s.is("supplement"), id);
                }
            }
            let mut advise = |name: &str| match is_hl7 {
                true => warning!(m, kind, &*at(name), false, should, name),
                false => hint!(m, kind, &*at(name), false, other, name),
            };
            if case.is_none() {
                advise("caseSensitive");
            }
            let is_nested = s.el.children_named("concept").iter().any(|c| c.has_child("concept"));
            if hierarchy.is_none() && is_nested {
                advise("hierarchyMeaning");
            }
        }
        if hierarchy.as_deref() == Some("classified-with") {
            let needed = s.el.child("versionNeeded");
            let path = needed.as_ref().map_or(s.path.clone(), |v| self.step(s.path, v, None));
            let is_needed = needed.is_some_and(|v| v.value.as_deref() == Some("true"));
            warning!(m, kind, &path, is_needed, "CODESYSTEM_CS_CLASSIFIED_WITH_VERSION_NEEDED");
        }
        let is_empty = s.count == 0 && s.is("complete");
        warning!(m, kind, &*s.path.literal(), !is_empty, "CODESYSTEM_CS_COMPLETE_AND_EMPTY");
        self.check_stated_count(m, s)?;
        if let Some(c) = s.el.child("concept").filter(|_| s.is("not-present")) {
            let path = self.step(s.path, &c, Some(0));
            rule!(m, "invalid", &path, false, "CODESYSTEM_CS_COUNT_NO_CONTENT_ALLOWED");
        }
        Ok(())
    }

    /// Compares the count that is stated with that of the concepts.
    fn check_stated_count(&self, m: &mut Messages, s: &Subject) -> Result<()> {
        let Some(el) = s.el.child("count") else { return Ok(()) };
        let stated = el.value.as_deref().filter(|v| is_integer(v)).and_then(|v| v.parse_number::<i64>().ok());
        let Some(stated) = stated.filter(|n| *n >= 0) else { return Ok(()) };
        let path = self.step(s.path, &el, None);
        let count = s.count as i64;
        match s.content.as_deref() {
            Some("complete") => {
                let id = "CODESYSTEM_CS_COUNT_COMPLETE_WRONG";
                rule!(m, "invalid", &path, count == stated, id, count, stated);
            }
            Some("example" | "fragment") => {
                let id = "CODESYSTEM_CS_COUNT_FRAGMENT_WRONG";
                warning!(m, "invalid", &path, count < stated, id, count, stated);
            }
            Some("not-present") => {
                let concepts = s.el.children_named("concept");
                if let Some(c) = concepts.first() {
                    let path = self.step(s.path, c, None);
                    hint!(m, "invalid", &path, stated > 0, "CODESYSTEM_CS_COUNT_NOTPRESENT_ZERO", stated);
                }
            }
            Some("supplement") => {
                if let Some(base) = self.supplemented(s)? {
                    let node = base.node.as_ref().and_then(|n| n.get("count")?.primitive_text()?.parse_number().ok());
                    let expected: i64 = node.unwrap_or(0);
                    // JAVA-BUG(count-of-a-supplement): The count of a supplement is that of its own concepts.
                    let id = "CODESYSTEM_CS_COUNT_SUPPLEMENT_WRONG";
                    rule!(m, "invalid", &path, count == expected, id, expected, stated);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Checks the value set that is said to have all codes.
    fn check_all_codes(
        &self,
        m: &mut Messages,
        s: &Subject,
        value_set: &str,
        base: Option<&CodeSystem>,
    ) -> Result<bool> {
        let (kind, literal) = ("business-rule", s.path.literal());
        let at = || &*literal;
        if !s.is("supplement") {
            hint!(m, kind, at(), s.is("complete"), "CODESYSTEM_CS_NO_VS_NOTCOMPLETE");
        } else if let Some(base) = base {
            let own = base.node.as_ref().and_then(|n| n.str_at("valueSet"));
            if own.is_some() {
                warning!(m, kind, at(), own == Some(value_set), "CODESYSTEM_CS_NO_VS_SUPPLEMENT2", own);
            } else {
                warning!(m, kind, at(), false, "CODESYSTEM_CS_NO_VS_SUPPLEMENT1");
            }
        } else {
            warning!(m, kind, at(), false, "CODESYSTEM_CS_NO_VS_NOTCOMPLETE");
        }
        let rule = resolution_rule(s.el.child("valueSet").as_ref())?;
        let Some(vs) = self.terminology.fetch_value_set(value_set, rule, None, None) else { return Ok(true) };
        let url = s.url.as_deref();
        let [include] = vs.includes() else {
            return Ok(rule!(m, kind, at(), false, "CodeSystem_CS_VS_Invalid", url, value_set));
        };
        let system = include.system.as_deref().ok_or_else(|| {
            null_result("String.equals(Object)", "org.hl7.fhir.model.core.ValueSet$ConceptSetComponent.getSystem()")
        })?;
        if !rule!(m, kind, at(), Some(system) == url, "CodeSystem_CS_VS_WrongSystem", url, value_set, system) {
            return Ok(false);
        }
        let is_whole = include.value_sets.is_empty() && include.concepts.is_empty() && !include.has_filter();
        let mut ok = rule!(m, kind, at(), is_whole, "CodeSystem_CS_VS_IncludeDetails", url, value_set);
        if vs.expansion.is_some() {
            let listed = vs.contains().len();
            let id = "CODESYSTEM_CS_VS_EXP_MISMATCH";
            ok &= rule!(m, kind, at(), listed == s.count, id, url, value_set, s.count, listed);
        }
        Ok(ok)
    }

    /// Checks a concept and those in it. Messages have the position of the code system.
    fn check_defined_concept(
        &self,
        m: &mut Messages,
        s: &Subject,
        concept: &El,
        path: &Rc<Path>,
        base: Option<&CodeSystem>,
        seen: &mut Seen,
    ) -> Result<bool> {
        let kind = "business-rule";
        let code = concept.text("code");
        let at = || (s.el, path.literal());
        // JAVA-BUG(same-code-by-case): right would be to ignore case if the code system does.
        let is_new = seen.codes.insert(code.clone());
        let mut ok = rule!(m, kind, at(), is_new, "CODESYSTEM_DUPLICATE_CODE", code.clone());
        if super::shareable::is_hl7(s.el) {
            if !seen.no_display {
                let has = concept.has_child("display");
                seen.no_display = !warning!(m, kind, at(), has, "CODESYSTEM_CONCEPT_NO_DISPLAY", code.clone());
            }
            if !seen.no_definition {
                let has = concept.has_child("definition");
                seen.no_definition = !warning!(m, kind, at(), has, "CODESYSTEM_CONCEPT_NO_DEFINITION", code.clone());
            }
        }
        if self.advisor().applies(SpecialRule::CodeSystemDesignation, &path.literal()) {
            if let Some(base) = base {
                self.compare_display(m, s, concept, path, base)?;
            }
            for (i, d) in concept.children_named("designation").iter().enumerate() {
                self.check_designation(m, s, concept, d, &self.step(path, d, Some(i)));
            }
        }
        for (i, c) in concept.children_named("concept").iter().enumerate() {
            ok &= self.check_defined_concept(m, s, c, &self.step(path, c, Some(i)), base, seen)?;
        }
        Ok(ok)
    }

    /// Hints at a supplement that changes a display without giving a language.
    fn compare_display(
        &self,
        m: &mut Messages,
        s: &Subject,
        concept: &El,
        path: &Rc<Path>,
        base: &CodeSystem,
    ) -> Result<()> {
        let (Some(display), Some(code)) = (concept.stated("display"), concept.text("code")) else { return Ok(()) };
        let Some(i) = base.find(&code) else { return Ok(()) };
        let own = base.concepts[i].display.as_deref().ok_or_else(|| {
            let of = "org.hl7.fhir.model.core.CodeSystem$ConceptDefinitionComponent.getDisplay()";
            null_result("String.equalsIgnoreCase(String)", of)
        })?;
        if eq_ignore_case(own, &display) {
            return Ok(());
        }
        let language = s.el.text("language");
        let same = match (&language, &base.meta.language) {
            (None, None) => true,
            (Some(_), None) => return Err(null_result("String.equals(Object)", "org.hl7.fhir.model.core.CodeSystem.getLanguage()")),
            (a, b) => a == b,
        };
        let language = language.as_deref().unwrap_or("undefined");
        let at = (s.el, path.literal());
        hint!(m, "business-rule", at, !same, "CODESYSTEM_SUPP_NO_DISPLAY", display, own, language);
        Ok(())
    }

    /// A designation without a use or a language of its own is another display.
    fn check_designation(&self, m: &mut Messages, s: &Subject, concept: &El, designation: &El, path: &Rc<Path>) {
        if designation.has_child("use") || designation.has_child("additionalUse") {
            return;
        }
        let Some(display) = concept.text("display") else { return };
        let (own, language) = (s.el.text("language"), designation.text("language"));
        let value = designation.text("value");
        let same = value.as_ref() == Some(&display);
        let at = (s.el, path.literal());
        match own {
            None if language.is_none() => {
                let id = "CODESYSTEM_DESIGNATION_DISP_CLASH_NO_LANG";
                warning!(m, "business-rule", at, same, id, value, display);
            }
            Some(own) if language.as_ref().is_none_or(|l| *l == own) => {
                let id = "CODESYSTEM_DESIGNATION_DISP_CLASH_LANG";
                warning!(m, "business-rule", at, same, id, value, display, own);
            }
            _ => {}
        }
    }
}
