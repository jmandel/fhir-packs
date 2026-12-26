//! Checks of supplements: whether the code system they are for has their codes.

use super::code_system::Subject;
use super::value_set::BATCH_SIZE;
use crate::terminology::model::{CodeSystem, Coding};
use crate::terminology::{ErrorClass, TerminologyError, ValidationOptions};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};
use crate::{hint, rule, warning};
use std::rc::Rc;

const SUPPLEMENT_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type";

/// Displays that could be in any language, at any level.
fn count_displays(el: &El) -> usize {
    let mut count = 0;
    for c in el.children_named("concept") {
        count += c.stated("display").is_some() as usize;
        count += c.children_named("designation").iter().filter(|d| d.stated("language").is_none()).count();
        count += count_displays(&c);
    }
    count
}

impl Validator {
    pub(super) fn check_supplement(&self, m: &mut Messages, s: &Subject) -> Result<bool> {
        let (kind, literal) = ("business-rule", s.path.literal());
        if s.el.stated("language").is_none() {
            let displays = count_displays(s.el);
            warning!(m, kind, &*literal, displays == 0, "CODESYSTEM_CS_SUPP_NO_LANGUAGE", displays);
        }
        let Some(target) = s.supplements.as_deref().filter(|t| !t.is_empty()) else {
            return Ok(rule!(m, kind, &*literal, false, "CODESYSTEM_CS_SUPP_NO_SUPP"));
        };
        if !self.terminology.system_support(target, None).supported {
            let nothing = !s.el.has_child("concept");
            warning!(m, kind, &*literal, nothing, "CODESYSTEM_CS_SUPP_CANT_CHECK", target);
            return Ok(true);
        }
        let base = self.supplemented(s)?;
        let mut ok = true;
        let theirs = base.as_ref().and_then(|b| b.hierarchy_meaning.as_deref());
        if let (Some(theirs), Some(own)) = (theirs, s.el.text("hierarchyMeaning")) {
            let id = "CODESYSTEM_CS_SUPP_HIERARCHY_MEANING";
            ok &= rule!(m, kind, &*literal, own == theirs, id, &own, theirs);
        }
        let mut concepts = Vec::new();
        self.list_concepts(s.el, s.path, &mut concepts);
        let limit = self.settings.code_system_limit;
        let checks = limit == 0 || concepts.len() <= limit;
        hint!(m, kind, &*literal, checks, "CODESYSTEM_CS_SUPP_TOO_MANY_CODES", concepts.len(), limit);
        if let Some(base) = base.as_ref().filter(|b| b.has_reserved_spaces()) {
            self.check_reserved_hierarchy(m, s.el, s.path, base, target, false);
        }
        Ok(self.check_supplement_codes(m, s, target, base.as_deref(), &concepts, checks)? && ok)
    }

    fn list_concepts(&self, el: &El, path: &Rc<Path>, into: &mut Vec<(El, Rc<Path>)>) {
        for (i, c) in el.children_named("concept").iter().enumerate() {
            let path = self.step(path, c, Some(i));
            into.push((c.clone(), path.clone()));
            self.list_concepts(c, &path, into);
        }
    }

    /// Codes in a space that the code system leaves to its users have no hierarchy.
    fn check_reserved_hierarchy(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        base: &CodeSystem,
        target: &str,
        is_nested: bool,
    ) {
        for (i, c) in el.children_named("concept").iter().enumerate() {
            let path = self.step(path, c, Some(i));
            let in_hierarchy = is_nested || c.has_child("concept");
            if let Some(code) = c.stated("code").filter(|code| in_hierarchy && base.is_reserved(code)) {
                let id = "CODESYSTEM_CS_SUPP_RESERVED_CODE_HIERARCHY";
                warning!(m, "business-rule", &*path.literal(), false, id, code, target);
            }
            self.check_reserved_hierarchy(m, c, &path, base, target, true);
        }
    }

    fn check_supplement_codes(
        &self,
        m: &mut Messages,
        s: &Subject,
        target: &str,
        base: Option<&CodeSystem>,
        concepts: &[(El, Rc<Path>)],
        checks: bool,
    ) -> Result<bool> {
        let kind = "business-rule";
        let (url, version) = target.split_once('|').map_or((target, None), |(u, v)| (u, Some(v)));
        let options = self.options_in(s.path.language().as_deref());
        // Such a supplement defines codes that the code system leaves to its users.
        let extends = base.filter(|_| s.el.extension_text(SUPPLEMENT_TYPE).as_deref() == Some("extension-codes"));
        if let Some((_, path)) = concepts.first() {
            rule!(m, "invalid", path, !s.is("not-present"), "CODESYSTEM_CS_COUNT_NO_CONTENT_ALLOWED");
        }
        let mut ok = true;
        let mut asks = checks && !self.settings.no_terminology_checks;
        let mut is_first = true;
        let mut batch: Vec<(Rc<Path>, Coding)> = Vec::new();
        for (concept, path) in concepts {
            let Some(code) = concept.stated("code") else { continue };
            if let Some(base) = extends {
                if base.is_reserved(&code) {
                    continue;
                }
                let id = "CODESYSTEM_CS_SUPP_EXT_CODE_NOT_RESERVED";
                warning!(m, kind, &*path.literal(), false, id, target, &code);
            }
            if !asks {
                continue;
            }
            let coding = Coding::new(Some(url), version, Some(&code));
            if !is_first {
                batch.push((path.clone(), coding));
                if batch.len() > BATCH_SIZE {
                    ok &= self.check_supplement_batch(m, target, &std::mem::take(&mut batch), &options)?;
                }
                continue;
            }
            // This one tells whether it is worth asking about the others.
            is_first = false;
            let a = self.terminology.validate_coding(&options, &coding, None)?;
            if a.error_class == Some(ErrorClass::CodeSystemUnsupported) {
                warning!(m, kind, &*path.literal(), false, "CODESYSTEM_CS_SUPP_CANT_CHECK", target);
                asks = false;
                continue;
            }
            ok &= rule!(m, kind, &*path.literal(), a.is_ok(), "CODESYSTEM_CS_SUPP_INVALID_CODE", target, &code);
        }
        Ok(self.check_supplement_batch(m, target, &batch, &options)? && ok)
    }

    fn check_supplement_batch(
        &self,
        m: &mut Messages,
        target: &str,
        batch: &[(Rc<Path>, Coding)],
        options: &ValidationOptions,
    ) -> Result<bool> {
        let Some((first, _)) = batch.first() else { return Ok(true) };
        let codings: Vec<Coding> = batch.iter().map(|(_, c)| c.clone()).collect();
        let answers = match self.terminology.validate_batch(options, &codings, None) {
            Err(TerminologyError::Fatal(e)) => return Ok(rule!(m, "exception", &*first.literal(), false, &e)),
            r => r?,
        };
        let mut ok = true;
        for ((path, coding), a) in batch.iter().zip(&answers) {
            let id = "CODESYSTEM_CS_SUPP_INVALID_CODE";
            ok &= rule!(m, "business-rule", &*path.literal(), a.is_ok(), id, target, coding.code.as_deref());
        }
        Ok(ok)
    }
}
