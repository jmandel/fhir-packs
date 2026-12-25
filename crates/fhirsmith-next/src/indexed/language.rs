//! Language preference parsing, BCP-47 matching, designation ranking, and name scoring.
use crate::{field, list, text_search::Query};
use serde_json::Value;
use std::collections::HashSet;

fn primary(lang: &str) -> String {
    lang.split('-').next().unwrap_or(lang).to_ascii_lowercase()
}

pub(super) fn default_language(resource: &Value) -> String {
    primary(resource["language"].as_str().unwrap_or("en"))
}

pub(super) fn text_languages(resource: &Value) -> HashSet<String> {
    let default = resource["language"].as_str().unwrap_or("en");
    let mut pending = vec![list(resource, "concept")];
    let mut result = HashSet::new();
    let mut add = |lang: &str| {
        result.insert(primary(lang));
    };
    while let Some(concepts) = pending.pop() {
        for node in concepts {
            if !field(node, "display").is_empty() {
                add(default);
            }
            for name in list(node, "designation") {
                if !field(name, "value").is_empty() {
                    add(name["language"].as_str().unwrap_or(default));
                }
            }
            let children = list(node, "concept");
            if !children.is_empty() {
                pending.push(children);
            }
        }
    }
    result
}

/// JavaScript's parseFloat: the longest leading number (after white space), else None
pub(crate) fn js_parse_float(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    if s[i..].starts_with("Infinity") {
        return s[..i + 8].replace("Infinity", "inf").parse().ok();
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    let mut any = digits(&mut i);
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        if digits(&mut j) || any {
            any = true;
            i = j;
        }
    }
    if !any {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        if digits(&mut j) {
            i = j;
        }
    }
    s[..i].parse().ok()
}

/// One entry of an Accept-Language value as FHIRsmith reads it (library/languages.js
/// fromAcceptLanguage): the tag before the first `;`, the quality the number after the `=` of
/// the second field (whatever its name; JavaScript's parseFloat), 1 when there is none.
pub(crate) fn language_range(value: &str) -> (&str, f32) {
    let mut fields = value.split(';');
    let tag = fields.next().unwrap_or("").trim();
    let quality = fields
        .next()
        .and_then(|q| q.split('=').nth(1))
        .and_then(js_parse_float)
        .map_or(1.0, |q| q as f32);
    (tag, quality)
}

/// Parsed Accept-Language / `displayLanguage` preference list, ordered by descending quality
/// (stable on ties), matching FHIRsmith's `library/languages.js::fromAcceptLanguage`.
#[derive(Clone, Debug, Default)]
pub(crate) struct LanguagePreferences<'a> {
    ranges: Vec<(&'a str, f32)>,
}

impl<'a> LanguagePreferences<'a> {
    /// Parse a single comma-separated header keeping all entries (including empty tags and
    /// `q=0`), sorted by descending quality.
    pub(crate) fn parse_raw(header: &'a str) -> Self {
        let mut ranges: Vec<_> = header.split(',').map(language_range).collect();
        ranges.sort_by(|a, b| b.1.total_cmp(&a.1));
        Self { ranges }
    }

    /// Parse a single comma-separated header keeping only non-empty tags with `quality > 0.0`,
    /// sorted by descending quality.
    pub(crate) fn parse(header: &'a str) -> Self {
        Self::parse_many(std::iter::once(header))
    }

    /// Parse multiple comma-separated headers keeping only non-empty tags with `quality > 0.0`,
    /// sorted by descending quality.
    pub(crate) fn parse_many(headers: impl IntoIterator<Item = &'a str>) -> Self {
        let mut ranges: Vec<_> = headers
            .into_iter()
            .flat_map(|s| s.split(','))
            .map(language_range)
            .filter(|(tag, quality)| !tag.is_empty() && *quality > 0.0)
            .collect();
        ranges.sort_by(|a, b| b.1.total_cmp(&a.1));
        Self { ranges }
    }

    pub(crate) fn ranges(&self) -> &[(&'a str, f32)] {
        &self.ranges
    }

    /// Positive-quality, non-empty tags in descending quality order (useful on `parse_raw`).
    pub(crate) fn active_tags(&self) -> Vec<&'a str> {
        self.ranges
            .iter()
            .filter(|(tag, q)| !tag.is_empty() && *q > 0.0)
            .map(|(tag, _)| *tag)
            .collect()
    }

    /// Positive-quality, non-empty, non-wildcard tags in descending quality order.
    pub(crate) fn active_named_tags(&self) -> Vec<&'a str> {
        self.ranges
            .iter()
            .filter(|(tag, q)| !tag.is_empty() && *tag != "*" && *q > 0.0)
            .map(|(tag, _)| *tag)
            .collect()
    }

    /// Whether any positive-quality non-empty range matches `tag` via `language_matches`.
    pub(crate) fn matches_any(&self, tag: &str) -> bool {
        self.ranges
            .iter()
            .any(|(wanted, q)| !wanted.is_empty() && *q > 0.0 && language_matches(tag, wanted))
    }

    /// Whether any non-empty, non-wildcard range was named (even with `q=0`).
    pub(crate) fn has_named_tag(&self) -> bool {
        self.ranges
            .iter()
            .any(|(tag, _)| !tag.is_empty() && *tag != "*")
    }

    /// Whether any non-empty range was named (even with `q=0`).
    pub(crate) fn has_non_empty_tag(&self) -> bool {
        self.ranges.iter().any(|(tag, _)| !tag.is_empty())
    }

    /// Format non-wildcard ranges in FHIRsmith's `Languages.asString` order (`tag` or `tag; q=Q`).
    pub(crate) fn format_summary(&self, drop_empty: bool) -> String {
        self.ranges
            .iter()
            .filter(|(tag, _)| *tag != "*" && (!drop_empty || !tag.is_empty()))
            .map(|(tag, quality)| {
                if *quality == 1.0 {
                    (*tag).to_owned()
                } else {
                    format!("{tag}; q={quality}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}
/// Whether a tag is in a requested language at the language level (library/languages.js
/// `Language.matches` at LanguagePartType.LANGUAGE): the language subtags of both as its parser
/// reads them, a grandfathered tag whole, a private use tag none; where the parser refuses
/// either, the first subtags compared.
pub(crate) fn language_matches(tag: &str, wanted: &str) -> bool {
    if wanted == "*" {
        return true;
    }
    // (a tag of two or three letters is a language subtag alone, which the parser gives back)
    let plain = |t: &str| (2..=3).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphabetic());
    if plain(tag) && plain(wanted) {
        return tag.eq_ignore_ascii_case(wanted);
    }
    // (a language and region alone, `de-AT` or `es-419`: the parser's language is the first
    // subtag when it takes the tag, and the first subtags are compared when it does not; no
    // grandfathered tag has this shape)
    let regional = |t: &str| match t.split_once('-') {
        None => plain(t),
        Some((language, region)) => {
            plain(language)
                && ((region.len() == 2 && region.bytes().all(|b| b.is_ascii_alphabetic()))
                    || (region.len() == 3 && region.bytes().all(|b| b.is_ascii_digit())))
        }
    };
    if regional(tag) && regional(wanted) {
        let (a, b) = (tag.split('-').next(), wanted.split('-').next());
        return a.unwrap_or("").eq_ignore_ascii_case(b.unwrap_or(""));
    }
    if let (Some(a), Some(b)) = (
        crate::procedural::language_tag(tag, true),
        crate::procedural::language_tag(wanted, true),
    ) {
        return a.language().eq_ignore_ascii_case(b.language());
    }
    tag.split('-')
        .next()
        .unwrap_or(tag)
        .eq_ignore_ascii_case(wanted.split('-').next().unwrap_or(wanted))
}
/// A designation as FHIRsmith's `Designations.preferredDesignation` sees it: its language
/// (the code system's when it states none), whether its use makes it a display (no use, the
/// display use, or a SNOMED CT preferred term or synonym: `_isPreferred`) and whether its
/// status is current (not `withdrawn` or `inactive`).
pub(crate) struct Candidate<'a> {
    pub language: Option<&'a str>,
    /// the code system's language, which a designation whose own language FHIRsmith's
    /// parser refuses is taken to be in (designations.js `_langMatches`: baseLang)
    pub base: Option<&'a str>,
    pub preferred: bool,
    pub is_display: bool,
    pub active: bool,
}

impl<'a> Candidate<'a> {
    pub(crate) fn of(
        designation: &'a impl crate::fact::DesignationView,
        default_language: Option<&'a str>,
    ) -> Self {
        let status = designation
            .extensions()
            .iter()
            .find(|e| {
                e["url"] == "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status"
            })
            .and_then(|e| e["valueCode"].as_str());
        let is_display = designation.no_use()
            || (designation.use_system()
                == Some("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra")
                && designation.use_code() == Some("preferredForLanguage"))
            || (designation.use_system() == Some("http://snomed.info/sct")
                && designation.use_code() == Some("900000000000548007"));
        let preferred = is_display
            || (designation.use_system() == Some("http://snomed.info/sct")
                && designation.use_code() == Some("900000000000013009"));
        Candidate {
            language: designation
                .language()
                .filter(|l| !l.is_empty())
                .or(default_language),
            base: default_language,
            preferred,
            is_display,
            active: !matches!(status, Some("withdrawn" | "inactive")),
        }
    }
}

/// The designation FHIRsmith shows for a list of requested languages (most preferred first)
/// (tx/library/designations.js `preferredDesignation`): with no languages, prefers active
/// preferred, then active display, then any display, then any preferred, then the first;
/// with languages, for each language in turn, current designations before retired ones, an
/// exact match before one on language, script and region, before one on the language alone,
/// preferred before display before any other designation; finally any language-less display.
pub(crate) fn preferred_designation(
    candidates: &[Candidate],
    languages: &[impl AsRef<str>],
) -> Option<usize> {
    if candidates.is_empty() {
        return None;
    }
    if languages.is_empty() {
        return candidates
            .iter()
            .position(|c| c.preferred && c.active)
            .or_else(|| candidates.iter().position(|c| c.is_display && c.active))
            .or_else(|| candidates.iter().position(|c| c.is_display))
            .or_else(|| candidates.iter().position(|c| c.preferred))
            .or(Some(0));
    }
    use crate::procedural::{MATCH_EXTENSION, MATCH_LANGUAGE, MATCH_REGION, ParsedTag};
    // (each tag parsed once: a concept's designations are tried at three depths, twice)
    let stated: Vec<std::cell::OnceCell<Option<ParsedTag>>> =
        candidates.iter().map(|_| Default::default()).collect();
    for wanted in languages {
        let wanted = wanted.as_ref();
        let wanted_tag = std::cell::OnceCell::new();
        let matches = |i: usize, depth: usize| {
            if wanted == "*" {
                return true;
            }
            let Some(language) = candidates[i].language else {
                return false;
            };
            let depth = [MATCH_EXTENSION, MATCH_REGION, MATCH_LANGUAGE][depth];
            match (
                wanted_tag.get_or_init(|| crate::procedural::language_tag(wanted, true)),
                stated[i].get_or_init(|| {
                    crate::procedural::language_tag(language, false).or_else(|| {
                        candidates[i]
                            .base
                            .and_then(|b| crate::procedural::language_tag(b, false))
                    })
                }),
            ) {
                (Some(a), Some(b)) => a.matches(b, depth),
                _ => false,
            }
        };
        for active_only in [true, false] {
            for depth in 0..3 {
                let eligible =
                    |i: usize, c: &Candidate| matches(i, depth) && (!active_only || c.active);
                let mut found = candidates
                    .iter()
                    .enumerate()
                    .filter(|(i, c)| eligible(*i, c));
                if let Some((i, _)) = found
                    .clone()
                    .find(|(_, c)| c.preferred)
                    .or_else(|| found.clone().find(|(_, c)| c.is_display))
                    .or(found.next())
                {
                    return Some(i);
                }
            }
        }
    }
    candidates
        .iter()
        .position(|c| c.language.is_none() && c.is_display)
}
/// Whether a designation answers one `designation` selector of `$expand`, for the designations
/// an expansion lists and for the supplements it reports as used: `urn:ietf:bcp:47|tag` names a
/// language, another `system|code` a use, and a bare code (or `|code`) a language or a use code
/// of any system (FHIRsmith `tx/workers/expand.js` `useDesignation`). Only the designation's
/// `use` is matched, not its R5 `additionalUse` codings, as in FHIRsmith.
pub(crate) fn designation_matches(d: &impl crate::fact::DesignationView, selector: &str) -> bool {
    let language = d.language().unwrap_or("");
    let (system, code) = (d.use_system().unwrap_or(""), d.use_code().unwrap_or(""));
    match selector.split_once('|') {
        None | Some(("", _)) => {
            let wanted = selector.rsplit('|').next().unwrap_or(selector);
            language == wanted || code == wanted
        }
        // (as written: expand.js useDesignation compares the codes)
        Some((crate::procedural::LANG, tag)) => language == tag,
        Some((s, c)) => system == s && code == c,
    }
}
/// FHIRsmith gives a matching designation ten fewer points unless its text is also the concept's display.
pub(crate) fn name_rank(fact: &Value, query: &Query, language: Option<&str>, default: &str) -> f64 {
    let lang = language.unwrap_or("*");
    let display = field(fact, "display");
    let mut rank = if language_matches(default, lang) {
        query.name_rank_in(display, default)
    } else {
        0.0
    };
    for designation in list(fact, "designation") {
        if language_matches(
            designation["language"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(default),
            lang,
        ) {
            let name = field(designation, "value");
            let score = query.name_rank_in(
                name,
                designation["language"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default),
            );
            if score > 0.0 {
                rank = rank.max(if name == display {
                    score
                } else {
                    (score - 10.0).max(1.0)
                });
            }
        }
    }
    rank
}
/// `name_rank(fact, query, language, default) > 0.0` for the query of `test`.
pub(crate) fn name_matches(
    fact: &Value,
    test: &crate::text_search::NameTest,
    language: Option<&str>,
    default: &str,
) -> bool {
    let lang = language.unwrap_or("*");
    (language_matches(default, lang) && test.matches_in(field(fact, "display"), default))
        || list(fact, "designation").iter().any(|designation| {
            let tag = designation["language"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(default);
            language_matches(tag, lang) && test.matches_in(field(designation, "value"), tag)
        })
}
pub(crate) fn fact_rank(fact: &Value, query: &Query, language: Option<&str>, default: &str) -> f64 {
    query
        .code_rank(field(fact, "code"))
        .max(name_rank(fact, query, language, default))
}
pub(crate) fn text_matches_language(
    fact: &Value,
    query: &str,
    language: Option<&str>,
    default: &str,
) -> bool {
    let lang = language.unwrap_or(default);
    fact_rank(fact, &Query::new(query, lang), language, default) > 0.0
}
