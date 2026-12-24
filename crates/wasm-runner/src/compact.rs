use fhirsmith_next::{PointProvider, TxError};
use pack_trust::compact::{LOINC, Projection, SCT};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

// A primary language range such as "en" includes the edition's "en-US".
// A specific alternative dialect still requires a designation we do not have.
fn accepts_default(requested: &str, default: &str) -> bool {
    requested.eq_ignore_ascii_case(default)
        || default.split_once('-').is_some_and(|(primary, _)| {
            !primary.is_empty() && requested.eq_ignore_ascii_case(primary)
        })
}

#[test]
fn compact_language_range() {
    assert!(accepts_default("en", "en-US"));
    assert!(accepts_default("EN-us", "en-US"));
    assert!(!accepts_default("en-GB", "en-US"));
    assert!(!accepts_default("fr", "en-US"));
    assert!(!accepts_default("en-US", "en"));
}

#[derive(Default)]
pub struct Compact {
    pub editions: HashMap<String, Arc<Projection>>,
    pub warn: bool,
    pub notes: Mutex<Vec<Value>>,
}
impl Compact {
    pub fn provider(&self, sys: &str) -> Option<&Projection> {
        self.editions.get(sys).map(AsRef::as_ref)
    }
    fn error(&self, reason: &str, _witness: &str) -> TxError {
        TxError::new(422, "not-supported", reason)
    }
    fn note(&self, reason: &str, witness: &str, warn: bool) {
        let mut notes = self.notes.lock().unwrap();
        let g = json!({"reason":reason,"witness":witness,"severity":if warn{"warning"}else{"uncovered"}});
        if !notes.contains(&g) {
            notes.push(g)
        }
    }
    pub fn reset(&self) {
        self.notes.lock().unwrap().clear()
    }
    pub fn check_display(
        &self,
        sys: &str,
        code: &str,
        display: Option<&str>,
        lang: Option<&str>,
    ) -> Result<bool, TxError> {
        let Some(p) = self.provider(sys) else {
            return Ok(false);
        };
        let Some(i) = p.rank(code) else {
            return Ok(false);
        };
        let nondefault =
            lang.is_some_and(|l| !accepts_default(l, &p.desc.compact.default_language));
        if !nondefault && display.is_none() {
            return Ok(false);
        }
        if !nondefault && p.has_displays() && p.display(i).ok().as_deref() == display {
            return Ok(false);
        }
        let why = if nondefault || p.has_displays() {
            "compact-synonym-unchecked"
        } else {
            "compact-display-unchecked"
        };
        // Missing display evidence is not a negative code verdict. Check
        // membership independently, while strict coverage stays incomplete.
        self.note(why, sys, self.warn);
        Ok(true)
    }
    pub fn inspect(&self, v: &mut Value, lang: Option<&str>) -> Result<(), TxError> {
        match v {
            Value::Object(o) => {
                if let (Some(s), Some(c)) = (
                    o.get("system").and_then(Value::as_str),
                    o.get("code").and_then(Value::as_str),
                ) {
                    if self.check_display(s, c, o.get("display").and_then(Value::as_str), lang)? {
                        o.remove("display");
                    }
                }
                for x in o.values_mut() {
                    self.inspect(x, lang)?
                }
            }
            Value::Array(a) => {
                for x in a {
                    self.inspect(x, lang)?
                }
            }
            _ => (),
        }
        Ok(())
    }
    pub fn stub(p: &Projection) -> Value {
        json!({"resourceType":"CodeSystem","url":p.desc.system,"version":p.desc.version,"status":"active","content":"complete","caseSensitive":true,"language":p.desc.compact.default_language,"concept":[]})
    }
    fn checked(&self, sys: &str, v: Option<&str>) -> Result<&Projection, TxError> {
        self.provider(sys)
            .filter(|p| v.is_none_or(|x| x.is_empty() || x == p.desc.version))
            .ok_or_else(|| self.error("compact-version-unsupported", sys))
    }
}
impl PointProvider for Compact {
    fn handles(&self, sys: &str, _: Option<&str>) -> bool {
        self.provider(sys).is_some()
    }
    fn lookup(&self, sys: &str, v: Option<&str>, code: &str) -> Result<Option<Value>, TxError> {
        let p = self.checked(sys, v)?;
        if sys == SCT && code.contains([':', '+', '|', '{']) {
            return Err(self.error("compact-expression-unsupported", code));
        }
        let Some(i) = p.rank(code) else {
            return Ok(None);
        };
        let mut f = json!({"code":code,"inactive":!p.active(i)});
        if p.has_displays() {
            f["display"] = json!(
                p.display(i)
                    .map_err(|_| self.error("compact-display-unchecked", code))?
            )
        }
        Ok(Some(f))
    }
    fn matches(
        &self,
        sys: &str,
        v: Option<&str>,
        code: Option<&str>,
        filters: &[Value],
    ) -> Result<bool, TxError> {
        let p = self.checked(sys, v)?;
        let i = code.and_then(|c| p.rank(c));
        let mut ok = code.is_none() || i.is_some();
        for f in filters {
            let value = f["value"].as_str().unwrap_or("");
            match (sys, f["property"].as_str(), f["op"].as_str()) {
                (LOINC, Some("CLASSTYPE"), Some("=")) if matches!(value, "1" | "2" | "3" | "4") => {
                    ok &= i.is_none_or(|i| p.class(i) == value.parse().ok())
                }
                (SCT, Some("concept"), Some("is-a")) => {
                    let Some(r) = p.desc.compact.covered_roots.iter().position(|c| c == value)
                    else {
                        return Err(self.error("compact-filter-unsupported", value));
                    };
                    ok &= i.is_none_or(|i| p.isa(i, r))
                }
                (_, Some("constraint" | "expression" | "ecl"), _) => {
                    return Err(self.error("compact-ecl-unsupported", value));
                }
                _ => return Err(self.error("compact-filter-unsupported", &f.to_string())),
            }
        }
        Ok(ok)
    }
}
