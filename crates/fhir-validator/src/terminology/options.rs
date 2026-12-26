//! Settings of one terminology request (Java's `ValidationOptions`), and language preferences.

use crate::terminology::java;
use crate::characters::JavaText;
use crate::terminology::java::{escape_json, split};
use crate::terminology::model::Canonical;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, PartialEq)]
pub struct Language {
    pub code: String,
    pub weight: f64,
    /// Added by default, not asked for.
    pub implied: bool,
    order: usize,
}

/// Languages in order of preference, as in an `Accept-Language` header.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Languages {
    pub source: String,
    pub list: Vec<Language>,
}

impl Languages {
    /// `any` adds a wildcard as the last resort.
    pub fn new(source: &str, any: bool) -> Languages {
        let mut list = Languages::parse(source, 0);
        if any && !list.iter().any(|l| l.code == "*") {
            list.push(Language { code: "*".into(), weight: 0.01, implied: true, order: 100 });
        }
        let mut languages = Languages { source: source.to_string(), list };
        languages.sort();
        languages
    }

    fn parse(source: &str, offset: usize) -> Vec<Language> {
        let mut list = Vec::new();
        for (i, part) in split(source, ',').into_iter().enumerate() {
            let part = part.java_trim();
            let (code, weight) = part.split_once(';').unwrap_or((part, "1"));
            let weight = weight.split_once('=').map_or(weight, |(_, w)| w);
            // `weight-of-a-language` in docs/adjudications.json: Java ends at one that is no number, as in `en;`.
            let weight = java::parse_float(weight).unwrap_or(1.0);
            if !code.is_empty() {
                let code = code.to_string();
                list.push(Language { code, weight, implied: false, order: i + offset });
            }
        }
        list
    }

    fn sort(&mut self) {
        self.list.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.order.cmp(&b.order)));
    }

    fn add(&mut self, source: &str) {
        for l in Languages::parse(source, self.list.len()) {
            match self.list.iter_mut().find(|e| e.code == l.code) {
                Some(e) => {
                    e.weight = l.weight;
                    e.implied = false;
                }
                None => self.list.push(l),
            }
        }
        self.sort();
        self.source = self.to_string();
    }

    /// The form a `displayLanguage` parameter takes, without spaces.
    pub fn to_parameter(&self) -> String {
        let one = |l: &Language| {
            if l.weight == 1.0 {
                l.code.clone()
            } else {
                format!("{};q={}", l.code, trim_zeros(format!("{:.3}", l.weight), false))
            }
        };
        self.list.iter().filter(|l| !l.implied).map(one).collect::<Vec<_>>().join(",")
    }

    /// Whether content in a language is acceptable.
    pub fn accepts(&self, language: Option<&str>) -> bool {
        self.list.iter().filter(|l| l.weight > 0.0).any(|l| {
            l.code == "*" || languages_match(Some(&l.code), language)
        })
    }

    pub fn includes(&self, language: Option<&str>) -> bool {
        self.list.iter().any(|l| Some(l.code.as_str()) == language)
    }
}

fn trim_zeros(number: String, keep_one: bool) -> String {
    let trimmed = number.trim_end_matches('0');
    match trimmed.strip_suffix('.') {
        Some(whole) if keep_one => format!("{whole}.0"),
        Some(whole) => whole.to_string(),
        None => trimmed.to_string(),
    }
}

impl std::fmt::Display for Languages {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (i, l) in self.list.iter().filter(|l| !l.implied).enumerate() {
            let separator = if i > 0 { ", " } else { "" };
            write!(f, "{separator}{}", l.code)?;
            if l.weight != 1.0 {
                write!(f, "; q={}", trim_zeros(format!("{:.6}", l.weight), true))?;
            }
        }
        Ok(())
    }
}

/// Java's `LanguageUtils.langsMatch`: the wanted language starts with the content's. Content with
/// no language is taken to be English.
pub fn languages_match(wanted: Option<&str>, content: Option<&str>) -> bool {
    let english = |l: &str| l == "en" || l.starts_with("en-");
    match (wanted, content) {
        (None, None) => true,
        (None, Some(l)) | (Some(l), None) => english(l),
        // JAVA-BUG(language-by-its-first-letters): right would be to ask for a `-` after what is the same.
        (Some(w), Some(c)) => w.starts_with(c) || c == "*",
    }
}

/// Checks a language tag against the IANA registry, in Java's words.
pub fn check_language_tag(tag: &str) -> Result<(), String> {
    static REGISTRY: OnceLock<Vec<HashSet<&str>>> = OnceLock::new();
    let registry = REGISTRY.get_or_init(|| {
        let lines = include_str!("language_subtags.txt").lines();
        lines.map(|l| l.split_whitespace().skip(1).collect()).collect()
    });
    if tag.is_empty() {
        return Ok(());
    }
    let parts = split(tag, '-');
    let first = parts.first().ok_or("Index 0 out of bounds for length 0")?;
    // JAVA-BUG(language-in-small-letters): right would be to compare the parts without regard to case, here and below,
    // and to know extensions and old tags.
    if !registry[0].contains(first) {
        return Err(format!("Invalid Language code '{first}\""));
    }
    let mut next = 1;
    let mut take = |kind: usize| {
        let found = parts.get(next).is_some_and(|p| registry[kind].contains(p));
        next += found as usize;
    };
    // Up to three extended languages, then a script, a region and a variant.
    for kind in [1, 1, 1, 2, 3, 4] {
        take(kind);
    }
    while parts.get(next).is_some_and(|p| p.starts_with('x')) {
        next += 1;
    }
    match parts.get(next) {
        None => Ok(()),
        Some(p) => Err(format!(
            "Unable to recognise part {} ('{p}') as a valid language part",
            next + 1
        )),
    }
}

/// How one code is to be validated. The flags are part of the cache key of a server request.
#[derive(Debug, Clone)]
pub struct ValidationOptions {
    pub languages: Option<Languages>,
    pub use_server: bool,
    pub use_client: bool,
    /// The code has no system because it comes from a `code` element.
    pub guess_system: bool,
    /// Only check membership of the value set, for additional bindings.
    pub membership_only: bool,
    /// Wrong displays are warnings.
    pub display_warnings: bool,
    pub value_set_as_url: bool,
    pub version_flexible: bool,
    /// Accept the displays the value set gives, as well as the code system's.
    pub value_set_displays: bool,
    pub english_ok: bool,
    pub active_only: bool,
    pub example_ok: bool,
    pub no_abstract: bool,
    pub(super) default_languages: bool,
    /// The definition that has the binding, which affects messages about draft content.
    pub source: Option<Arc<Canonical>>,
}

impl Default for ValidationOptions {
    /// `new ValidationOptions()`, with no language.
    fn default() -> ValidationOptions {
        ValidationOptions {
            languages: None,
            use_server: true,
            use_client: true,
            guess_system: false,
            membership_only: false,
            display_warnings: false,
            value_set_as_url: false,
            version_flexible: true,
            value_set_displays: false,
            english_ok: true,
            active_only: false,
            example_ok: false,
            no_abstract: false,
            default_languages: false,
            source: None,
        }
    }
}

impl ValidationOptions {
    /// `new ValidationOptions(version, language)`.
    pub fn new(language: &str) -> ValidationOptions {
        let languages = (!language.is_empty()).then(|| Languages::new(language, false));
        ValidationOptions { languages, ..Default::default() }
    }

    /// `ValidationOptions.defaults()`: English, until another language is added.
    pub fn defaults() -> ValidationOptions {
        ValidationOptions { default_languages: true, ..ValidationOptions::new("en, en-US") }
    }

    pub fn has_languages(&self) -> bool {
        self.languages.as_ref().is_some_and(|l| !l.source.is_empty())
    }

    pub fn add_language(&mut self, language: &str) {
        match &mut self.languages {
            Some(l) if !self.default_languages => l.add(language),
            languages => *languages = Some(Languages::new(language, false)),
        }
    }

    pub fn set_languages(&mut self, languages: &str) {
        self.languages = Some(Languages::new(languages, false));
        self.default_languages = false;
    }

    pub fn with_language(mut self, language: &str) -> ValidationOptions {
        self.normalize_languages();
        self.add_language(language);
        self
    }

    /// Copying options in Java rebuilds the language list from its text.
    fn normalize_languages(&mut self) {
        if let Some(l) = &self.languages {
            self.languages = Some(Languages::new(&l.to_string(), false));
        }
    }

    pub fn copy(&self) -> ValidationOptions {
        let mut copy = self.clone();
        copy.normalize_languages();
        copy
    }

    /// The languages for messages, `--` if there are none.
    pub fn language_summary(&self) -> String {
        let text = self.languages.as_ref().map(Languages::to_string).unwrap_or_default();
        if text.is_empty() { "--".into() } else { text }
    }

    /// This request's part of a cache key. Flags recorded later in Java's history appear only when
    /// they are not at their defaults.
    pub fn to_json(&self) -> String {
        let languages = self.languages.as_ref().map(Languages::to_string).unwrap_or_default();
        let mut out = format!("\"langs\":\"{languages}\"");
        let mut flag = |name: &str, value: bool| {
            out.push_str(&format!(", \"{name}\":\"{value}\""));
        };
        flag("useServer", self.use_server);
        flag("useClient", self.use_client);
        flag("guessSystem", self.guess_system);
        flag("noAbstract", self.no_abstract);
        flag("activeOnly", self.active_only);
        if self.example_ok {
            flag("exampleOK", true);
        }
        flag("membershipOnly", self.membership_only);
        flag("displayWarningMode", self.display_warnings);
        flag("versionFlexible", self.version_flexible);
        if !self.english_ok {
            flag("englishOk", false);
        }
        for (name, value) in [
            ("useValueSetDisplays", self.value_set_displays),
            ("vsAsUrl", self.value_set_as_url),
            ("isDefaultLang", self.default_languages),
        ] {
            if value {
                flag(name, true);
            }
        }
        if let Some(s) = &self.source {
            let source = format!("{}[{}]", s.resource_type, s.versioned_url());
            out.push_str(&format!(", \"externalSource\":\"{}\"", escape_json(&source)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_languages_by_weight() {
        let l = Languages::new("de;q=0.8, fr, en;q=0.95", true);
        assert_eq!(l.to_string(), "fr, en; q=0.95, de; q=0.8");
        assert_eq!(l.to_parameter(), "fr,en;q=0.95,de;q=0.8");
        assert!(l.accepts(Some("xx")) && !Languages::new("fr", false).accepts(Some("de")));
    }

    #[test]
    fn default_languages_are_replaced() {
        let o = ValidationOptions::defaults().with_language("de");
        assert_eq!(o.language_summary(), "de");
        let o = ValidationOptions::new("de").with_language("fr");
        assert_eq!(o.language_summary(), "de, fr");
        assert_eq!(ValidationOptions::default().language_summary(), "--");
    }

    #[test]
    fn matches_languages() {
        assert!(languages_match(Some("en-US"), Some("en")) && languages_match(Some("en"), None));
        assert!(!languages_match(Some("en"), Some("en-US")) && !languages_match(Some("de"), None));
    }

    #[test]
    fn checks_language_tags() {
        assert!(check_language_tag("en-US").is_ok() && check_language_tag("zh-Hans-CN").is_ok());
        assert!(check_language_tag("--").is_err() && check_language_tag("en-zz-yy").is_err());
    }
}
