//! The variables of a map, with what is known about their types.

use crate::validator::nulls::{null_pointer, null_result};
use crate::definitions::{ElementDefinition, StructureDefinition};
use crate::fhirpath::host::{ConstantMode, Host};
use crate::fhirpath::TypeDetails;
use crate::validator::{Result, Validator};
use std::sync::Arc;

/// An element, and the structure that defines it.
#[derive(Clone)]
pub struct Place {
    pub sd: Arc<StructureDefinition>,
    pub ed: Arc<ElementDefinition>,
}

impl Place {
    /// Whether the structure has no snapshot, see `Map::root_of`.
    pub fn is_empty(&self) -> bool {
        self.sd.lacks_snapshot()
    }
}

#[derive(Clone)]
pub struct Variable {
    /// For an input without a name it is "null", as Java shows it.
    pub name: String,
    pub is_named: bool,
    /// `source` or `target`, or what else the map says.
    pub mode: Option<String>,
    pub max: i32,
    pub place: Option<Place>,
    /// Which of the element's types it has.
    pub type_name: Option<String>,
}

impl Variable {
    pub fn is_source(&self) -> bool {
        self.mode.as_deref() == Some("source")
    }

    pub fn set_type(&mut self, max: i32, place: Option<Place>, type_name: Option<String>) {
        (self.max, self.place, self.type_name) = (max, place, type_name);
    }

    fn matches(&self, other: &Variable) -> Result<bool> {
        if !self.is_named {
            return Err(null_pointer("String.equals(Object)", "\"this.name\""));
        }
        if self.name != other.name {
            return Ok(false);
        }
        if self.mode.is_none() {
            return Err(null_pointer("String.equals(Object)", "\"this.mode\""));
        }
        Ok(self.mode == other.mode
            && match (&self.place, &other.place) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.sd.url == b.sd.url && a.ed.path == b.ed.path && self.type_name == other.type_name
                }
                _ => false,
            })
    }
}

#[derive(Clone, Default)]
pub struct Variables(pub Vec<Variable>);

impl Variables {
    /// Adds a variable, in place of one with the same name and mode.
    pub fn add(&mut self, name: &str, mode: Option<&str>) -> Result<&mut Variable> {
        if self.0.iter().any(|v| v.name == name && v.mode.is_none()) {
            let of = "org.hl7.fhir.validation.instance.type.StructureMapValidator$VariableDefn.getMode()";
            return Err(null_result("String.equals(Object)", of));
        }
        self.0.retain(|v| !(v.name == name && v.mode.as_deref() == mode));
        let mode = mode.map(str::to_string);
        self.0.push(Variable { name: name.into(), is_named: true, mode, max: 0, place: None, type_name: None });
        Ok(self.0.last_mut().expect("just added"))
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|v| v.name == name)
    }

    pub fn get(&self, name: &str, is_source: bool) -> Option<&Variable> {
        self.0.iter().find(|v| v.name == name && v.is_source() == is_source)
    }

    /// As `get`. Java compares a missing name with those of the variables, and so fails if there are any.
    pub fn find(&self, name: Option<&str>, is_source: bool) -> Result<Option<&Variable>> {
        match name {
            Some(name) => Ok(self.get(name, is_source)),
            None if self.0.is_empty() => Ok(None),
            // JAVA-BUG(map-parameter-without-a-value): a missing name is compared with those of the variables, which ends
            // the validation. Right would be that it finds none, as where there are no variables.
            None => Err(null_pointer("String.equals(Object)", "\"name\"")),
        }
    }

    /// The variable with a name, unless there are two.
    pub fn only(&self, name: &str) -> Option<&Variable> {
        let named = self.0.iter().filter(|v| v.name == name);
        named.fold(None, |found, v| if found.is_none() { Some(v) } else { None })
    }

    /// The variable of either mode, preferably a source.
    pub fn any(&self, name: Option<&str>) -> Result<Option<&Variable>> {
        Ok(self.find(name, true)?.or(self.find(name, false)?))
    }

    pub fn matches(&self, other: &Variables) -> Result<bool> {
        if self.0.len() != other.0.len() {
            return Ok(false);
        }
        for (a, b) in self.0.iter().zip(&other.0) {
            if !a.matches(b)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl Validator {
    /// The type of a variable, if it has one.
    pub(super) fn type_of_variable(&self, v: &Variable) -> Option<String> {
        if let Some(t) = &v.type_name {
            let types = v.place.iter().flat_map(|p| &p.ed.types);
            let stated = types.map(|t| &t.code).find(|c| self.fetch_type(c).is_some_and(|sd| sd.type_name == *t));
            return Some(stated.unwrap_or(t).clone());
        }
        let Place { sd, ed } = v.place.as_ref()?;
        if !ed.path.contains('.') {
            return Some(ed.path.clone());
        }
        let [only] = ed.types.as_slice() else { return None };
        match self.fetch_type(&only.raw_code) {
            Some(t) if t.is_abstract => Some(format!("{}#{}", sd.url, ed.path)),
            _ => only.stated_code().map(str::to_string),
        }
    }

    pub(super) fn describe_variable(&self, v: &Variable) -> String {
        let t = self.type_of_variable(v).unwrap_or_else(|| "null".into());
        format!("{} : {t} ({})", v.name, v.mode.as_deref().unwrap_or("null"))
    }

    pub(super) fn describe_variables(&self, list: &Variables) -> String {
        list.0.iter().map(|v| self.describe_variable(v)).collect::<Vec<_>>().join(", ")
    }
}

/// Lets expressions use the variables of a map.
pub struct MapHost<'a> {
    pub validator: &'a Validator,
    pub variables: &'a Variables,
}

impl Host for MapHost<'_> {
    fn has_context(&self) -> bool {
        true
    }

    fn constant_type(&self, name: &str, _: ConstantMode) -> crate::fhirpath::Result<Option<TypeDetails>> {
        let Some(v) = self.variables.only(name).filter(|v| v.place.is_some()) else { return Ok(None) };
        if v.type_name.is_none() && v.place.as_ref().is_some_and(Place::is_empty) {
            let of = "org.hl7.fhir.model.core.ElementDefinition.getPath()";
            return Err(null_result("String.contains(java.lang.CharSequence)", of).text().to_string().into());
        }
        let t = self.validator.type_of_variable(v);
        Ok(Some(TypeDetails::singleton(t.as_deref().unwrap_or("null"))))
    }

    fn function(&self, name: &str) -> Option<(usize, usize)> {
        super::super::definition::Checking { has_context: true }.function(name)
    }

    fn check_function(&self, name: &str, focus: &TypeDetails, p: &[TypeDetails]) -> crate::fhirpath::Result<TypeDetails> {
        super::super::definition::Checking { has_context: true }.check_function(name, focus, p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_can_be_used_for_a_source_and_a_target() {
        let mut v = Variables::default();
        v.add("a", Some("source")).unwrap();
        v.add("a", Some("target")).unwrap().max = 1;
        v.add("a", Some("target")).unwrap().max = 2;
        assert_eq!((v.0.len(), v.get("a", false).unwrap().max), (2, 2));
        assert!(v.find(Some("a"), false).unwrap().is_some() && v.find(None, false).is_err());
        assert!(v.only("a").is_none() && v.any(Some("a")).unwrap().unwrap().is_source() && v.any(None).is_err() && !v.has("b"));
        let mut w = v.clone();
        assert!(v.matches(&w).unwrap());
        w.add("b", None).unwrap();
        assert!(w.add("b", Some("source")).is_err() && w.matches(&w.clone()).is_err());
        assert!(!v.matches(&w).unwrap());
        w.0[0].is_named = false;
        assert!(w.matches(&w.clone()).is_err());
    }
}
