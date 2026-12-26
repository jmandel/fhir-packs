//! Settings of the validator, with Java's defaults.

use crate::json::Node;
use crate::message::Severity;
use crate::terminology::model::Coding;
use crate::terminology::ValidationOptions;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// How to report advice, if at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advice {
    Ignore,
    Hint,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdRule {
    Optional,
    Required,
    Prohibited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matchetypes {
    Disallowed,
    Allowed,
    Required,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionnaireMode {
    Off,
    Check,
    Required,
}

#[derive(Debug, Clone)]
pub struct Settings {
    /// The least severe messages to make. A choice between slices is then explained without hints, too.
    pub level: Severity,
    /// Language of the validation, unless the content states its own.
    pub language: Option<String>,
    /// Language for displays if neither the validation nor the content has one. Java's command line
    /// uses `en` here, whatever the machine's locale.
    pub locale: String,
    /// How codes are checked.
    pub terminology: ValidationOptions,
    pub no_terminology_checks: bool,
    pub no_extensible_warnings: bool,
    pub unknown_systems_are_errors: bool,
    pub best_practice: Advice,
    pub html_in_markdown: Advice,
    pub assume_valid_rest_references: bool,
    /// Whether aggregation rules also apply outside bundles; by default before R5.
    pub enforce_aggregation_outside_bundles: Option<bool>,
    pub no_aggregation_checks: bool,
    pub for_publication: bool,
    pub allow_examples: bool,
    pub security_checks: bool,
    pub no_experimental_content: bool,
    pub crumb_trails: bool,
    pub hint_about_unsupported: bool,
    pub show_messages_from_references: bool,
    pub no_invariants: bool,
    pub want_invariant_in_message: bool,
    pub any_extensions_allowed: bool,
    /// URLs with these prefixes are accepted for extensions that are not known.
    pub extension_domains: Vec<String>,
    pub allow_comments: bool,
    pub resource_id: IdRule,
    pub matchetypes: Matchetypes,
    pub no_bidi_characters: bool,
    /// The content is an example in a guide.
    pub is_example: bool,
    /// UsageContexts that are known to apply.
    pub usage_contexts: Vec<Node>,
    pub jurisdiction: Option<Coding>,
    pub launch_contexts: BTreeMap<String, String>,
    /// Rules such as `Composition:0`, with the profile that applies to that entry of a bundle.
    pub bundle_rules: Vec<(String, String)>,
    pub questionnaire_mode: QuestionnaireMode,
    /// The most messages to give, and who set that limit.
    pub max_messages: Option<(usize, String)>,
    /// Stop after this time, and who set it. What was found by then is given.
    pub timeout: Option<(Duration, String)>,
    /// Compare the snapshot of a structure with one generated from its differential.
    pub check_snapshots: bool,
    /// Code systems larger than this are not checked in full.
    pub code_system_limit: usize,
    /// Types that HL7 has approved as additional resources. Without them the fetcher is asked, once and only if a
    /// structure defines a type that is not known. Java has them from a registry on the web.
    pub additional_resources: Option<BTreeSet<String>>,
    /// Certificates for checking signatures, by name.
    pub certificates: BTreeMap<String, Vec<u8>>,
    pub implicit_string_conversion: bool,
    pub types_ignore_case: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            level: Severity::Information,
            language: None,
            locale: "en-US".into(),
            terminology: ValidationOptions::default(),
            no_terminology_checks: false,
            no_extensible_warnings: false,
            unknown_systems_are_errors: false,
            best_practice: Advice::Warning,
            html_in_markdown: Advice::Warning,
            assume_valid_rest_references: false,
            enforce_aggregation_outside_bundles: None,
            no_aggregation_checks: false,
            for_publication: false,
            allow_examples: false,
            security_checks: false,
            no_experimental_content: false,
            crumb_trails: false,
            hint_about_unsupported: false,
            show_messages_from_references: false,
            no_invariants: false,
            want_invariant_in_message: false,
            any_extensions_allowed: false,
            extension_domains: Vec::new(),
            allow_comments: false,
            resource_id: IdRule::Optional,
            matchetypes: Matchetypes::Disallowed,
            no_bidi_characters: false,
            is_example: false,
            usage_contexts: Vec::new(),
            jurisdiction: None,
            launch_contexts: BTreeMap::new(),
            bundle_rules: Vec::new(),
            questionnaire_mode: QuestionnaireMode::Check,
            max_messages: None,
            timeout: None,
            check_snapshots: false,
            code_system_limit: 1000,
            additional_resources: None,
            certificates: BTreeMap::new(),
            implicit_string_conversion: false,
            types_ignore_case: false,
        }
    }
}
