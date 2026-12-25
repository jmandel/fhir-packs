//! Display selection, designation matching, and display candidate verification for `$validate-code`.
use super::inspect::{Checked, DisplayLanguageNote};
use crate::engine::compose::ver;
use crate::engine::wire::{field, flag, standards_status, string};
use crate::engine::{Tx, View};
use crate::fact::{Designation, Fact};
use serde_json::Value;

/// Whether a wrong display is only a warning, and the display choices listed (`checkDisplays`).
type Choices<'a> = (bool, Vec<(&'a str, Option<&'a str>)>);

/// Whether the request asks for a wrong display to be a warning rather than an error, by
/// the `lenient-display-validation` parameter (tx/params.js:433-436).
pub(super) fn lenient_display(p: &Value) -> bool {
    flag(p, "lenient-display-validation")
}

/// The displays a BCP 47 tag has in a requested language other than English: the
/// designations FHIRsmith's provider gives it in that language
/// (`Registries::language_designations`), for the languages it translates into.
pub(super) fn language_designations(
    fact: &Fact,
    language: &str,
) -> Option<(&'static str, Vec<String>)> {
    let language = language.split('-').next()?.to_ascii_lowercase();
    let language = ["fr", "de", "es", "ar", "zh", "ru", "ja", "sw"]
        .into_iter()
        .find(|known| *known == language)?;
    let labels: Vec<String> = fact
        .designations()
        .iter()
        .filter(|d| d.language() == Some(language))
        .filter_map(|d| d.value().map(str::to_owned))
        .collect();
    (!labels.is_empty()).then_some((language, labels))
}

/// The languages as FHIRsmith restates them (`params.js langSummary`, `Languages.asString`):
/// most preferred first, the wildcard left out, a quality other than 1 shown; an empty
/// entry (`"de,,fr"`) is a language with no code to it there, so it is named as `''`.
/// Returns `"--"` when no languages were requested.
pub(super) fn summarize_language_ranges(lang: &str) -> String {
    if lang.trim().is_empty() {
        return "--".to_owned();
    }
    crate::LanguagePreferences::parse_raw(lang).format_summary(false)
}

/// Whether `input` matches one of the `allowed` display terms when collapsing whitespace
/// runs and comparing ASCII case-insensitively.
pub(super) fn is_whitespace_only_display_mismatch(
    input: &str,
    allowed: &[(&str, Option<&str>)],
) -> bool {
    let normalized = input.split_whitespace().collect::<Vec<_>>().join(" ");
    allowed.iter().any(|(term, _)| {
        term.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .eq_ignore_ascii_case(&normalized)
    })
}

/// Format display candidate tuples into `(count, first_joined, last, summary_label)`.
pub(super) fn format_display_choices(
    allowed: &[(&str, Option<&str>)],
    fallback_code: &str,
) -> (usize, String, String, String) {
    let mut labels: Vec<_> = allowed
        .iter()
        .map(|(s, lang)| lang.map_or_else(|| format!("'{s}'"), |l| format!("'{s}' ({l})")))
        .collect();
    let n = labels.len();
    let (last, first) = match labels.pop() {
        None => (format!("'{fallback_code}'"), String::new()),
        Some(last) => (last, labels.join(", ")),
    };
    let label = match n {
        0 | 1 => last.clone(),
        n => format!("one of {n} choices: {first} or {last}"),
    };
    (n, first, last, label)
}

/// Select the concept's reported display and verify any submitted `display` string against
/// code system, supplement, and ValueSet designations in the requested display language(s).
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_display(
    view: &View,
    p: &Value,
    c: &Value,
    s: &str,
    version: &str,
    code: &str,
    actual: &str,
    f: &Fact,
    override_concept: Option<&Fact>,
    value_set_language: Option<&str>,
    checked: &mut Checked,
) -> Tx<()> {
    let lang = value_set_language
        .or_else(|| string(p, "displayLanguage"))
        .or_else(|| string(p, "__Accept-Language"))
        .or_else(|| string(p, "__Content-Language"))
        .unwrap_or("");
    let raw_lang_prefs = crate::LanguagePreferences::parse_raw(lang);
    let active_lang_tags = raw_lang_prefs.active_tags();
    let localized = if s == crate::procedural::LANG {
        raw_lang_prefs
            .ranges()
            .iter()
            .filter(|(_, quality)| *quality > 0.0)
            .map(|(tag, _)| *tag)
            .take_while(|language| {
                *language != "*" && !crate::indexed::language_matches(language, "en")
            })
            .find_map(|language| language_designations(f, language))
    } else {
        None
    };
    // UCUM (`tx/cs/cs-ucum.js`) and MIME (`tx/cs/cs-mimetypes.js:451`) both tag their own
    // base display with language 'en', while a ValueSet's compose.include.concept.display is
    // language-less (`worker.js` `listDisplaysFromIncludeConcept`). Under a non-English
    // displayLanguage (e.g. cs, da, de, es, fr-FR, ko), `Designations.preferredDesignation`
    // tries requested languages across provider + supplement + ValueSet designations and
    // then falls back to any language-less display (the ValueSet's concept.display) before
    // falling back to the provider's 'en' display.
    let en_provider_display =
        (s == crate::procedural::UCUM || s == crate::procedural::MIME).then(|| {
            let base = if s == crate::procedural::UCUM {
                f.lookup_display.as_deref().or_else(|| f.display())
            } else {
                f.display()
            };
            let mut entries: Vec<Designation> = base
                .map(|root| Designation::new(crate::fact::Text::copy(root)))
                .into_iter()
                .chain(f.designations().iter().cloned())
                .collect();
            let own = entries.len();
            entries.extend(f.neutral_designations.iter().flatten().cloned());
            entries.extend(
                override_concept
                    .and_then(|c| c.display.clone())
                    .map(Designation::new),
            );
            entries.extend(
                override_concept
                    .into_iter()
                    .flat_map(Fact::designations)
                    .cloned(),
            );
            let candidates: Vec<_> = entries
                .iter()
                .enumerate()
                .map(|(i, d)| crate::indexed::Candidate::of(d, (i < own).then_some("en")))
                .collect();
            crate::indexed::preferred_designation(&candidates, &active_lang_tags)
                .and_then(|i| entries[i].value().map(str::to_owned))
                .or_else(|| base.map(str::to_owned))
        });
    let provider_display = en_provider_display.as_ref().and_then(|d| d.as_deref());
    // A code system resource: FHIRsmith chooses among the concept's display, its designations
    // and, last and in no language, those of supplements with no language and the value
    // set's own display for it
    // (validate.js preferredDisplay(workingLanguages) || preferredDisplay(null), over
    // worker.js listDisplaysFromCodeSystem and listDisplaysFromIncludeConcept)
    // The concept's own base display (absent when the concept had no `display` and only
    // localized from a designation).
    let real_base_display = if f.localized_designation.is_some() {
        f.base_display.as_deref()
    } else {
        f.base_display.as_deref().or(f.display())
    };
    let resource_display = f.base_language.as_ref().map(|base| {
        let base = base.as_deref().filter(|l| !l.is_empty());
        let mut entries: Vec<Designation> = real_base_display
            .map(|root| Designation::new(crate::fact::Text::copy(root)))
            .into_iter()
            .chain(f.designations().iter().cloned())
            .collect();
        // then what supplements with no language and the value set give, in no language
        let own = entries.len();
        entries.extend(f.neutral_designations.iter().flatten().cloned());
        entries.extend(
            override_concept
                .and_then(|c| c.display.clone())
                .map(Designation::new),
        );
        entries.extend(
            override_concept
                .into_iter()
                .flat_map(Fact::designations)
                .cloned(),
        );
        let candidates: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(i, d)| crate::indexed::Candidate::of(d, base.filter(|_| i < own)))
            .collect();
        let asked = raw_lang_prefs.has_non_empty_tag();
        crate::indexed::preferred_designation(&candidates, &active_lang_tags)
            .or_else(|| {
                asked
                    .then(|| {
                        candidates
                            .iter()
                            .position(|c| c.language.is_none() && c.preferred)
                    })
                    .flatten()
            })
            .or_else(|| candidates.iter().position(|c| c.preferred && c.active))
            .or_else(|| candidates.iter().position(|c| c.preferred))
            .or_else(|| (!candidates.is_empty()).then_some(0))
            .and_then(|i| entries[i].value().map(str::to_owned))
    });
    // SNOMED CT `$validate-code` (`tx/sqlite-v2/snomed.js` `_designations(..., significantOnly=false)`
    // + `tx/library/designations.js` `preferredDesignation`): when a concept has no preferred synonym
    // in any language refset (`dialect_display` is empty), `concept.display` fell back to the FSN,
    // but `$validate-code` chooses from the concept's designations in `(rank, id)` order (without
    // prepending `concept.display` as a base designation), picking via `preferredDesignation`.
    let sct_fallback_display = if s == crate::edition::SCT
        && f.dialect_display.as_deref() == Some(&[])
        && f.localized_designation.is_none()
        && override_concept.and_then(Fact::display).is_none()
        && !f.designations().is_empty()
    {
        let candidates: Vec<_> = f
            .designations()
            .iter()
            .map(|d| {
                let mut c = crate::indexed::Candidate::of(d, None);
                if d.use_code() == Some("900000000000003001") {
                    c.is_display = true;
                }
                c
            })
            .collect();
        crate::indexed::preferred_designation(&candidates, &active_lang_tags)
            .or_else(|| crate::indexed::preferred_designation(&candidates, &[] as &[&str]))
            .and_then(|i| f.designations()[i].value())
    } else {
        None
    };
    let lang_prefers_en =
        s == crate::procedural::LANG && (lang.is_empty() || raw_lang_prefs.matches_any("en"));
    // Procedural providers without a resource can still have translated names
    // on the matching include (worker.js listDisplaysFromIncludeConcept).
    let include_translation = || {
        let terms = override_concept?.designations();
        if terms.is_empty() || active_lang_tags.is_empty() {
            return None;
        }
        let candidates: Vec<_> = terms
            .iter()
            .map(|d| crate::indexed::Candidate::of(d, None))
            .collect();
        crate::indexed::preferred_designation(&candidates, &active_lang_tags)
            .and_then(|i| terms[i].value())
    };
    let display = localized
        .as_ref()
        .and_then(|(_, labels)| labels.first().map(String::as_str))
        .or(provider_display)
        .or(resource_display.as_ref().and_then(|d| d.as_deref()))
        .or_else(|| lang_prefers_en.then(|| f.display()).flatten())
        .or_else(include_translation)
        .or_else(|| override_concept.and_then(Fact::display))
        .or(sct_fallback_display)
        .or(f.lookup_display.as_deref())
        .or_else(|| f.display());
    let member_display = if let Some(annotation) = override_concept
        && annotation.display().is_some()
        && view.uses_native_edition(s, version)
    {
        let designations = f.designations();
        let native = f.display();
        let matches = |designation: &&Designation, language: &str| {
            designation
                .language()
                .is_some_and(|tag| crate::indexed::language_matches(tag, language))
        };
        if active_lang_tags.is_empty() {
            native
        } else {
            active_lang_tags.iter().find_map(|&language| {
                // (a file whose uses give displays in other languages, `language_display_rank`
                // (5.2.4), LOINC: a request in the stored display's language is answered by it)
                if let Some(c) = view.edition_config(s, version)
                    && !c.language_display_uses.is_empty()
                    && crate::indexed::language_matches(&c.display_language, language)
                {
                    return native;
                }
                let names = || designations.iter().filter(|d| matches(d, language));
                let synonym = |d: &&Designation| {
                    matches!(
                        d.use_code(),
                        Some("900000000000013009" | "preferredForLanguage")
                    )
                };
                // a dialect's own preferred term (SNOMED CT en-GB), then the first of the
                // language
                let dialect = names().filter(synonym).find(|d| {
                    d.language()
                        .is_some_and(|tag| tag.eq_ignore_ascii_case(language))
                });
                let preferred = dialect.or_else(|| names().find(synonym));
                preferred
                    .or_else(|| names().find(|d| d.value() == native))
                    .or_else(|| names().next())
                    .and_then(|d| d.value())
            })
        }
    } else {
        None
    };
    if let Some(d) = member_display.or(display) {
        checked.coding.display = Some(d.to_owned());
    }
    // validate.js:1207-1213: when validating against a CodeSystem with content = "example",
    // a valid match emits a warning (and summary message) instead of checking displays.
    let is_valid_example = checked.valid
        && !(f.is_inactive() && flag(p, "activeOnly"))
        && !view.can_decide_code_absence(s, ver(version))
        && view
            .resolve_metadata("CodeSystem", s, ver(version))
            .is_some_and(|cs| cs["content"] == "example");
    if is_valid_example {
        let disp = field(c, "display").unwrap_or("undefined");
        checked.example_warning = Some(format!(
            "The system {s} was found but did not contain enough information to properly validate the code \"{code}\" (\"{disp}\") (mode = example)"
        ));
    }
    // A concept with no display and no designation at all (none from the code system,
    // supplements, or the value set) has no display to check one against
    // (validate.js: `c.display && list.designations.length > 0`), e.g. CPT modified
    // expressions (`92523:25`) or CodeSystem concepts without display/designations.
    let nothing_to_check = (matches!(resource_display, Some(None))
        || (display.is_none()
            && f.display().is_none()
            && f.designations().is_empty()
            && f.neutral_designations
                .as_deref()
                .unwrap_or_default()
                .is_empty()
            && localized.is_none()))
        && override_concept.is_none_or(|c| c.display().is_none() && c.designations().is_empty());
    if let Some(input) = field(c, "display").filter(|s| !s.is_empty())
        && !(checked.outside && flag(p, "valueset-membership-only"))
        && !nothing_to_check
        && !is_valid_example
    {
        // A designation is in a requested language when the primary language subtags are the
        // same: en-GB answers en-US (tx/library/designations.js, LangMatchType.LANG in
        // hasDisplay, present and displayCount)
        let matches_language = |tag: &str| lang.is_empty() || raw_lang_prefs.matches_any(tag);
        let default_language_owned = view.code_system_language(s, ver(version));
        let default_language = default_language_owned.as_str();
        // A designation with no language of a code system resource with none is in no
        // language, and so in every one (designations.js _langsMatch)
        let untagged_base = matches!(f.base_language, Some(None));
        let neutral_designations = f.neutral_designations.as_deref().unwrap_or_default();
        let neutral = |d: &Designation| {
            d.language().is_none() && (untagged_base || neutral_designations.contains(d))
        };
        let eligible = |d: &&Designation| {
            neutral(d) || matches_language(d.language().unwrap_or(default_language))
        };
        let designations = || {
            neutral_designations
                .iter()
                .chain(
                    [Some(f), override_concept]
                        .into_iter()
                        .flatten()
                        .flat_map(Fact::designations),
                )
                .filter(eligible)
        };
        let accepts = |s: &str| s.eq_ignore_ascii_case(input);
        if !checked.outside
            && let Some(status) = designations()
                .filter(|d| d.value().is_some_and(accepts))
                .find_map(standards_status)
                .filter(|status| matches!(*status, "withdrawn" | "deprecated"))
            && !display.is_some_and(accepts)
            && !designations()
                .any(|d| d.value().is_some_and(accepts) && standards_status(d).is_none())
        {
            checked.inactive_display = Some(format!(
                "'{input}' is no longer considered a correct display for code '{code}' (status = {status}). The correct display is '{}'",
                display.unwrap_or(code)
            ));
            checked.advisory_display = s == crate::procedural::UCUM;
            checked.valid &= lenient_display(p) || checked.advisory_display;
        }
        let english_region_label = || {
            let tag = language_tags::LanguageTag::parse(actual).ok()?;
            if tag.as_str().split('-').count() != 2 || tag.region().is_none() {
                return None;
            }
            let (language, region) = display?.strip_suffix(')')?.split_once(" (")?;
            Some(format!("{language} (Region={region})"))
        };
        // (a code system resource's concept with no display of its own: the display shown is
        // one of its designations, which is a valid display only in its own language,
        // designations.js hasDisplay)
        let designation_only = resource_display.is_some() && real_base_display.is_none();
        let vs_display = override_concept.and_then(Fact::display);
        let acceptable = if (s == crate::procedural::LANG
            && matches_language("en")
            && english_region_label().as_deref().is_some_and(accepts))
            || (s == crate::procedural::URI && display.is_none() && designations().next().is_none())
        {
            true
        } else if let Some((_, labels)) = &localized {
            labels.iter().any(|label| accepts(label))
                || (matches_language("en") && f.display().is_some_and(accepts))
                // (the display of a code system resource in no language is in every one)
                || (untagged_base && real_base_display.is_some_and(accepts))
                || vs_display.is_some_and(accepts)
        } else {
            let base_lang_ok =
                vs_display.is_none() || untagged_base || matches_language(default_language);
            (!designation_only && base_lang_ok && display.is_some_and(accepts))
                || (!designation_only && base_lang_ok && f.display().is_some_and(accepts))
                || vs_display.is_some_and(accepts)
                || designations().filter_map(|d| d.value()).any(accepts)
                // (the display of a code system resource in no language is in every one)
                || (untagged_base && f.base_display.as_deref().is_some_and(accepts))
        };
        let effective = summarize_language_ranges(lang);
        // Procedural `'en'`-base providers (`tx/cs/cs-lang.js:393`, `cs-mimetypes.js:451`,
        // `cs-ucum.js:189`, inheriting `BaseCSServices.defLang() = 'en'` in `cs-api.js:217`)
        // tag their own base display as `'en'`. When no localized designation exists for the
        // requested non-English language(s) and the coding matches the English default display,
        // `validate.js:1728-1741` emits `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`.
        let procedural_en_base = matches!(
            s,
            crate::procedural::LANG | crate::procedural::MIME | crate::procedural::UCUM
        ) && localized.is_none();
        let valid_default_fallback = !checked.outside
            && vs_display.is_none()
            && f.base_language()
                .or_else(|| {
                    // (an edition's display is in its language too: LOINC, RxNorm ...)
                    (view.has_native_edition(s, version) || procedural_en_base)
                        .then_some(default_language)
                })
                .is_some_and(|base_language| {
                    !matches_language(base_language)
                        && designations().next().is_none()
                        && ((!designation_only
                            && (display.is_some_and(accepts) || f.display().is_some_and(accepts)))
                            || (s == crate::procedural::LANG
                                && english_region_label().as_deref().is_some_and(accepts))
                            || f.designations().iter().any(|d| {
                                d.language().is_none_or(|language| {
                                    crate::indexed::language_matches(language, base_language)
                                }) && d.value().is_some_and(accepts)
                            }))
                });
        if valid_default_fallback {
            let default_display = display.unwrap_or(input).to_owned();
            checked.display_language_note = Some(DisplayLanguageNote {
                text: format!(
                    "There are no valid display names found for the code {s}#{code} for language(s) '{effective}'. The display is '{input}' which is a valid display for the default language"
                ),
                display: input.to_owned(),
                system: s.to_owned(),
                code: code.to_owned(),
                effective_languages: effective.clone(),
                default_display,
            });
        }
        // The provider's default-language designations (including inactive terms since
        // validate.js:1371 checks non-member displays with activeOnly = false) still identify
        // a known code after membership fails. Consult them without accepting names from
        // unrelated languages.
        let known_nonmember_display = checked.outside
            && (f.designations().iter().any(|d| {
                let designation_language = d.language().unwrap_or(default_language);
                crate::indexed::language_matches(designation_language, default_language)
                    && d.value().is_some_and(accepts)
            }) || view
                .status_display_terms(s, ver(version), code)?
                .iter()
                .any(|d| {
                    let designation_language = d.language().unwrap_or(default_language);
                    crate::indexed::language_matches(designation_language, default_language)
                        && d.value().is_some_and(accepts)
                }));
        // A code system resource's choices for requested languages, as FHIRsmith counts and
        // lists them (validate.js checkDisplays, designations.js displayCount/present): its
        // display and designations, each in its own language or the code system's; a display
        // is one with no use, `preferredForLanguage`, `designation-usage#display` or SNOMED
        // CT's preferred term. The choices listed are the displays in the languages, else
        // every display. With no display in the languages but other designations there (with
        // or without requested languages), there is no known display: the designations in the
        // languages are listed (NO_KNOWN_DISPLAY, upstream 66b25c2e).
        let resource_choices: Option<Choices> = (resource_display.is_some() && localized.is_none())
            .then(|| {
                let base = (!untagged_base).then(|| f.base_language().unwrap_or(default_language));
                let base_display = real_base_display;
                let mut all: Vec<(&str, Option<&str>, bool)> = vec![];
                if let Some(v) = base_display {
                    all.push((v, base, true));
                }
                for d in f
                    .designations()
                    .iter()
                    .chain(override_concept.into_iter().flat_map(Fact::designations))
                {
                    let (system, use_code) = (d.use_().and_then(|u| u.system()), d.use_code());
                    // (the copy of the display this server keeps as a designation)
                    if use_code == Some("preferredForLanguage") && d.value() == base_display {
                        continue;
                    }
                    let Some(value) = d.value() else {
                        continue;
                    };
                    let is_display = d.no_use()
                        || (system
                            == Some("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra")
                            && use_code == Some("preferredForLanguage"))
                        || (system
                            == Some("http://terminology.hl7.org/CodeSystem/designation-usage")
                            && use_code == Some("display"))
                        || (system == Some(crate::edition::SCT)
                            && use_code == Some("900000000000548007"));
                    all.push((value, d.language().or(base), is_display));
                }
                if let Some(v) = vs_display {
                    all.push((v, None, true));
                }
                let in_languages = |l: &Option<&str>| l.is_none_or(matches_language);
                let any = all.iter().any(|(_, l, _)| in_languages(l));
                let displays: Vec<_> = all
                    .iter()
                    .filter(|(_, l, d)| *d && in_languages(l))
                    .map(|(v, l, _)| (*v, *l))
                    .collect();
                let no_known = any && displays.is_empty();
                let shown = if no_known {
                    all.iter()
                        .filter(|(_, l, _)| in_languages(l))
                        .map(|(v, l, _)| (*v, *l))
                        .collect()
                } else if displays.is_empty() {
                    all.iter()
                        .filter(|(_, _, d)| *d)
                        .map(|(v, l, _)| (*v, *l))
                        .collect()
                } else {
                    displays
                };
                // (without requested languages only the case of no known display is listed here)
                let listed = any && (no_known || !lang.trim().is_empty());
                (no_known, if listed { shown } else { vec![] })
            })
            .filter(|(_, shown)| !shown.is_empty());
        if !acceptable && !known_nonmember_display && !valid_default_fallback {
            checked.unfixed_display = f.extension_display.as_deref() == Some("placeholder");
            checked.advisory_display = s == crate::procedural::UCUM;
            checked.valid &= checked.unfixed_display
                || f.extension_display.as_deref() == Some("referenced")
                || lenient_display(p)
                || checked.advisory_display;
            checked.no_known_display = resource_choices
                .as_ref()
                .is_some_and(|(no_known, _)| *no_known);
            let mut allowed: Vec<_> = localized.as_ref().map_or_else(Vec::new, |(lang, labels)| {
                labels
                    .iter()
                    .map(|value| (value.as_str(), Some(*lang)))
                    .collect()
            });
            // LOINC exposes its primary display and its typed display names as
            // distinct entries, even when their text happens to be identical. So does
            // FHIRsmith's BCP 47 provider (tx/cs/cs-lang.js designations()).
            // compatibility.displayDesignation `always` (LOINC), BCP-47, and a code system resource
            // list the display and every designation, one that repeats the display too
            // (cs-cs.js designations(), designations.js present()).
            let loinc = view.edition_config(s, version).is_some_and(|c| {
                matches!(
                    c.reading.compatibility.display_designation,
                    crate::edition::reading::DisplayDesignation::Always
                ) || (c.reading.compatibility.display_designation
                    == crate::edition::reading::DisplayDesignation::Universal
                    && !c.snomed_grammar)
            });
            let repeats = loinc || s == crate::procedural::LANG || resource_display.is_some();
            // FHIRsmith lists every SNOMED CT description here, retired ones too, in the
            // edition's display order (tx/cs/cs-snomed.js designations(), where a
            // description is 'active' or 'inactive' but always listed; and
            // tx/library/designations.js present(), which has no status filter).
            let described = if localized.is_none() {
                view.status_display_terms(s, ver(version), code)?
            } else {
                vec![]
            };
            for d in described.iter().filter(eligible) {
                if let Some(value) = d.value() {
                    allowed.push((value, Some(d.language().unwrap_or(default_language))));
                }
            }
            // (a supplement's designation in no language is in both lists designations()
            // reads: one choice)
            let mut seen_designations: Vec<&Designation> = vec![];
            for d in designations().filter(|d| {
                localized.is_none()
                    && (d.no_use()
                        || matches!(
                            d.use_code(),
                            Some("preferredForLanguage" | "preferred" | "900000000000548007")
                        )
                        // (designation-usage#display is a display too: designations.js
                        // isDisplay, upstream 66b25c2e)
                        || (d.use_code() == Some("display")
                            && d.use_().and_then(|u| u.system())
                                == Some("http://terminology.hl7.org/CodeSystem/designation-usage"))
                        // (a use with a role is a display of its system: SNOMED CT's FSN and
                        // synonym, LOINC's names; item_use.role)
                        || d.use_code().is_some_and(|code| {
                            view.edition_config(s, version)
                                .is_some_and(|c| c.use_roles.iter().any(|(u, _)| u == code))
                        }))
            }) {
                // The same name in another language is another choice (FHIRsmith lists
                // every designation: tx/library/designations.js present())
                let language = (!neutral(d)).then(|| d.language().unwrap_or(default_language));
                // (a display designation the provider gives is the display, listed below)
                let display_copy = resource_display.is_some()
                    && d.use_code() == Some("preferredForLanguage")
                    && d.value() == real_base_display;
                let twice = seen_designations.contains(&d);
                seen_designations.push(d);
                if let Some(value) = d.value()
                    && !display_copy
                    && !(twice && !loinc && s != crate::procedural::LANG)
                    && (repeats || !allowed.contains(&(value, language)))
                {
                    allowed.push((value, language));
                }
            }
            if loinc
                && !matches_language(default_language)
                && let Some(primary) = display
                && let Some(index) = allowed.iter().position(|(value, _)| *value == primary)
            {
                allowed[..=index].rotate_right(1);
            }
            let has_untagged_base_display = untagged_base && real_base_display.is_some();
            // When a native edition (e.g. LOINC PartName in cs-CZ) has no display-role
            // designations for the requested language(s) (`displayCount(..., true) == 0`), but
            // does have non-display designations matching those language(s)
            // (`displayCount(..., false) > 0`), FHIRsmith emits `NO_KNOWN_DISPLAY` listing
            // those designations rather than `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR`
            // (`tx/workers/validate.js:1706-1721`, `validate.js:1379-1385`).
            let mut edition_no_known: Vec<(&str, Option<&str>)> = vec![];
            if allowed.is_empty()
                && resource_choices.is_none()
                && localized.is_none()
                && !has_untagged_base_display
                && vs_display.is_none()
                && !matches_language(default_language)
            {
                let mut seen_non_display: Vec<&Designation> = vec![];
                for d in designations() {
                    let language = (!neutral(d)).then(|| d.language().unwrap_or(default_language));
                    let twice = seen_non_display.contains(&d);
                    seen_non_display.push(d);
                    if let Some(value) = d.value()
                        && !(twice && !loinc && s != crate::procedural::LANG)
                        && (repeats || !edition_no_known.contains(&(value, language)))
                    {
                        edition_no_known.push((value, language));
                    }
                }
            }
            checked.display_unavailable = allowed.is_empty()
                && edition_no_known.is_empty()
                && !has_untagged_base_display
                && vs_display.is_none()
                && (!matches_language(default_language)
                    || (resource_display.is_some() && real_base_display.is_none()))
                && display.is_some();
            let chosen = resource_choices.is_some() || !edition_no_known.is_empty();
            if let Some((_, shown)) = &resource_choices {
                allowed = shown.clone();
                checked.display_unavailable = false;
            } else if !edition_no_known.is_empty() {
                allowed = edition_no_known;
                checked.no_known_display = true;
                checked.display_unavailable = false;
            }
            // A code system resource lists its own display when it is in a requested language
            // (or in none), whichever designation is shown (designations.js present()).
            let listed = if resource_display.is_some() {
                (untagged_base || matches_language(default_language) || allowed.is_empty())
                    .then_some(real_base_display)
                    .flatten()
            } else if vs_display.is_some() {
                matches_language(default_language)
                    .then(|| f.display())
                    .flatten()
            } else {
                display
            };
            if let Some(d) = listed
                && !chosen
                && (resource_display.is_some()
                    || !allowed.iter().any(|(_, language)| language.is_none())
                    || matches_language(default_language))
                && (resource_display.is_some() || !allowed.iter().any(|(s, _)| *s == d))
            {
                allowed.insert(0, (d, (!untagged_base).then_some(default_language)))
            }
            // The matching include contributes its own display after the
            // provider's choices, including when the provider is a resource.
            if !chosen
                && let Some(vsd) = vs_display
                && !allowed.contains(&(vsd, None))
            {
                allowed.push((vsd, None));
            }
            checked.display_whitespace = is_whitespace_only_display_mismatch(input, &allowed);
            // A retired display is one of the concept's inactive descriptions in a requested
            // language, when no active one there has the text (designations.js hasDisplay with
            // the working languages, then with active only: INACTIVE_DISPLAY_FOUND)
            let sct_terms = if described.is_empty() {
                view.status_display_terms(s, ver(version), code)?
            } else {
                described.clone()
            };
            let same_text = |d: &Designation| {
                d.value().is_some_and(|v| v.eq_ignore_ascii_case(input))
                    && matches_language(d.language().unwrap_or(default_language))
            };
            checked.retired_display = if sct_terms.is_empty() {
                view.retired_status_term(s, ver(version), code, input)?
            } else {
                sct_terms
                    .iter()
                    .any(|d| same_text(d) && d.status() == Some("inactive"))
                    && !sct_terms
                        .iter()
                        .any(|d| same_text(d) && d.status() != Some("inactive"))
            };
            // The retired-display message names current displays only
            // (tx/library/designations.js allowedDisplays()).
            let retired_names = if checked.retired_display && !sct_terms.is_empty() {
                // (every active description, in any language, once: allowedDisplays with no
                // languages)
                let mut current: Vec<&str> = vec![];
                for term in sct_terms
                    .iter()
                    .filter(|d| d.status() != Some("inactive"))
                    .filter_map(|d| d.value())
                {
                    if !current.contains(&term) {
                        current.push(term);
                    }
                }
                current.join(",")
            } else if checked.retired_display {
                let mut current = vec![];
                for (term, _) in &allowed {
                    let retired = described.iter().any(|d| d.value() == Some(*term))
                        && described
                            .iter()
                            .filter(|d| d.value() == Some(*term))
                            .all(|d| d.status() == Some("inactive"));
                    if !retired && !current.contains(term) {
                        current.push(*term);
                    }
                }
                current.join(",")
            } else {
                String::new()
            };
            let (n, first, last, label) = format_display_choices(&allowed, code);
            let message = if checked.retired_display {
                format!(
                    "'{input}' is no longer considered a correct display for code '{code}' (status = inactive). The correct display is one of {retired_names}"
                )
            } else if checked.unfixed_display {
                format!(
                    "The display name '{input}' is not a known display name for {s}#{code}. Known display is {label} (for the language(s) '{effective}'). Use a supplement to define displays for user assigned codes"
                )
            } else if checked.no_known_display {
                let label = match n {
                    0 | 1 => format!("the designation {last}"),
                    n => format!("{n} designations: {first} or {last}"),
                };
                format!(
                    "Wrong Display Name '{input}' for {s}#{code}. There is no known display for this code (for the language(s) '{effective}'), only {label}"
                )
            } else if checked.display_unavailable {
                if checked.outside {
                    format!(
                        "Cannot validate display '{input}' for {s}#{code} in language {effective}: No displays are known"
                    )
                } else {
                    let default = display.unwrap_or(code);
                    format!(
                        "Wrong Display Name '{input}' for {s}#{code}. There are no valid display names found for language(s) '{effective}'. Default display is '{default}'"
                    )
                }
            } else {
                let description = if checked.display_whitespace {
                    "Wrong whitespace in Display Name"
                } else {
                    "Wrong Display Name"
                };
                format!(
                    "{description} '{input}' for {s}#{code}. Valid display is {label} (for the language(s) '{effective}')"
                )
            };
            if checked.outside && checked.retired_display {
                // Non-member fallback display check uses activeOnly=false (validate.js:1371):
                // an inactive designation is still a known designation, so no INACTIVE_DISPLAY_FOUND
                // error is emitted when the code is not in the ValueSet.
                checked.retired_display = false;
            } else if checked.outside
                || checked
                    .issue
                    .as_ref()
                    .is_some_and(|(_, kind, _)| *kind == "business-rule")
            {
                checked.display_issue = Some(message);
            } else {
                checked.issue = Some((message, "invalid", "display"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_language_ranges_sorts_by_quality_and_drops_wildcards() {
        assert_eq!(summarize_language_ranges(""), "--");
        assert_eq!(summarize_language_ranges("  "), "--");
        assert_eq!(
            summarize_language_ranges("fr;q=0.4, de;q=0.9, *"),
            "de; q=0.9, fr; q=0.4"
        );
        assert_eq!(summarize_language_ranges("en, de;q=0.5"), "en, de; q=0.5");
    }

    #[test]
    fn whitespace_mismatch_detects_collapsed_case_insensitive_match() {
        let allowed = [("Blood   pressure", Some("en")), ("Heart rate", Some("en"))];
        assert!(is_whitespace_only_display_mismatch(
            "blood pressure",
            &allowed
        ));
        assert!(is_whitespace_only_display_mismatch(
            "  Blood\tPressure  ",
            &allowed
        ));
        assert!(!is_whitespace_only_display_mismatch(
            "Body weight",
            &allowed
        ));
    }

    #[test]
    fn format_display_choices_handles_zero_one_and_many_choices() {
        assert_eq!(
            format_display_choices(&[], "123"),
            (0, String::new(), "'123'".into(), "'123'".into())
        );
        assert_eq!(
            format_display_choices(&[("Male", Some("en"))], "M"),
            (1, String::new(), "'Male' (en)".into(), "'Male' (en)".into())
        );
        assert_eq!(
            format_display_choices(&[("A", Some("en")), ("B", None), ("C", Some("fr"))], "x"),
            (
                3,
                "'A' (en), 'B'".into(),
                "'C' (fr)".into(),
                "one of 3 choices: 'A' (en), 'B' or 'C' (fr)".into()
            )
        );
    }
}
