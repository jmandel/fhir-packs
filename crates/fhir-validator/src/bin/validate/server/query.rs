//! The query of a request, as the two readers in Java's server understand it, and what the parameters of
//! `/validateResource` mean.
//!
//! Own texts: what the server says about requests, limits and itself.

use crate::settings;
use fhir_validator::fhirpath::text::ParseNumber;
use fhir_validator::terminology::model::Coding;
use fhir_validator::utf8;
use fhir_validator::validator::settings::{Advice, IdRule, QuestionnaireMode, Settings};
use std::time::Duration;

/// Undoes the escapes of a form. What is not UTF-8 becomes a replacement character.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: Option<&u8>| (*b? as char).to_digit(16);
        match (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'+', ..) => out.push(b' '),
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                i += 2;
            }
            (b, ..) => out.push(b),
        }
        i += 1;
    }
    utf8::decode(&out).into_owned()
}

/// The value of a parameter as most operations read it: the last one with this name that has a `=`.
pub fn value(query: Option<&str>, name: &str) -> Option<String> {
    let pairs = query?.split('&').filter_map(|p| p.split_once('='));
    pairs.filter(|(n, _)| decode(n) == name).last().map(|(_, v)| decode(v))
}

/// All parameters as `/validateResource` reads them. One without a `=` has no value.
fn pairs(query: Option<&str>) -> Vec<(String, Option<String>)> {
    let parts = query.unwrap_or_default().split(['&', ';']);
    let read = |p: &str| {
        let (name, value) = p.split_once('=').map_or((p, None), |(n, v)| (n, Some(decode(v))));
        (decode(name), value)
    };
    parts.map(read).filter(|(name, _)| !name.is_empty()).collect()
}

/// What a request for a validation says.
#[derive(Debug, Default)]
pub struct Parameters {
    pub settings: Settings,
    pub profiles: Vec<String>,
    /// These two are ours: guides from the library, and the version of FHIR.
    pub guides: Vec<String>,
    pub fhir: Option<String>,
}

fn is_true(value: &Option<String>) -> bool {
    value.as_ref().is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

fn number<T: std::str::FromStr>(value: Option<&str>) -> Result<T, String> {
    let text = value.ok_or("Cannot parse null string")?;
    text.parse_number().map_err(|_| format!("For input string: \"{text}\""))
}

/// The version of the core package for what a request says, such as `4.0`.
pub fn fhir_version(text: &str) -> Result<String, String> {
    let release = fhir_validator::version::maj_min(text).unwrap_or_default();
    let full = fhir_validator::library::full_version(&release).filter(|f| *f == text || release == text);
    full.map(str::to_string).ok_or_else(|| format!("Unable to process param fhirVersion={text}"))
}

/// Reads the parameters of `/validateResource`. The error is Java's text. `ours` allows the two parameters that Java
/// does not know. What the query leaves out is as in `settings`.
pub fn read(query: Option<&str>, ours: bool, settings: Settings) -> Result<Parameters, String> {
    let mut p = Parameters { settings, ..Parameters::default() };
    let s = &mut p.settings;
    let (mut rules, mut rule_profiles) = (Vec::new(), Vec::new());
    for (name, value) in pairs(query) {
        let text = value.clone().unwrap_or_default();
        // Java shows a value that is not there as `null`.
        let shown = value.as_deref().unwrap_or("null");
        let refused = || format!("Unable to process param {name}={shown}");
        let lower = text.to_lowercase();
        match name.as_str() {
            // Java understands only the form with a system, and takes others for none.
            "jurisdiction" => s.jurisdiction = text.split_once('#').map(|(system, code)| Coding::new(Some(system), None, Some(code))),
            "expansionParameters" | "htmlOutput" | "outputStyle" | "checkDisplay" | "showMessageIds" | "txRouting" => {}
            "questionnaire" => {
                s.questionnaire_mode = match lower.as_str() {
                    "check" => QuestionnaireMode::Check,
                    "require" | "required" => QuestionnaireMode::Required,
                    _ => QuestionnaireMode::Off,
                }
            }
            "level" => s.level = settings::level(&text),
            "bestPractice" => {
                s.best_practice = match text.as_str() {
                    "Ignore" => Advice::Ignore,
                    "Hint" => Advice::Hint,
                    "Warning" => Advice::Warning,
                    "Error" => Advice::Error,
                    t => return Err(format!("No enum constant org.hl7.fhir.services.validation.constants.BestPracticeWarningLevel.{t}")),
                }
            }
            "htmlInMarkdown" => {
                s.html_in_markdown = match lower.as_str() {
                    "n" | "none" | "ignore" | "i" => Advice::Ignore,
                    "e" | "error" | "errors" | "err" => Advice::Error,
                    // For others Java has no level, which works like this one.
                    _ => Advice::Warning,
                }
            }
            "assumeValidRestReferences" => s.assume_valid_rest_references = is_true(&value),
            "hintAboutNonMustSupport" => s.hint_about_unsupported = is_true(&value),
            "wantInvariantsInMessages" => s.want_invariant_in_message = is_true(&value),
            "noInvariants" => s.no_invariants = is_true(&value),
            "unknownCodeSystemsCauseErrors" => s.unknown_systems_are_errors = is_true(&value),
            "forPublication" => s.for_publication = is_true(&value),
            "noUnicodeBidiControlChars" => s.no_bidi_characters = is_true(&value),
            "verbose" => s.crumb_trails |= is_true(&value),
            "allowExampleUrls" => s.allow_examples = is_true(&value),
            "showReferenceMessages" => s.show_messages_from_references = is_true(&value),
            "securityChecks" => s.security_checks = is_true(&value),
            "noExperimentalContent" => s.no_experimental_content = is_true(&value),
            "implicitFhirpathStringConversions" => s.implicit_string_conversion = is_true(&value),
            "fhirpathTypesCaseInsensitive" => s.types_ignore_case = is_true(&value),
            // JAVA-BUG(double-quotes-without-effect): as on the command line, this has no effect.
            "allowDoubleQuotesInFhirpath" => {}
            "resourceIdRule" => {
                s.resource_id = match lower.as_str() {
                    "" | "optional" => IdRule::Optional,
                    "required" => IdRule::Required,
                    "prohibited" => IdRule::Prohibited,
                    _ => return Err(refused()),
                }
            }
            "maxValidationMessages" => {
                let most: i32 = number(value.as_deref())?;
                if most > 0 {
                    s.max_messages = Some((most as usize, "http-query".into()));
                }
            }
            "validationTimeout" => {
                let time: i64 = number(value.as_deref())?;
                s.timeout = u64::try_from(time).ok().filter(|t| *t > 0).map(|t| (Duration::from_millis(t), "http-query".into()));
            }
            "codeSystemValidationSizeLimit" => {
                let limit: i32 = number(value.as_deref())?;
                s.code_system_limit = limit.max(0) as usize;
            }
            "extension" if text == "any" => s.any_extensions_allowed = true,
            "extension" => s.extension_domains.push(shown.into()),
            "profile" => p.profiles.push(shown.into()),
            "bundleValidationRule" => rules.push(shown.to_string()),
            "bundleValidationProfile" => rule_profiles.push(shown.to_string()),
            // Not about how to validate: see `Api::asked_by`.
            "lock" if ours => {}
            "ig" if ours => p.guides.push(shown.into()),
            "fhirVersion" if ours => p.fhir = Some(fhir_version(shown)?),
            _ => return Err(refused()),
        }
    }
    s.bundle_rules = rules.into_iter().zip(rule_profiles).collect();
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_queries_in_both_ways() {
        assert_eq!(value(Some("a=1&a=%C3%A9+b&c"), "a").as_deref(), Some("é b"));
        assert_eq!(value(Some("a"), "a"), None);
        assert_eq!(value(Some("a=b=c"), "a").as_deref(), Some("b=c"));
        assert_eq!(pairs(Some("a=1;b&=x&&c=%FF")), [("a".into(), Some("1".into())), ("b".into(), None), ("c".into(), Some("\u{fffd}".into()))]);
        // Half of a surrogate pair is one character for Java, and three for Rust.
        assert_eq!(value(Some("a=%ED%A0%BD"), "a").as_deref(), Some("\u{fffd}"));
        assert!(pairs(None).is_empty());
    }

    #[test]
    fn the_jurisdiction_is_that_of_the_locale_unless_there_is_one() {
        let code = |q| read(q, false, Settings { jurisdiction: Some(Coding::new(Some("s"), None, Some("US"))), ..Settings::default() }).unwrap().settings.jurisdiction.and_then(|j| j.code);
        assert_eq!((code(None), code(Some("jurisdiction=s%23DE")), code(Some("jurisdiction=DE"))), (Some("US".into()), Some("DE".into()), None));
    }

    /// Every parameter that the description names is read, and its default is what leaving it out means.
    #[test]
    fn reads_what_the_description_names() {
        use fhir_validator::json;
        let all = json::parse(super::super::docs::openapi()).unwrap();
        let post = all.get("paths").and_then(|p| p.get("/validateResource")).and_then(|p| p.get("post")).unwrap();
        let settings = |q: Option<&str>| format!("{:?}", read(q, true, Settings::default()).unwrap());
        let mut count = 0;
        for p in post.list("parameters") {
            let name = p.str_at("name").unwrap();
            let schema = p.get("schema").unwrap();
            let kind = schema.str_at("type").unwrap();
            let first = schema.list("enum").first().and_then(|v| v.as_str()).unwrap_or(match (name, kind) {
                ("fhirVersion", _) => "4.0",
                (_, "integer") => "7",
                (_, "boolean") => "true",
                _ => "x",
            });
            settings(Some(&format!("{name}={first}")));
            if let Some(default) = schema.get("default").and_then(|d| d.primitive_text()) {
                assert_eq!(settings(Some(&format!("{name}={default}"))), settings(None), "{name}");
            }
            count += 1;
        }
        assert!(count > 30);
    }

    #[test]
    fn refuses_with_java_s_words() {
        let error = |q| read(Some(q), false, Settings::default()).err().unwrap_or_default();
        assert_eq!(error("nope=a%20b"), "Unable to process param nope=a b");
        assert_eq!(error("resourceIdRule=x"), "Unable to process param resourceIdRule=x");
        assert_eq!((error("maxValidationMessages=%D9%A5"), error("validationTimeout=%EF%BC%95")), Default::default());
        assert_eq!(error("maxValidationMessages=99999999999"), "For input string: \"99999999999\"");
        assert!(error("bestPractice=warning").ends_with("BestPracticeWarningLevel.warning"));
        assert_eq!(error("ig=x"), "Unable to process param ig=x");
        let p = read(Some("ig=x&fhirVersion=5.0&level&jurisdiction=US&bundleValidationRule=a&bundleValidationProfile=b&bundleValidationRule=c"), true, Settings { jurisdiction: Some(Coding::default()), ..Settings::default() }).unwrap();
        assert_eq!((p.guides, p.fhir.as_deref(), p.settings.jurisdiction.is_none()), (vec!["x".to_string()], Some("5.0.0"), true));
        assert_eq!(p.settings.bundle_rules, [("a".to_string(), "b".to_string())]);
    }
}
