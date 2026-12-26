//! Definitions that apply to some versions of FHIR only.

use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::{Failure, Result};
use super::VERSION_USE;
use crate::{rule, version};
use std::rc::Rc;

pub const START: &str = "startFhirVersion";
pub const END: &str = "endFhirVersion";

/// The releases Java looks at.
const RELEASES: [&str; 5] = ["1.0", "3.0", "4.0", "4.3", "5.0"];

fn number(v: &str) -> Option<(u32, u32)> {
    let label = version::maj_min(v)?;
    let (major, minor) = label.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The releases from one version to another.
pub fn published(start: Option<&str>, end: Option<&str>) -> Result<Vec<&'static str>> {
    let read = |v: Option<&str>, which: &str| {
        let v = v.filter(|v| !v.is_empty());
        let shown = || v.map_or("null".into(), |v| format!("'{}'", version::fix_special(v)));
        v.filter(|v| version::is_semver(version::fix_special(v))).and_then(number).ok_or_else(|| Failure::Exception(format!("Invalid {which} version: {}", shown())))
    };
    let (start, end) = (read(start, "startVer")?, read(end, "stopVer")?);
    Ok(RELEASES.into_iter().filter(|r| number(r).is_some_and(|r| start <= r && r <= end)).collect())
}

/// The versions of FHIR from which and up to which something applies, as far as they are stated and valid.
#[derive(Default)]
pub struct Limits {
    pub start: Option<String>,
    pub end: Option<String>,
}

impl Limits {
    /// Those that an element of the file states. One that is no version is reported, and does not count: Java ends there.
    /// `wildcards` says whether the first version may have them. Also gives whether all is well.
    pub fn of(m: &mut Messages, el: &El, at: &Rc<Path>, wildcards: bool) -> (Limits, bool) {
        let Some(stated) = el.extension(VERSION_USE) else { return (Limits::default(), true) };
        let limit = |name: &str| stated.extension_text(name).filter(|v| !v.is_empty());
        let mut limits = Limits { start: limit(START), end: None };
        let mut ok = match wildcards {
            true => keep_valid(m, &mut limits.start, "from", at, version::is_semver_with_wildcards),
            false => limits.has_plain_start(m, at),
        };
        limits.end = limit(END);
        ok &= keep_valid(m, &mut limits.end, "up to", at, version::is_semver);
        (limits, ok)
    }

    /// Whether the first version has no wildcards. If it has, it is reported, and does not count any more.
    pub fn has_plain_start(&mut self, m: &mut Messages, at: &Rc<Path>) -> bool {
        keep_valid(m, &mut self.start, "from", at, version::is_semver)
    }

    /// Whether what has these limits applies to a version.
    pub fn include(&self, version: &str) -> Result<bool> {
        version::applies(self.start.as_deref(), self.end.as_deref(), version).map_err(Failure::Exception)
    }
}

fn keep_valid(m: &mut Messages, limit: &mut Option<String>, which: &str, at: &Rc<Path>, is_valid: fn(&str) -> bool) -> bool {
    let Some(v) = limit.take_if(|v| !is_valid(version::fix_special(v))) else { return true };
    // Own text: Java has no message for this.
    let text = format!("The extension version-specific-use says {which} which version of FHIR this applies, but '{v}' is not a valid version, and is ignored");
    rule!(m, "invalid", at, false, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_releases() {
        assert_eq!(published(Some("4.0.1"), Some("4.0.1")).unwrap(), ["4.0"]);
        assert_eq!(published(Some("3.0.2"), Some("5.0.0-ballot")).unwrap(), ["3.0", "4.0", "4.3", "5.0"]);
        assert!(published(Some("6.0.0"), Some("6.0.0")).unwrap().is_empty());
        assert_eq!(published(Some("5.0"), None).unwrap_err().text(), "Invalid stopVer version: null");
    }
}
