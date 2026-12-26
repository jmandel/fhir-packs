//! Options that say how to validate: those of Java's `InstanceValidatorOptions` and what goes with them.
//!
//! Own texts: what the command line says besides Java's words.

use crate::arguments::Arguments;
use crate::console::{Thrown, ARGUMENT, ERROR};
use fhir_validator::json::{self, Node};
use fhir_validator::message::Severity;
use fhir_validator::validator::settings::{Advice, IdRule, QuestionnaireMode, Settings};
use fhir_validator::validator::text::is_absolute_url;
use std::time::Duration;

fn best_practice(name: &str) -> Result<Advice, Thrown> {
    Ok(match name.to_lowercase().as_str() {
        "ignore" | "i" => Advice::Ignore,
        "hint" | "h" => Advice::Hint,
        "warning" | "w" => Advice::Warning,
        "error" | "e" => Advice::Error,
        _ => return Err(Thrown::new(ERROR, format!("The best-practice level ''{name}'' is not valid"))),
    })
}

fn html_in_markdown(name: &str) -> Result<Advice, Thrown> {
    Ok(match name.to_lowercase().as_str() {
        "n" | "none" | "ignore" | "i" => Advice::Ignore,
        "w" | "warning" | "warnings" | "warn" => Advice::Warning,
        "e" | "error" | "errors" | "err" => Advice::Error,
        _ => return Err(Thrown::new(ARGUMENT, "Specified -html-in-markdown with an invalid code - must be ignore, warning, or error")),
    })
}

const USAGE_CODE: &str = "http://terminology.hl7.org/CodeSystem/usage-context-type#gender=Coding:http://hl7.org/fhir/administrative-gender#female";

/// A UsageContext from `system#code=value`.
pub fn usage(text: &str) -> Result<Node, String> {
    let split = |s: &str, by: char| s.split_once(by).filter(|(a, b)| !a.is_empty() && !b.is_empty()).map(|(a, b)| (a.to_string(), b.to_string()));
    let quote = |s: &str| super::quote(s);
    let coding = |s: &str, what: &str| {
        let (system, code) = split(s, '#').ok_or_else(|| format!("Unable to understand the {what} '{s}' in the use context '{text}': it must have the form system#code, e.g. http://terminology.hl7.org/CodeSystem/usage-context-type#gender"))?;
        Ok::<_, String>(format!("\"system\":{},\"code\":{}", quote(&system), quote(&code)))
    };
    let (code, value) = split(text, '=').ok_or_else(|| {
        format!("Unable to understand the use context '{text}': it must have the form code=value, e.g. {USAGE_CODE}")
    })?;
    let code = coding(&code, "code")?;
    let of_type = |t: &str| {
        let has_it = value.len() > t.len() + 1 && value.as_bytes()[..t.len()].eq_ignore_ascii_case(t.as_bytes());
        value.get(t.len()..).filter(|_| has_it)?.strip_prefix(':')
    };
    let value = if let Some(quantity) = of_type("Quantity") {
        let (number, unit) = split(quantity, ':').ok_or_else(|| {
            format!("Unable to understand the Quantity value '{quantity}' in the use context '{text}': it must have the form Quantity:decimal:system#code, e.g. Quantity:65:http://unitsofmeasure.org#kg")
        })?;
        number.parse::<f64>().map_err(|_| format!("Unable to understand the Quantity value in the use context '{text}': '{number}' is not a decimal"))?;
        format!("\"valueQuantity\":{{\"value\":{number},{}}}", coding(&unit, "value")?)
    } else if let Some(reference) = of_type("Reference") {
        if !is_absolute_url(reference) {
            return Err(format!("Unable to understand the Reference value in the use context '{text}': '{reference}' is not an absolute URL"));
        }
        format!("\"valueReference\":{{\"reference\":{}}}", quote(reference))
    } else {
        let bare = of_type("Coding").unwrap_or(&value);
        format!("\"valueCodeableConcept\":{{\"coding\":[{{{}}}]}}", coding(bare, "value")?)
    };
    json::parse(&format!("{{\"code\":{{{code}}},{value}}}"))
}

/// The least severity to report, by Java's names. It takes unknown ones for the lowest.
pub fn level(name: &str) -> Severity {
    match name.to_lowercase().as_str() {
        "w" | "warning" | "warnings" => Severity::Warning,
        "e" | "error" | "errors" => Severity::Error,
        _ => Severity::Information,
    }
}

/// Takes a resource for one of the names in expressions, as `name:reference`.
pub fn launch_context(s: &mut Settings, text: &str) -> Result<(), String> {
    let (name, place) = text.split_once(':').filter(|(n, p)| !n.is_empty() && !p.is_empty()).ok_or_else(|| {
        format!(
            "Unable to understand the launch context '{text}': it must have the form name:reference, \
             e.g. patient:patient-example.json, or user:http://example.org/fhir/Practitioner/1"
        )
    })?;
    match s.launch_contexts.insert(name.into(), place.into()) {
        Some(_) => Err(format!("There is more than one launch context named '{name}'")),
        None => Ok(()),
    }
}

/// What Java keeps in its engine and not with the options for validating: it counts for everything that the engine does, also for a
/// request to the server, which cannot say it. `-language` and `-cert` belong to it, too.
pub fn read_lasting(s: &mut Settings, args: &Arguments) {
    s.terminology.display_warnings = args.flag("-display-issues-are-warnings");
    s.no_extensible_warnings = args.flag("-no-extensible-binding-warnings");
    s.language = args.last("-language").map(str::to_string);
}

/// Applies the options, in the order in which Java does.
pub fn read(s: &mut Settings, args: &Arguments) -> Result<(), Thrown> {
    let flag = |name: &str| args.flag(name);
    s.assume_valid_rest_references = flag("-assumeValidRestReferences");
    s.hint_about_unsupported = flag("-hintAboutNonMustSupport");
    s.want_invariant_in_message = flag("-want-invariants-in-messages");
    s.no_invariants = flag("-no-invariants");
    s.unknown_systems_are_errors = flag("-unknown-codesystems-cause-errors");
    s.for_publication = flag("-forPublication");
    s.no_bidi_characters = flag("-no_unicode_bidi_control_chars");
    s.crumb_trails = flag("-verbose");
    s.allow_examples = flag("-allow-example-urls");
    s.show_messages_from_references = flag("-showReferenceMessages");
    s.security_checks = flag("-security-checks");
    s.no_experimental_content = flag("-no-experimental-content");
    s.implicit_string_conversion = flag("-implicit-fhirpath-string-conversions");
    s.types_ignore_case = flag("-fhirpath-types-case-insensitive");
    if let Some(mode) = args.last("-questionnaire") {
        s.questionnaire_mode = match mode.to_lowercase().as_str() {
            "check" => QuestionnaireMode::Check,
            "require" | "required" => QuestionnaireMode::Required,
            _ => QuestionnaireMode::Off,
        };
    }
    if let Some(l) = args.last("-level") {
        s.level = level(l);
    }
    if let Some(l) = args.last("-best-practice") {
        s.best_practice = best_practice(l)?;
    }
    if let Some(l) = args.last("-html-in-markdown") {
        s.html_in_markdown = html_in_markdown(l)?;
    }
    for domain in args.all("-extension") {
        match domain {
            "any" => s.any_extensions_allowed = true,
            _ => s.extension_domains.push(domain.into()),
        }
    }
    for text in args.all("-usage") {
        s.usage_contexts.push(usage(text).map_err(Thrown::fhir)?);
    }
    for text in args.all("-launch-context") {
        launch_context(s, text).map_err(Thrown::fhir)?;
    }
    for g in args.given.iter().filter(|g| g.name == "-bundle") {
        if let [rule, profile] = &g.values[..] {
            s.bundle_rules.push((rule.clone(), profile.clone()));
        }
    }
    let number = |name: &str| args.last(name).and_then(|v| v.parse::<i64>().ok());
    if let Some(most) = number("-max-validation-messages").filter(|n| *n != 0) {
        s.max_messages = Some((usize::try_from(most).unwrap_or(0), "CLI option -max-validation-messages".into()));
    }
    if let Some(time) = number("-validation-timeout").filter(|n| *n != 0) {
        s.timeout = Some((Duration::from_millis(u64::try_from(time).unwrap_or(0)), "CLI option -validation-timeout".into()));
    }
    if let Some(limit) = number("-codesystem-validation-size-limit") {
        s.code_system_limit = usize::try_from(limit).unwrap_or(0);
    }
    if let Some(rule) = args.last("-resource-id-rule") {
        s.resource_id = match rule.to_uppercase().as_str() {
            "OPTIONAL" => IdRule::Optional,
            "REQUIRED" => IdRule::Required,
            "PROHIBITED" => IdRule::Prohibited,
            other => return Err(Thrown::new(ARGUMENT, format!("No enum constant org.hl7.fhir.services.validation.constants.IdStatus.{other}"))),
        };
    }
    Ok(())
}

/// The profiles that all content has to fit.
pub fn profiles(args: &Arguments) -> Vec<String> {
    let mut all: Vec<String> = args.all("-profile").map(str::to_string).collect();
    // Java leaves out empty parts at the end.
    all.extend(args.all("-profiles").flat_map(|l| l.trim_end_matches(',').split(',')).map(str::to_string));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_use_contexts() {
        let n = usage("http://s#age=Quantity:65:http://u#a").unwrap();
        assert_eq!(n.get("valueQuantity").unwrap().str_at("code"), Some("a"));
        let n = usage("http://s#gender=http://g#female").unwrap();
        assert_eq!(n.get("valueCodeableConcept").unwrap().list("coding")[0].str_at("system"), Some("http://g"));
        assert!(usage("gender=female").is_err() && usage("x").is_err() && usage("a#b=Reference:x").is_err());
    }
}
