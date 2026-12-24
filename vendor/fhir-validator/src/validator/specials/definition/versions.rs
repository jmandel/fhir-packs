//! Definitions that apply to some versions of FHIR only.

use super::super::super::node::El;
use super::super::super::{Failure, Result, Validator};
use super::VERSION_USE;
use crate::version;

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
        let shown = || v.map_or("null".into(), |v| format!("'{}'", version::fix_special(v)));
        v.and_then(number).ok_or_else(|| Failure::Exception(format!("Invalid {which} version: {}", shown())))
    };
    let (start, end) = (read(start, "startVer")?, read(end, "stopVer")?);
    Ok(RELEASES.into_iter().filter(|r| number(r).is_some_and(|r| start <= r && r <= end)).collect())
}

impl Validator {
    /// Whether an element, such as a target profile, applies to the version being validated.
    pub(in crate::validator::specials) fn is_for_this_version(&self, el: &El) -> Result<bool> {
        let Some(limits) = el.extension(VERSION_USE) else { return Ok(true) };
        let limit = |name: &str| limits.extension_text(name);
        version::applies(limit(START).as_deref(), limit(END).as_deref(), &self.context.version).map_err(Failure::Exception)
    }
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
