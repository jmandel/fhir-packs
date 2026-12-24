//! The version rules of a request (`system-version`, `force-system-version`,
//! `check-system-version` and their `-valueset-version` forms) beyond the one value per rule
//! and url `View::named_hint` reads: two different versions given by one kind of rule, and the
//! check that chooses a version.
//!
//! FHIRsmith keeps every rule in one list (tx/params.js `seeVersionRule`) and decides a
//! version for a url from it (tx/workers/worker.js `determineVersionBase`): the first override
//! (`force-system-version`, `force-valueset-version`), else, when no version is stated, the
//! first default (`system-version`, `default-valueset-version`). Another override, or default,
//! with a different version is the client's error (400). `check-system-version` never chooses
//! the version: the version is decided as if it were not there, then checked
//! (`checkVersion`). `check-valueset-version` still names the version when nothing else does.
use super::*;

/// Two different versions for one url from rules of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VersionConflict {
    /// An override (`force-`), else a default.
    pub(crate) overrides: bool,
    pub(crate) url: String,
    /// The first version given, and the first one after it that differs.
    pub(crate) first: String,
    pub(crate) other: String,
}

/// The conflicts among a request's version rules, as (parameter name, `url|version`) in the
/// order they were given.
pub(super) fn conflicts<'a>(
    rules: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<VersionConflict> {
    let mut first: HashMap<(bool, &str), &str> = HashMap::new();
    let mut out: Vec<VersionConflict> = vec![];
    for (name, canonical) in rules {
        let overrides = match name {
            "force-system-version" | "force-valueset-version" => true,
            "system-version" | "default-valueset-version" => false,
            _ => continue,
        };
        let Some((url, version)) = canonical.split_once('|') else {
            continue;
        };
        let seen = *first.entry((overrides, url)).or_insert(version);
        if seen != version && !out.iter().any(|c| c.overrides == overrides && c.url == url) {
            out.push(VersionConflict {
                overrides,
                url: url.to_owned(),
                first: seen.to_owned(),
                other: version.to_owned(),
            });
        }
    }
    out
}

impl View {
    /// The refusal of the version rules for `url` when they conflict, as FHIRsmith decides a
    /// version for it (worker.js `determineVersionBase`): overrides that differ always,
    /// defaults that differ when the version is not `stated` and no override decides it.
    pub(crate) fn version_rule_conflict(
        &self,
        url: &str,
        stated: Option<&str>,
    ) -> Result<(), TxError> {
        let defaults = stated.is_none_or(str::is_empty)
            && self.named_hint("force-system-version", url).is_none();
        self.conflict(url, defaults)
    }
    /// `version_rule_conflict` for overrides alone: they are refused whatever is stated.
    pub(crate) fn override_conflict(&self, url: &str) -> Result<(), TxError> {
        self.conflict(url, false)
    }
    fn conflict(&self, url: &str, defaults: bool) -> Result<(), TxError> {
        if self.version_rules.len() < 2 {
            return Ok(());
        }
        let found = conflicts(
            self.version_rules
                .iter()
                .map(|(name, canonical)| (name.as_str(), canonical.as_str())),
        );
        let of = |overrides: bool| {
            found
                .iter()
                .find(|c| c.overrides == overrides && c.url == url)
        };
        let Some(c) = of(true).or_else(|| defaults.then(|| of(false)).flatten()) else {
            return Ok(());
        };
        let (id, text) = if c.overrides {
            (
                "SYSTEM_VERSION_MULTIPLE_OVERRIDE",
                "Multiple version overrides",
            )
        } else {
            (
                "SYSTEM_VERSION_MULTIPLE_DEFAULT",
                "Multiple default versions",
            )
        };
        Err(TxError::new(
            400,
            "exception",
            format!(
                "{text} found for system {}: '{}', '{}'",
                c.url, c.first, c.other
            ),
        )
        .with_terminology("version-error", id))
    }
    /// The version a `check-system-version` rule requires of `url`'s (worker.js
    /// `checkVersion`: the `-valueset-version` form checks nothing).
    pub(crate) fn system_check(&self, url: &str) -> Option<&str> {
        self.versions
            .get(&("check-system-version".to_owned(), url.to_owned()))
            .map(String::as_str)
    }
    /// This view without its check-system-version rules, for an operation that does not
    /// check the version it decides (lookup.js: findCodeSystem without `checkVer`).
    pub(crate) fn without_version_checks(&self) -> Self {
        let mut view = self.clone();
        view.versions
            .retain(|(name, _), _| name != "check-system-version");
        view
    }
    /// The version the request's `force-system-version`, else `system-version`, asks for
    /// `url` (tx/params.js `requestedSystemVersion`: the -valueset-version forms and a
    /// check are not read).
    pub(crate) fn requested_system_version(&self, url: &str) -> Option<&str> {
        ["force-system-version", "system-version"]
            .into_iter()
            .find_map(|name| self.versions.get(&(name.to_owned(), url.to_owned())))
            .map(String::as_str)
    }
    /// The version a `check-valueset-version` rule names for `url`: the one check that
    /// chooses a version when no other rule does (worker.js `determineVersionBase`).
    /// `check-system-version` only checks the version decided without it.
    pub(crate) fn choosing_check(&self, url: &str) -> Option<&str> {
        self.versions
            .get(&("check-valueset-version".to_owned(), url.to_owned()))
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_kind_of_rule_with_two_versions_conflicts() {
        let found = conflicts([
            ("system-version", "urn:a|1"),
            ("default-valueset-version", "urn:a|1"),
            ("force-system-version", "urn:b|1"),
            ("system-version", "urn:b|2"),
            ("check-system-version", "urn:a|3"),
            ("default-valueset-version", "urn:a|2"),
            ("system-version", "urn:a|4"),
        ]);
        assert_eq!(
            found,
            [VersionConflict {
                overrides: false,
                url: "urn:a".into(),
                first: "1".into(),
                other: "2".into(),
            }]
        );
        assert!(conflicts([("force-system-version", "urn:a|1")]).is_empty());
        assert!(
            conflicts([
                ("force-system-version", "urn:a|1"),
                ("force-system-version", "urn:a|1")
            ])
            .is_empty()
        );
    }
}
