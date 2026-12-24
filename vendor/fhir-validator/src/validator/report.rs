//! Recording messages, with the rules of Java's `BaseValidator`.
//!
//! The macros [`rule!`], [`warning!`] and [`hint!`] take a condition that should hold, report a
//! message if it does not, and evaluate to the condition:
//!
//! ```ignore
//! ok &= rule!(m, "invalid", (&element, path), length <= 64, "Resource_RES_ID_Malformed_Length", length);
//! ```
//!
//! The place and the arguments are only evaluated if there is something to report.

use super::advisor::Advisor;
use super::messages::List;
use super::node::El;
use super::path::Path;
use crate::i18n::{self, Arg};
use crate::message::{Severity, ValidationMessage};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// Where a message applies: a position in the source and a FHIRPath.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub line: i32,
    pub col: i32,
    pub path: String,
}

impl Place {
    pub fn new(line: i32, col: i32, path: impl Into<String>) -> Place {
        Place { line, col, path: path.into() }
    }
}

impl From<&Place> for Place {
    fn from(p: &Place) -> Place {
        p.clone()
    }
}

impl From<&Path> for Place {
    fn from(p: &Path) -> Place {
        Place::new(p.el.line, p.el.col, &*p.literal())
    }
}

impl From<&Rc<Path>> for Place {
    fn from(p: &Rc<Path>) -> Place {
        Place::from(&**p)
    }
}

/// The position of an element, with a path.
impl<S: AsRef<str>> From<(&El, S)> for Place {
    fn from((el, path): (&El, S)) -> Place {
        Place::new(el.line, el.col, path.as_ref())
    }
}

/// A path with no position in the source.
impl From<&str> for Place {
    fn from(path: &str) -> Place {
        Place::new(-1, -1, path)
    }
}

/// What all message lists of a validator have in common.
pub struct Shared {
    /// Profile being applied, recorded on each message.
    pub profile: RefCell<Option<String>>,
    pub advisor: Rc<dyn Advisor>,
    /// The least severe messages to make.
    pub level: Severity,
    /// Set in what Java checks with a validator of its own, such as that for ValueSets. Those do not know
    /// the profile, and their messages do not have it.
    pub apart: Cell<bool>,
}

/// Puts back whether messages have the profile.
pub struct Apart(Rc<Shared>, bool);

impl Drop for Apart {
    fn drop(&mut self) {
        self.0.apart.set(self.1);
    }
}

/// Warnings that Java gives without their id, because of the overloaded method that it calls:
/// `BaseValidator.warning` with a `NodeStack` passes nothing on as the id.
static WITHOUT_ID: &[&str] = &[
    "BUNDLE_SIGNATURE_CANON_DIFF",
    "BUNDLE_SIGNATURE_DIGSIG_NO_CERT",
    "BUNDLE_SIGNATURE_DIGSIG_NO_SIG_TIME",
    "BUNDLE_SIGNATURE_HEADER_CERT_NOT_FOUND",
    "BUNDLE_SIGNATURE_HEADER_CERT_NOT_FOUND_ERROR",
    "BUNDLE_SIGNATURE_HEADER_NO_KID_OR_CERT",
    "BUNDLE_SIGNATURE_HEADER_NO_SIG_TIME",
    "BUNDLE_SIGNATURE_HEADER_SIG_TIME_WRONG_FORMAT",
    "BUNDLE_SIGNATURE_NOT_CHECKED_DATA_B64",
    "BUNDLE_SIGNATURE_PAYLOAD_PRESENT",
    "CODESYSTEM_CS_CLASSIFIED_WITH_VERSION_NEEDED",
    "CODESYSTEM_CS_COUNT_FRAGMENT_WRONG",
    "CONCEPTMAP_GROUP_TARGET_DUPLICATION",
    "CONCEPTMAP_GROUP_TARGET_DUPLICATION_DIFFERENT",
    "CONCEPTMAP_QUALITY_EQUIVALENT_SOURCES",
    "CONCEPTMAP_QUALITY_EQUIVALENT_TARGETS",
    "CONCEPTMAP_QUALITY_NOMAP_REVERSE",
    "CONCEPTMAP_QUALITY_REVERSE_INCONSISTENT",
    "CONCEPTMAP_QUALITY_SAME_SYSTEM_UNDIRECTED",
    "CONCEPTMAP_QUALITY_SOURCE_SUBSUMPTION",
    "CONCEPTMAP_QUALITY_TARGET_SUBSUMPTION",
    "CONCEPTMAP_VS_CONCEPT_CODE_UNKNOWN_SYSTEM",
    "CONCEPTMAP_VS_CONCEPT_CODE_UNKNOWN_SYSTEM_VERSION",
    "ED_INVARIANT_IMPOSE_NOT_FOUND",
    "ED_INVARIANT_NO_KEY",
    "OPDEF_PROFILE_NOT_IN_PARAM",
    "OPDEF_PROFILE_NOT_IN_PROFILE",
    "PARAMETERS_STD_NO_VALUE",
    "QUESTIONNAIRE_QR_AUTHOR_END",
    "QUESTIONNAIRE_QR_AUTHOR_START",
    "QUESTIONNAIRE_QR_ITEM_DECIMAL_INVALID_UNIT_VS",
    "QUESTIONNAIRE_QR_ITEM_STRING_ILLEGAL_CHARS",
    "QUESTIONNAIRE_QR_ITEM_VS_BAD",
    "QUESTIONNAIRE_Q_DERIVATION_TYPE_UNKNOWN",
    "QUESTIONNAIRE_Q_ITEM_DERIVED_NI_ANSWER_VS",
    "QUESTIONNAIRE_Q_NO_DERIVATION_TYPE",
    "QUESTIONNAIRE_Q_NO_DERIVATION_TYPE_VALUE",
    "QUESTIONNAIRE_Q_UNKNOWN_DERIVATION",
    "Questionnaire_Q_EnableWhen_After",
    "SD_PATH_SLICING_DEPRECATED_R5",
    "TYPE_SPECIFIC_CHECKS_DT_ATT_FETCH_ERROR",
    "VALIDATION_AI_FAILED",
    "VALIDATION_AI_FAILED_LOG",
    "VALIDATION_VAL_NAMED_EXTENSIONS_NO_CONTEXT",
    "VALUESET_BAD_FILTER_VALUE_CODED_LEGACY",
    "VALUESET_COMPOSE_PARAMETER_AFFECTS_MEMBERSHIP",
    "VALUESET_EXPANSION_CONTAINS_VERSION_DIFFERENT",
    "VALUESET_EXPANSION_NOT_CHECKED",
    "VALUESET_EXPANSION_PARAMETER_COUNT_WRONG",
    "VALUESET_EXPANSION_PARAMETER_NOT_FOUND",
    "VALUESET_EXPANSION_PARAMETER_SYSTEM_NEEDED",
    "VALUESET_EXPANSION_PARAMS_DIFFERENT",
    "VALUESET_EXPANSION_USED_NOT_USED",
    "VALUESET_EXPANSION_USED_VERSION_DIFFERENT",
    "VALUESET_EXPANSION_USED_VERSION_MISSING",
    "VALUESET_IMPORT_UNION_INTERSECTION",
    "VALUESET_INCLUDE_CSVER_CONTENT",
    "VALUESET_INCLUDE_CS_CONTENT",
    "VALUESET_NO_SYSTEM_WARNING",
    "VALUESET_PARAMETER_NOT_USED",
    "VALUESET_PARAMETER_NO_DOCO",
    "VALUESET_PARAMETER_UNRECOGNISED_BINDING_PARAMETER",
    "VALUESET_REFERENCE_INVALID_TYPE_NO_VERSION_0",
    "VALUESET_SHAREABLE_EXTRA_MISSING",
    "VALUESET_SHAREABLE_EXTRA_MISSING_HL7",
    "VALUESET_SHAREABLE_MISSING",
    "VALUESET_TXVER_BATCH_NOT_SUPPORTED",
    "VALUESET_TXVER_BATCH_NO_SERVER",
    "VALUESET_TXVER_BATCH_NO_SERVICE",
    "VALUESET_UNKNOWN_FILTER_PROPERTY",
    "VIEWDEFINITION_NAME_INVALID",
    "VIEWDEFINITION_PATH_WARNING",
    "VIEWDEFINITION_SHOULD_HAVE_NAME",
];

/// Messages from one line of checking. Slicing tries each candidate with its own list, so that
/// only the messages that matter are kept.
#[derive(Clone)]
pub struct Messages {
    pub list: List,
    shared: Rc<Shared>,
    /// How many there may be before the validation ends.
    pub most: usize,
}

/// Details of a terminology answer that go into messages about it. Such messages are added even if
/// they repeat another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Validator,
    Terminology,
}

impl Messages {
    pub fn new(shared: Rc<Shared>) -> Messages {
        Messages { list: List::default(), shared, most: usize::MAX }
    }

    /// Fails if there are too many messages: with a limit, Java throws an exception when one more is added.
    pub fn go_on(&self) -> super::Result<()> {
        if self.list.len() > self.most { Err(super::Failure::Fatal("Too many messages".into())) } else { Ok(()) }
    }

    /// An empty list of the same validator.
    pub fn fork(&self) -> Messages {
        Messages::new(self.shared.clone())
    }

    /// Until the result is dropped, messages come from another validator than the one for all content, or from
    /// that one again.
    pub fn apart(&self, apart: bool) -> Apart {
        Apart(self.shared.clone(), self.shared.apart.replace(apart))
    }

    pub fn has_errors(&self) -> bool {
        self.list.has_errors()
    }

    pub fn is_suppressed(&self, path: &str, id: &str, args: &[Arg]) -> bool {
        self.shared.advisor.is_suppressed(path, id, args)
    }

    /// Adds a message even if it repeats another, as Java does for terminology results.
    pub fn push(&mut self, mut message: ValidationMessage) {
        if message.context.is_none() && !self.shared.apart.get() {
            message.context = self.shared.profile.borrow().clone();
        }
        self.list.push(message);
    }

    /// Whether a message with the same content, position and severity is present.
    pub fn has(&self, message: &ValidationMessage) -> bool {
        let is_same = |m: &ValidationMessage| {
            (m.line, m.col, m.severity, m.code) == (message.line, message.col, message.severity, message.code)
                && m.server == message.server
                && m.message_id == message.message_id
                && m.text == message.text
                && m.terminology == message.terminology
                && m.stripped_location() == message.stripped_location()
        };
        self.list.find(message, is_same).is_some()
    }

    /// Adds a message unless an identical one is present.
    pub fn add(&mut self, message: ValidationMessage) {
        if !self.has(&message) {
            self.push(message);
        }
    }

    /// Whether there is one with the same text and path.
    pub fn knows(&self, message: &ValidationMessage) -> bool {
        self.list.find(message, |m| m.same_as(message)).is_some()
    }

    /// Adds messages that are not present, by text and path.
    pub fn add_new(&mut self, messages: Vec<ValidationMessage>) {
        for m in messages {
            if !self.knows(&m) {
                self.list.push(m);
            }
        }
    }

    pub fn report(&mut self, severity: Severity, code: &'static str, at: Place, id: &str, args: &[Arg]) {
        if !self.is_suppressed(&at.path, id, args) {
            let known = severity != Severity::Warning || WITHOUT_ID.binary_search(&id).is_err();
            self.record(severity, code, at, Some(id).filter(|_| known), i18n::format(id, args));
        }
    }

    /// Reports a message whose wording depends on a count, which becomes its first argument.
    pub fn report_plural(
        &mut self,
        severity: Severity,
        code: &'static str,
        at: Place,
        count: usize,
        id: &str,
        args: &[Arg],
    ) {
        if !self.is_suppressed(&at.path, id, args) {
            self.record(severity, code, at, Some(id), i18n::format_plural(count, id, args));
        }
    }

    /// Whether to make messages of this severity. Those that explain why a slice does not match are hints too.
    pub fn wants(&self, severity: Severity) -> bool {
        severity <= self.shared.level
    }

    /// Reports text that is already in its final form.
    pub fn record(&mut self, severity: Severity, code: &'static str, at: Place, id: Option<&str>, text: String) {
        if !self.wants(severity) {
            return;
        }
        let mut m = ValidationMessage::new(severity, code, (at.line, at.col), Some(at.path), text);
        m.message_id = id.map(str::to_string);
        self.add(m);
    }

    /// Reports what a terminology answer means here.
    pub fn report_terminology(
        &mut self,
        severity: Severity,
        code: &'static str,
        at: Place,
        id: &str,
        args: &[Arg],
    ) -> Option<ValidationMessage> {
        if !self.wants(severity) || self.is_suppressed(&at.path, id, args) {
            return None;
        }
        let text = i18n::format(id, args);
        let mut m = ValidationMessage::new(severity, code, (at.line, at.col), Some(at.path), text);
        // For hints Java takes whatever names the message for its id, even the text itself.
        m.message_id = (m.text != id || severity == Severity::Information).then(|| id.to_string());
        m.terminology = true;
        // Java checks hints for repetition, but not warnings and errors.
        match severity {
            Severity::Information => self.add(m.clone()),
            _ => self.push(m.clone()),
        }
        Some(m)
    }

    /// Notes for the user of the validator about what it did. Java does not notice if one repeats
    /// another.
    pub fn signpost(&mut self, at: Place, id: &str, args: &[Arg]) {
        let _here = self.apart(false);
        self.signpost_from_here(at, id, args);
    }

    /// Such a note of a validator of its own has no profile, as its other messages.
    pub fn signpost_from_here(&mut self, at: Place, id: &str, args: &[Arg]) {
        let place = (at.line, at.col);
        let text = i18n::format(id, args);
        let mut m = ValidationMessage::new(Severity::Information, "informational", place, Some(at.path), text);
        m.message_id = Some(id.to_string());
        m.signpost = true;
        self.push(m);
    }

    /// Drops messages that were withdrawn after being reported.
    pub fn withdraw(&mut self, withdrawn: &[ValidationMessage]) {
        let withdrawn: HashSet<(&str, &str)> = withdrawn.iter().filter_map(|w| Some((w.text.as_str(), w.location.as_deref()?))).collect();
        self.list.change().retain(|m| m.location.as_deref().is_none_or(|l| !withdrawn.contains(&(m.text.as_str(), l))));
    }

    /// Adds the messages of a profile. One that repeats the text and path of another replaces it if
    /// it is more severe, and is dropped otherwise.
    pub fn merge(&mut self, messages: List) {
        for m in messages {
            match self.list.find(&m, |x| x.text == m.text && x.stripped_location() == m.stripped_location()) {
                Some(i) if m.severity < self.list[i].severity => self.list.update(i, |old| *old = m),
                Some(_) => {}
                None => self.list.push(m),
            }
        }
    }

    pub fn set_profile(&self, profile: String) {
        *self.shared.profile.borrow_mut() = Some(profile);
    }
}

#[macro_export]
macro_rules! check_as {
    ($severity:expr, $m:expr, $code:expr, $at:expr, $holds:expr, $id:expr $(, $arg:expr)* $(,)?) => {{
        let holds: bool = $holds;
        if !holds {
            $m.report($severity, $code, $crate::validator::report::Place::from($at), $id,
                &[$($crate::i18n::Arg::from($arg)),*]);
        }
        holds
    }};
}

/// Reports an error if the condition does not hold.
#[macro_export]
macro_rules! rule {
    ($($t:tt)*) => { $crate::check_as!($crate::message::Severity::Error, $($t)*) };
}

/// Reports a warning if the condition does not hold.
#[macro_export]
macro_rules! warning {
    ($($t:tt)*) => { $crate::check_as!($crate::message::Severity::Warning, $($t)*) };
}

/// Reports information if the condition does not hold.
#[macro_export]
macro_rules! hint {
    ($($t:tt)*) => { $crate::check_as!($crate::message::Severity::Information, $($t)*) };
}

/// As [`check_as!`], for a message with singular and plural forms: the count comes before the id.
#[macro_export]
macro_rules! check_plural {
    ($severity:expr, $m:expr, $code:expr, $at:expr, $holds:expr, $count:expr, $id:expr $(, $arg:expr)* $(,)?) => {{
        let holds: bool = $holds;
        if !holds {
            $m.report_plural($severity, $code, $crate::validator::report::Place::from($at), $count, $id,
                &[$($crate::i18n::Arg::from($arg)),*]);
        }
        holds
    }};
}

#[macro_export]
macro_rules! rule_plural {
    ($($t:tt)*) => { $crate::check_plural!($crate::message::Severity::Error, $($t)*) };
}

#[macro_export]
macro_rules! warning_plural {
    ($($t:tt)*) => { $crate::check_plural!($crate::message::Severity::Warning, $($t)*) };
}

#[macro_export]
macro_rules! hint_plural {
    ($($t:tt)*) => { $crate::check_plural!($crate::message::Severity::Information, $($t)*) };
}

/// Reports what a terminology answer means: `tx!(severity, m, code, at, id, args...)`.
#[macro_export]
macro_rules! tx {
    ($severity:ident, $m:expr, $code:expr, $at:expr, $id:expr $(, $arg:expr)* $(,)?) => {
        $m.report_terminology($crate::message::Severity::$severity, $code,
            $crate::validator::report::Place::from($at), $id, &[$($crate::i18n::Arg::from($arg)),*])
    };
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::validator::advisor::Standard;

    pub fn messages() -> Messages {
        messages_from(Severity::Information)
    }

    fn messages_from(level: Severity) -> Messages {
        let profile = RefCell::new(Some("p|1".into()));
        Messages::new(Rc::new(Shared { profile, advisor: Rc::new(Standard::default()), level, apart: Cell::default() }))
    }

    #[test]
    fn leaves_out_what_is_below_the_level() {
        let mut m = messages_from(Severity::Warning);
        hint!(m, "invalid", "Patient", false, "_DT_Fixed_Wrong", "a", "b", "c");
        assert!(!warning!(m, "invalid", "Patient", false, "_DT_Fixed_Wrong", "a", "b", "c"));
        assert_eq!(m.list.len(), 1);
    }

    #[test]
    fn drops_identical_messages_and_withdraws_by_text_and_path() {
        let at = Place::new(1, 2, "Patient");
        let mut m = messages();
        assert!(!rule!(m, "invalid", &at, false, "_DT_Fixed_Wrong", "a", "b", "c"));
        rule!(m, "invalid", &at, false, "_DT_Fixed_Wrong", "a", "b", "c");
        warning!(m, "invalid", &at, false, "_DT_Fixed_Wrong", "a", "b", "c");
        rule!(m, "invalid", "Patient.id", false, "_DT_Fixed_Wrong", "a", "b", "c");
        assert!(rule!(m, "invalid", &at, true, "_DT_Fixed_Wrong", "a", "b", "c"));
        assert_eq!(m.list.len(), 3);
        assert_eq!(m.list[0].context.as_deref(), Some("p|1"));
        let first = m.list[0].clone();
        m.withdraw(&[first]);
        assert_eq!(m.list.len(), 1);
    }

    #[test]
    fn merging_keeps_the_most_severe() {
        let at = Place::new(1, 2, "Patient");
        let (mut m, mut other) = (messages(), messages());
        warning!(m, "invalid", &at, false, "_DT_Fixed_Wrong", "a", "b", "c");
        rule!(other, "invalid", &at, false, "_DT_Fixed_Wrong", "a", "b", "c");
        hint!(other, "invalid", &at, false, "_DT_Fixed_Wrong", "a", "b", "c");
        m.merge(other.list);
        assert_eq!(m.list.len(), 1);
        assert_eq!(m.list[0].severity, Severity::Error);
    }

    /// Merging as it is described, without an index.
    fn merge_plainly(list: &mut Vec<ValidationMessage>, new: Vec<ValidationMessage>) {
        for m in new {
            match list.iter().position(|x| x.text == m.text && x.stripped_location() == m.stripped_location()) {
                Some(i) if m.severity < list[i].severity => list[i] = m,
                Some(_) => {}
                None => list.push(m),
            }
        }
    }

    fn shown(list: &[ValidationMessage]) -> Vec<String> {
        list.iter().map(|m| format!("{:?} {}:{} {:?} {}", m.severity, m.line, m.col, m.location, m.text)).collect()
    }

    fn message(severity: Severity, line: i32, path: &str, text: &str) -> ValidationMessage {
        ValidationMessage::new(severity, "invalid", (line, 1), Some(path.into()), text.into())
    }

    /// The lists of `each` entry are merged one after the other. `before` is what was there.
    fn merged(before: usize, entries: &[Vec<ValidationMessage>]) -> Vec<String> {
        let mut m = messages();
        m.list.extend((0..before).map(|i| message(Severity::Error, 1, "Bundle", &format!("before {i}"))));
        let mut plain = m.list.to_vec();
        for e in entries {
            m.merge(e.clone().into());
            merge_plainly(&mut plain, e.clone());
        }
        assert_eq!(shown(&m.list), shown(&plain));
        shown(&m.list[before..])
    }

    #[test]
    fn merging_entry_after_entry() {
        use Severity::{Error, Information, Warning};
        // With few messages, and with so many that there is an index.
        for before in [0, 100] {
            let at = |i: usize| format!("Bundle.entry[{i}].resource/*Patient/{i}*/.id");
            // The same text in two entries is at two places.
            let same = [vec![message(Error, 2, &at(0), "x")], vec![message(Error, 9, &at(1), "x")]];
            assert_eq!(merged(before, &same).len(), 2);
            // At the same place it is given once, where and as it was given first.
            let again = [vec![message(Error, 2, &at(0), "x"), message(Error, 3, &at(0), "y")], vec![message(Error, 9, &at(0), "x")]];
            assert_eq!(merged(before, &again), shown(&again[0]));
            // The comments in a path make no difference to that.
            let bare = [vec![message(Error, 2, &at(0), "x")], vec![message(Error, 2, "Bundle.entry[0].resource.id", "x")]];
            assert_eq!(merged(before, &bare), shown(&bare[0]));
            // The most severe one stays, at the place of the first and with its own position, after others or not.
            let levels = [
                vec![message(Warning, 2, &at(0), "x"), message(Error, 3, &at(0), "y")],
                vec![message(Information, 4, &at(0), "x")],
                vec![message(Error, 5, "Bundle.entry[0].resource.id", "x"), message(Warning, 6, &at(0), "x")],
            ];
            let expected = [message(Error, 5, "Bundle.entry[0].resource.id", "x"), message(Error, 3, &at(0), "y")];
            assert_eq!(merged(before, &levels), shown(&expected));
        }
    }

    #[test]
    fn merging_does_what_it_does_without_an_index() {
        let paths = ["Bundle", "Bundle.a", "Bundle/*Bundle/1*/.a", "Bundle/*Bundle/2*/.a", "Bundle.b"];
        let severities = [Severity::Error, Severity::Warning, Severity::Information];
        let mut next = 1u64;
        let mut pick = |n: usize| {
            next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (next >> 33) as usize % n
        };
        let mut entries = Vec::new();
        for i in 0..150 {
            let one = |_| message(severities[pick(3)], i, paths[pick(5)], &format!("text {}", pick(12 + i as usize)));
            entries.push((0..i % 7).map(one).collect());
        }
        assert!(merged(0, &entries).len() > 100);
    }

    #[test]
    fn what_was_withdrawn_or_suppressed_can_be_given_again() {
        struct Quiet;
        impl Advisor for Quiet {
            fn is_suppressed(&self, path: &str, _: &str, _: &[Arg]) -> bool {
                path == "Patient.quiet"
            }
        }
        for before in [0, 100] {
            let shared = Shared { profile: RefCell::default(), advisor: Rc::new(Quiet), level: Severity::Information, apart: Cell::default() };
            let mut m = Messages::new(Rc::new(shared));
            m.list.extend((0..before).map(|i| message(Severity::Error, 1, "Bundle", &format!("before {i}"))));
            // One that is suppressed leaves nothing behind that would keep others out.
            rule!(m, "invalid", "Patient.quiet", false, "_DT_Fixed_Wrong", "a", "b", "c");
            assert_eq!(m.list.len(), before);
            rule!(m, "invalid", "Patient.id", false, "_DT_Fixed_Wrong", "a", "b", "c");
            let given = m.list[before].clone();
            let quiet = ValidationMessage { location: Some("Patient.quiet".into()), ..given.clone() };
            m.merge(vec![quiet.clone(), given.clone()].into());
            assert_eq!(shown(&m.list[before..]), shown(&[given.clone(), quiet.clone()]));
            // One that was withdrawn is not known any more.
            m.withdraw(std::slice::from_ref(&given));
            assert!(!m.knows(&given) && m.knows(&quiet));
            m.merge(vec![given.clone()].into());
            assert_eq!(shown(&m.list[before..]), shown(&[quiet, given]));
        }
    }

    #[test]
    fn ids_of_messages_follow_java() {
        let mut m = messages();
        let at = || Place::from("Patient");
        m.report(Severity::Warning, "invalid", at(), "VALUESET_NO_SYSTEM_WARNING", &[]);
        m.report(Severity::Error, "invalid", at(), "VALUESET_NO_SYSTEM_WARNING", &[]);
        let ids: Vec<_> = m.list.iter().map(|m| m.message_id.as_deref()).collect();
        assert_eq!(ids, [None, Some("VALUESET_NO_SYSTEM_WARNING")]);
        // Text that is final names itself if it is a hint about a terminology answer, and otherwise nothing.
        let id = |m: &mut Messages, s| m.report_terminology(s, "invalid", at(), "Some text", &[]).unwrap().message_id;
        assert_eq!(id(&mut m, Severity::Information).as_deref(), Some("Some text"));
        assert_eq!(id(&mut m, Severity::Warning), None);
        // Another validator does not know the profile.
        let apart = m.apart(true);
        m.report(Severity::Error, "invalid", Place::from("Patient.id"), "VALUESET_NO_SYSTEM_WARNING", &[]);
        drop(apart);
        m.report(Severity::Error, "invalid", Place::from("Patient.name"), "VALUESET_NO_SYSTEM_WARNING", &[]);
        let contexts: Vec<_> = m.list.iter().rev().take(2).map(|m| m.context.is_some()).collect();
        assert_eq!(contexts, [true, false]);
        assert!(WITHOUT_ID.is_sorted());
    }
}
