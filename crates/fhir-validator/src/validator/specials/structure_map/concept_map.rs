//! Translating codes with a ConceptMap.

use crate::validator::specials::resolution_rule;
use super::transform::Call;
use super::variables::Variables;
use super::Map;
use crate::definitions::{Binding, BindingStrength, ElementDefinition};
use crate::terminology::model::Rule;
use crate::terminology::ExpansionOptions;
use crate::validator::report::Messages;
use crate::validator::nulls::null_pointer;
use crate::validator::Result;
use crate::{rule, warning};

fn required(ed: &ElementDefinition) -> Option<&Binding> {
    let binding = ed.binding.as_ref()?;
    (binding.strength == Some(BindingStrength::Required) && binding.value_set.is_some()).then_some(binding)
}

impl Map<'_> {
    pub(super) fn check_translate(&self, m: &mut Messages, c: &Call, variables: &Variables) -> Result<bool> {
        let (at, count) = (c.path, c.parameters.len());
        let mut ok = rule!(m, "invalid", at, count == 3, "SM_TARGET_TRANSFORM_MISSING_PARAMS", "translate");
        let missing = "SM_TARGET_TRANSFORM_TRANSLATE_NO_PARAM";
        let (source, map, mode) = (c.value(0), c.value(1), c.value(2));
        ok &= rule!(m, "invalid", at, source.is_some(), missing, "source");
        let mut from = None;
        if let Some(source) = source.filter(|s| s.fhir_type(&self.v.context) == "id") {
            from = variables.find(source.value.as_deref(), true)?;
            let id = "SM_TARGET_TRANSFORM_TRANSLATE_UNKNOWN_SOURCE";
            ok &= rule!(m, "invalid", at, from.is_some(), id, &source.value);
        }
        ok &= rule!(m, "invalid", at, map.is_some(), missing, "map_uri");
        if let Some(map) = map {
            let reference = map.value.clone().ok_or_else(|| null_pointer("String.startsWith(String)", "\"reference\""))?;
            let id = "SM_TARGET_TRANSFORM_TRANSLATE_CM_NOT_FOUND";
            let map = match reference.strip_prefix('#') {
                Some(contained) => {
                    let map = self.v.load_contained(m, &c.path.literal(), &self.src, contained, "ConceptMap")?;
                    ok &= rule!(m, "not-found", at, map.is_some(), id, &reference);
                    map
                }
                None => {
                    resolution_rule(Some(&map))?;
                    let map = self.v.context.fetch_resource("ConceptMap", &reference, None).map(|r| r.node);
                    warning!(m, "not-found", at, map.is_some(), id, &reference);
                    map
                }
            };
            let from = from.and_then(|v| v.place.as_ref());
            let is_typed = from.is_some() || c.from.is_some_and(|v| v.place.is_some());
            if map.is_some() && is_typed {
                self.check_concept_map(m, c, from.map(|p| &*p.ed), c.target.map(|p| &*p.ed))?;
            }
        }
        if let Some(mode) = mode.map(|e| e.value.clone()) {
            let known = ["code", "system", "display", "Coding", "CodeableConcept"];
            let fits = mode.as_deref().is_some_and(|m| known.contains(&m));
            ok &= rule!(m, "invalid", at, fits, "SM_TARGET_TRANSFORM_TRANSLATE_CM_BAD_MODE", mode);
        }
        Ok(ok)
    }

    /// Checks that the elements a map is used for have bindings that it could be compared with.
    ///
    /// Java goes on to compare the codes, but never says what is wrong with them.
    fn check_concept_map(
        &self,
        m: &mut Messages,
        c: &Call,
        source: Option<&ElementDefinition>,
        target: Option<&ElementDefinition>,
    ) -> Result<()> {
        // JAVA-BUG(translated-codes-are-not-checked): the codes are only reported if the binding is not required, and
        // then the check does not get that far. Right would be to list the codes that have no mapping.
        for (ed, which) in [(source, "SOURCE"), (target, "TARGET")] {
            let Some(ed) = ed else { continue };
            let id = |part: &str| format!("SM_TARGET_TRANSLATE_BINDING_{part}{which}");
            let binding = required(ed);
            warning!(m, "invalid", c.path, binding.is_some(), &id(""));
            let Some(url) = binding.and_then(|b| b.value_set.as_deref()) else { continue };
            let vs = self.v.terminology.find_value_set(url, Rule::stated_of(&binding.expect("has a value set").source, "valueSet")?, None)?;
            warning!(m, "invalid", c.path, vs.is_some(), &id("VS_"), url);
            let Some(vs) = vs else { continue };
            let options = ExpansionOptions { cache_ok: true, ..ExpansionOptions::default() };
            let error = self.v.terminology.expand(&options, &vs)?.error;
            warning!(m, "invalid", c.path, error.is_none(), &id("VSE_"), &error);
        }
        Ok(())
    }
}
