//! What this server does only because FHIRsmith, the JavaScript implementation it answers
//! like, does it: behaviour the FHIR specification does not ask for.
//!
//! A [`Parity`] profile holds two kinds of entry:
//!
//! - `expansion_order`: list expansions in the order FHIRsmith lists them. Expansion order
//!   carries no meaning in FHIR. Which order an edition then uses is that edition's own
//!   value, resolved when it is opened (`edition::order`).
//! - one [`Bug`] per FHIRsmith bug this server reproduces. Each site that reproduces one
//!   reads `parity.reproduces(Bug::X)` and takes the specification's branch otherwise.
//!   `UPSTREAM-PARITY-BUGS.md` has the reproducers.
//!
//! The profile is built once at start-up from the manifest and handed to the catalog
//! (`Catalog::with_parity`); requests read it from there (`View::parity`), editions from
//! their reader lease (`Edition::parity`).
//!
//! # Presets and precedence
//!
//! The manifest key `parity` names a preset:
//!
//! - `match-js`: every reproduced bug on, expansion order on.
//! - `spec`: no reproduced bug, expansion order off.
//!
//! Without the key the profile is [`Parity::default`]: every reproduced bug on, expansion
//! order off (the behaviour before the key existed). The expansion order is then decided,
//! each later step overriding the earlier: the preset (or that default), the manifest's
//! `fhirsmith_expansion_order`, the `FHIRSMITH_EXPANSION_ORDER` environment variable.

/// A FHIRsmith bug this server reproduces. Each variant names the bug's id in
/// `UPSTREAM-PARITY-BUGS.md` and says what FHIRsmith does (line numbers at FHIRsmith
/// `dd79eac1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bug {
    /// UPSTREAM-BUG-004: a `part-of` or `grouped-by` hierarchy is treated as subsumption by
    /// `subsumesTest` (tx/cs/cs-cs.js:961-1035), which `$compare` asks. FHIRsmith main
    /// (66b25c2e) refuses `$subsumes` on such a code system and relates nothing in it for
    /// `$closure` (`ancestorsOf`); this server does the same whatever the profile.
    IgnoresHierarchyMeaning,
    /// UPSTREAM-BUG-005: `$subsumes` refuses a code system whose content is not `complete`
    /// with the `$expand` message UNKNOWN_CODESYSTEM_EXP (tx/workers/subsumes.js passes
    /// `kinds=['complete']` to `findCodeSystem`).
    SubsumesNeedsComplete,
    /// UPSTREAM-BUG-014: a repeated single-valued parameter is not refused on R5
    /// (tx/workers/worker.js `findParameter`, tx/params.js).
    RepeatedParameterAccepted,
}

impl Bug {
    /// Every entry, in id order.
    pub const ALL: [Bug; 3] = [
        Bug::IgnoresHierarchyMeaning,
        Bug::SubsumesNeedsComplete,
        Bug::RepeatedParameterAccepted,
    ];
    /// The id in `UPSTREAM-PARITY-BUGS.md`.
    pub fn id(self) -> &'static str {
        match self {
            Bug::IgnoresHierarchyMeaning => "UPSTREAM-BUG-004",
            Bug::SubsumesNeedsComplete => "UPSTREAM-BUG-005",
            Bug::RepeatedParameterAccepted => "UPSTREAM-BUG-014",
        }
    }
    fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// What this server does because FHIRsmith does it (see the module documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parity {
    /// List expansions in FHIRsmith's order (each edition's `edition::order` says which).
    pub expansion_order: bool,
    /// The reproduced bugs, one bit per [`Bug`].
    bugs: u32,
}

impl Default for Parity {
    /// The profile without a `parity` manifest key: every reproduced bug, expansion order off.
    fn default() -> Self {
        Self {
            expansion_order: false,
            ..Self::MATCH_JS
        }
    }
}

impl Parity {
    /// Everything FHIRsmith does: every reproduced bug, expansion order on.
    pub const MATCH_JS: Parity = Parity {
        expansion_order: true,
        bugs: u32::MAX,
    };
    /// What the specification asks for: no reproduced bug, expansion order off.
    pub const SPEC: Parity = Parity {
        expansion_order: false,
        bugs: 0,
    };
    /// The preset a manifest names (`match-js`, `spec`).
    pub fn preset(name: &str) -> Result<Self, String> {
        match name {
            "match-js" => Ok(Self::MATCH_JS),
            "spec" => Ok(Self::SPEC),
            _ => Err(format!("parity must be match-js or spec, not {name}")),
        }
    }
    /// Whether this server reproduces `bug`.
    pub fn reproduces(self, bug: Bug) -> bool {
        self.bugs & bug.bit() != 0
    }
    /// This profile with `bug` reproduced or not.
    pub fn with(mut self, bug: Bug, on: bool) -> Self {
        if on {
            self.bugs |= bug.bit();
        } else {
            self.bugs &= !bug.bit();
        }
        self
    }
    /// This profile with the expansion order on or off.
    pub fn with_expansion_order(self, on: bool) -> Self {
        Self {
            expansion_order: on,
            ..self
        }
    }
    /// The profile from the manifest's `parity` preset (None: [`Parity::default`]), then its
    /// `fhirsmith_expansion_order`, then the `FHIRSMITH_EXPANSION_ORDER` value (`on`, `off`).
    pub fn resolve(
        preset: Option<&str>,
        expansion_order: Option<bool>,
        expansion_order_env: Option<&str>,
    ) -> Result<Self, String> {
        let mut parity = match preset {
            Some(name) => Self::preset(name)?,
            None => Self::default(),
        };
        if let Some(on) = expansion_order {
            parity.expansion_order = on;
        }
        match expansion_order_env {
            Some("on") => parity.expansion_order = true,
            Some("off") => parity.expansion_order = false,
            Some(other) => {
                return Err(format!(
                    "FHIRSMITH_EXPANSION_ORDER must be on or off, not {other}"
                ));
            }
            None => {}
        }
        Ok(parity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets() {
        for bug in Bug::ALL {
            assert!(Parity::MATCH_JS.reproduces(bug), "{}", bug.id());
            assert!(Parity::default().reproduces(bug), "{}", bug.id());
            assert!(!Parity::SPEC.reproduces(bug), "{}", bug.id());
        }
        const { assert!(Parity::MATCH_JS.expansion_order) };
        const { assert!(!Parity::SPEC.expansion_order) };
        assert!(!Parity::default().expansion_order);
        assert_eq!(Parity::preset("match-js"), Ok(Parity::MATCH_JS));
        assert_eq!(Parity::preset("spec"), Ok(Parity::SPEC));
        assert!(Parity::preset("js").is_err());
    }

    #[test]
    fn ids_are_distinct_and_in_order() {
        let ids: Vec<_> = Bug::ALL.iter().map(|b| b.id()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(ids, sorted);
    }

    #[test]
    fn one_bug_switches_alone() {
        let p = Parity::MATCH_JS.with(Bug::SubsumesNeedsComplete, false);
        assert!(!p.reproduces(Bug::SubsumesNeedsComplete));
        assert!(p.reproduces(Bug::IgnoresHierarchyMeaning));
        assert!(
            Parity::SPEC
                .with(Bug::SubsumesNeedsComplete, true)
                .reproduces(Bug::SubsumesNeedsComplete)
        );
    }

    #[test]
    fn precedence() {
        // nothing given: today's default
        assert_eq!(Parity::resolve(None, None, None), Ok(Parity::default()));
        // the manifest flag alone, as before the preset existed
        assert!(
            Parity::resolve(None, Some(true), None)
                .unwrap()
                .expansion_order
        );
        // the preset gives the order unless the flag or the environment says otherwise
        assert_eq!(
            Parity::resolve(Some("match-js"), None, None),
            Ok(Parity::MATCH_JS)
        );
        assert!(
            !Parity::resolve(Some("match-js"), Some(false), None)
                .unwrap()
                .expansion_order
        );
        assert!(
            !Parity::resolve(Some("match-js"), None, Some("off"))
                .unwrap()
                .expansion_order
        );
        let spec_ordered = Parity::resolve(Some("spec"), Some(false), Some("on")).unwrap();
        assert!(spec_ordered.expansion_order);
        assert!(!spec_ordered.reproduces(Bug::IgnoresHierarchyMeaning));
        // the environment beats the manifest flag
        assert!(
            !Parity::resolve(None, Some(true), Some("off"))
                .unwrap()
                .expansion_order
        );
        assert!(Parity::resolve(None, None, Some("yes")).is_err());
        assert!(Parity::resolve(Some("strict"), None, None).is_err());
    }
}
