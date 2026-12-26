//! ImplementationGuide, as in Java's `ImplementationGuideValidator`: its dependencies, and what HL7
//! wants its own guides to state.

use super::{resolution_rule, STANDARDS_STATUS};
use crate::fhirpath::regex::Pattern;
use crate::validator::extension::release_name;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result, Validator};
use crate::{rule, version, warning};
use std::rc::Rc;

const WORKGROUP: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-wg";
const MATURITY: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fmm";
const PACKAGE_ID: &str = "^[a-zA-Z][A-Za-z0-9\\_\\-]*(\\.[A-Za-z0-9\\_\\-]+)+$";
const PACKAGE_VERSION: &str =
    "^[A-Za-z][A-Za-z0-9\\_\\-]*(\\.[A-Za-z0-9\\_\\-]+)+\\#[A-Za-z0-9\\-\\_\\$]+(\\.[A-Za-z0-9\\-\\_\\$]+)*$";
const RULE: &str = "business-rule";

fn matches(pattern: &str, text: &str) -> bool {
    Pattern::new(pattern).and_then(|p| p.matches(text)).unwrap_or(false)
}

/// The day in the date of a package, which begins with `yyyymmdd`.
fn day(date: &str) -> Option<String> {
    let part = |from, to| date.get(from..to).filter(|p| p.chars().all(|c| c.is_ascii_digit()));
    Some(format!("{}-{}-{}", part(0, 4)?, part(4, 6)?, part(6, 8)?))
}

/// The day so many months before today, or the last of its month.
fn months_ago(months: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (year, month, day) = civil((now / 86400) as i64);
    let month = year * 12 + month - 1 - months;
    let (year, month) = (month.div_euclid(12), month.rem_euclid(12) + 1);
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        2 => 28 + i64::from(is_leap),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    format!("{year:04}-{month:02}-{:02}", day.min(last))
}

/// Year, month and day of a day since 1970, by the algorithm of Howard Hinnant.
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (year + era * 400 + i64::from(month <= 2), month, day)
}

impl Validator {
    pub(super) fn check_implementation_guide(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let at = || (el, path.literal());
        let stated = el.children_named("fhirVersion");
        let versions: Vec<String> = stated.iter().filter_map(|e| e.primitive_value()).collect();
        warning!(m, RULE, at(), !stated.is_empty(), "IG_NO_VERSION");
        let mut ok = true;
        for (i, d) in el.children_named("dependsOn").iter().enumerate() {
            let path = path.push(&self.context, d.clone(), Some(i), None, None);
            ok &= self.check_dependency(m, d, &path, &versions)?;
        }
        if el.text("url").is_some_and(|u| u.starts_with("http://hl7.org/fhir/")) {
            ok &= rule!(m, RULE, at(), el.has_extension(STANDARDS_STATUS), "IG_HL7_STANDARDS_STATUS_REQUIRED");
            ok &= rule!(m, RULE, at(), el.has_extension(WORKGROUP), "IG_HL7_WG_REQUIRED");
            warning!(m, RULE, at(), el.has_extension(MATURITY), "IG_HL7_FMM_SHOULD");
        }
        Ok(ok)
    }

    fn check_dependency(&self, m: &mut Messages, el: &El, path: &Rc<Path>, versions: &[String]) -> Result<bool> {
        let mut uri = el.text("uri");
        let version = el.text("version");
        let mut ok = true;
        if let Some((url, stated)) = uri.clone().as_deref().and_then(|u| u.split_once('|')) {
            uri = Some(url.to_string());
            let is_guide = url.contains("/ImplementationGuide/");
            ok &= match &version {
                _ if stated.is_empty() => rule!(m, RULE, path, false, "IG_DEPENDENCY_CAN_VERSION_NONE", stated),
                None => rule!(m, RULE, path, false, "IG_DEPENDENCY_CAN_VERSION_ALONE", stated),
                // JAVA-BUG(two-versions-of-a-dependency): the URL is tested here, and not whether the versions agree.
                Some(v) if v != stated => {
                    rule!(m, RULE, path, is_guide, "IG_DEPENDENCY_CAN_VERSION_ERROR", stated, v)
                }
                Some(_) => true,
            };
        }
        let is_guide = uri.as_deref().is_none_or(|u| u.contains("/ImplementationGuide/"));
        ok &= rule!(m, RULE, path, is_guide, "IG_DEPENDENCY_DIRECT", &uri);
        let id = el.text("packageId");
        let is_valid = id.as_deref().is_none_or(|i| matches(PACKAGE_ID, i));
        ok &= rule!(m, RULE, path, is_valid, "IG_DEPENDENCY_INVALID_PACKAGEID", &id);
        let before = m.list.len();
        let checked = resolution_rule(el.child("uri").as_ref()).and_then(|_| {
            self.check_dependency_package(m, path, uri.as_deref(), id, version.as_deref(), versions, &mut ok)
        });
        // JAVA-BUG(messages-left-out-at-the-limit): every exception is caught here, also the one that says that the limit
        // on messages is reached, and it is only told if there is no version. Right would be to pass that one on.
        if version.is_some() {
            m.forget_excess(before);
        }
        if let Err(e) = checked {
            match e {
                // JAVA-BUG(dependency-check-that-fails): the warning is only given if there is no version, by the
                // condition of the one before it. Right would be to give it always.
                Failure::Exception(e) | Failure::Thrown(_, e) => warning!(m, RULE, path, version.is_some(), "IG_DEPENDENCY_EXCEPTION", e),
                e => return Err(self.missing(e.text())),
            };
        }
        Ok(ok)
    }

    /// Looks for the package, and checks that it goes with the guide and with its versions of FHIR.
    #[allow(clippy::too_many_arguments)]
    fn check_dependency_package(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        uri: Option<&str>,
        mut id: Option<String>,
        version: Option<&str>,
        versions: &[String],
        ok: &mut bool,
    ) -> Result<()> {
        let missing = || Failure::Missing("looking for packages in a registry".into());
        let registry = self.packages.as_ref().ok_or_else(missing);
        let guide = uri.and_then(|u| self.context.fetch_resource("ImplementationGuide", u, None));
        warning!(m, RULE, path, guide.is_some(), "IG_DEPENDENCY_INVALID_URL", uri);
        // Packages without a guide are given one, which has nothing but its identity.
        let is_real = guide.is_none_or(|g| g.node.str_at("name").is_some());
        if let (Some(uri), Some(id), true) = (uri, &id, is_real) {
            let registry = registry.as_ref().map_err(Clone::clone)?;
            let known = registry.id_of(uri, Some(id))?;
            let canonical = registry.url_of(id)?;
            // R6 is not fully defined, so its packages go by the name of R5.
            let own = Some(self.context.version.as_str()).filter(|v| !v.starts_with("6."));
            let suffix = release_name(own.unwrap_or("5.0.0")).to_lowercase();
            let fits = |k: &String| k == id || id.starts_with(&format!("{k}.{suffix}"));
            let same = known.as_ref().is_none_or(fits);
            *ok &= rule!(m, RULE, path, same, "IG_DEPENDENCY_CLASH_PACKAGEID", uri, &known, id);
            let below = |c: &String| uri.starts_with(&format!("{}/ImplementationGuide", c.trim_end_matches('/')));
            let same = canonical.as_ref().is_none_or(|c| c == uri || below(c));
            *ok &= rule!(m, RULE, path, same, "IG_DEPENDENCY_CLASH_CANONICAL", id, &canonical, uri);
        }
        if id.is_none() && *ok {
            let registry = registry.as_ref().map_err(Clone::clone)?;
            let absent = || crate::validator::nulls::null_pointer("String.equals(Object)", "\"canonicalUrl\"");
            id = registry.id_of(uri.ok_or_else(absent)?, None)?;
        }
        if !*ok || !warning!(m, RULE, path, id.is_some(), "IG_DEPENDENCY_NO_PACKAGE") {
            return Ok(());
        }
        warning!(m, RULE, path, version.is_some(), "IG_DEPENDENCY_NO_VERSION");
        let (Some(id), Some(version)) = (id, version) else { return Ok(()) };
        let vid = format!("{id}#{version}");
        *ok &= rule!(m, RULE, path, matches(PACKAGE_VERSION, &vid), "IG_DEPENDENCY_INVALID_PACKAGE_VERSION", version);
        let registry = registry?;
        let package = registry.package(&id, version)?;
        warning!(m, RULE, path, package.is_some(), "IG_DEPENDENCY_PACKAGE_UNKNOWN", &vid);
        if let (Some(package), Some(first)) = (&package, versions.first()) {
            let own = &package.fhir_version;
            let matching = versions.iter().take_while(|v| !version::matches(own, v));
            for v in matching.map(|v| version::fix_special(v)) {
                version::read(v, false).map_err(|e| Failure::Exception(format!("Invalid candidate: {v} ({e})")))?;
            }
            let list = versions.join(",");
            let is_r5_in_r6 = own.starts_with("5.") && first.starts_with("6.");
            if !versions.iter().any(|v| version::matches(own, v)) {
                if ["hl7.fhir.uv.extensions", "hl7.fhir.uv.tools", "hl7.terminology"].contains(&id.as_str()) {
                    let better = format!("{id}.{}", release_name(first).to_lowercase());
                    *ok &= rule!(m, RULE, path, false, "IG_DEPENDENCY_VERSION_ERROR", list, &vid, own, better);
                } else if !is_r5_in_r6 {
                    warning!(m, RULE, path, false, "IG_DEPENDENCY_VERSION_WARNING", list, &vid, own);
                }
            }
        }
        if self.settings.for_publication {
            let latest = registry.latest_release(&id).filter(|l| l != "current" && !version::matches(version, l));
            let date = package.as_ref().and_then(|p| p.date.as_deref()).and_then(day);
            if let (Some(latest), Some(date)) = (latest.filter(|_| version != "current"), date) {
                let is_recent = date >= months_ago(3);
                warning!(m, RULE, path, is_recent, "IG_DEPENDENCY_VERSION_WARNING_OLD", &vid, latest, date);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_809), (2026, 12, 22));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(day("20251211093000").as_deref(), Some("2025-12-11"));
        assert_eq!(day("x"), None);
    }

    #[test]
    fn recognises_packages() {
        assert!(matches(PACKAGE_ID, "hl7.fhir.us-core") && !matches(PACKAGE_ID, "hl7") && !matches(PACKAGE_ID, "a..b"));
        assert!(matches(PACKAGE_VERSION, "a.b#1.0.0-x") && matches(PACKAGE_VERSION, "a.b#current$x"));
        assert!(!matches(PACKAGE_VERSION, "a.b#") && !matches(PACKAGE_VERSION, "a.b#1.0+x"));
    }
}
