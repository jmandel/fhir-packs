//! Terminology operation messages in the request's language, as FHIRsmith gives them.
//!
//! FHIRsmith renders its messages from its bundles (translations/Messages*.properties,
//! library/i18nsupport.js) in the request's HTTP languages: the `__Accept-Language` parameter
//! (from the Accept-Language header), else `__Content-Language` (tx/params.js readParams).
//! This server writes its messages in English with the message id beside them; a result or
//! error is put into the asked language afterwards: the English text is read back against the
//! id's English template for its parameters, which then fill the template of the first language
//! that has one (by quality, the whole tag then its language, English last). A text that does
//! not read as its template is left as it is.
//!
//! The templates are those of `data/fhirsmith-messages.json` (tools/import_fhirsmith_messages.py:
//! the message ids this server names).
use super::answer::Params;
use super::wire::{arg, field, list};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// message id -> language -> template
type Bundles = HashMap<String, HashMap<String, String>>;

fn bundles() -> &'static Bundles {
    static BUNDLES: OnceLock<Bundles> = OnceLock::new();
    BUNDLES.get_or_init(|| {
        serde_json::from_str(include_str!("data/fhirsmith-messages.json"))
            .expect("fhirsmith-messages.json is a map of message ids to templates")
    })
}

fn non_english_bundle_languages() -> &'static HashSet<&'static str> {
    static LANGS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    LANGS.get_or_init(|| {
        bundles()
            .values()
            .flat_map(|t| t.keys().map(String::as_str))
            .filter(|tag| *tag != "en")
            .collect()
    })
}

/// A language of the request: the tag as written and its language subtag.
struct Language {
    code: String,
    language: String,
}

/// The entries of an Accept-Language value in FHIRsmith's order (library/languages.js
/// fromAcceptLanguage): split at commas, the quality after `;` (`q=`, parseFloat, 1 when it is
/// no number), sorted by quality only (a quality of 0 still counts), case kept.
pub(super) fn accept_language(header: &str) -> Vec<(String, f64)> {
    let mut parsed: Vec<(String, f64)> = header
        .split(',')
        .map(|entry| {
            let mut parts = entry.trim().split(';');
            let code = parts.next().unwrap_or_default().trim().to_owned();
            let quality = parts
                .next()
                .map(|q| {
                    q.split('=')
                        .nth(1)
                        .and_then(crate::indexed::js_parse_float)
                        .unwrap_or(1.0)
                })
                .unwrap_or(1.0);
            (code, quality)
        })
        .collect();
    parsed.sort_by(|a, b| b.1.total_cmp(&a.1));
    parsed
}

/// A display language as an expansion echoes it (languages.js asParameter): the languages in
/// their order, `;q=` where the quality is not 1, no spaces. An empty string falls back to
/// `Language.fromSystemDefault()` -> `en-US` (library/i18n/languages.js `fromAcceptLanguage`).
pub(super) fn as_parameter(header: &str) -> String {
    if header.is_empty() {
        return "en-US".to_owned();
    }
    accept_language(header)
        .into_iter()
        .map(|(code, q)| {
            if q == 1.0 {
                code
            } else {
                format!("{code};q={q}")
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn languages(header: &str) -> Vec<Language> {
    accept_language(header)
        .into_iter()
        .map(|(code, _)| {
            let language = code.split('-').next().unwrap_or_default().to_owned();
            Language { code, language }
        })
        .collect()
}

/// The template for `id` in the first of `langs` that has it (i18nsupport.js _findMessage)
fn find<'a>(templates: &'a HashMap<String, String>, langs: &[Language]) -> Option<&'a str> {
    langs
        .iter()
        .find_map(|l| {
            templates.get(&l.code).or_else(|| {
                (!l.language.is_empty() && l.language != l.code)
                    .then(|| templates.get(&l.language))
                    .flatten()
            })
        })
        .or_else(|| templates.get("en"))
        .map(String::as_str)
}

enum Part {
    Text(String),
    Param(usize),
}

/// A template's literal text and `{n}` places; a literal `''` reads as one quote, as it
/// shows after rendering.
fn parts(template: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let close = rest[open..].find('}').map(|c| open + c);
        let index = close.and_then(|c| {
            let n = &rest[open + 1..c];
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then(|| n.parse::<usize>().ok())
                .flatten()
        });
        match (close, index) {
            (Some(close), Some(index)) => {
                text.push_str(&rest[..open]);
                out.push(Part::Text(std::mem::take(&mut text).replace("''", "'")));
                out.push(Part::Param(index));
                rest = &rest[close + 1..];
            }
            _ => {
                text.push_str(&rest[..=open]);
                rest = &rest[open + 1..];
            }
        }
    }
    text.push_str(rest);
    out.push(Part::Text(text.replace("''", "'")));
    out
}

/// The parameters that make `template` read as `text` (shortest first for each place, a place
/// used twice the same both times), or None.
fn read(template: &str, text: &str) -> Option<Vec<Option<String>>> {
    const MAX_STEPS: usize = 4096;
    let parsed = parts(template);
    let mut seen_params = std::collections::HashSet::new();
    let has_repeated = parsed.iter().any(|p| match p {
        Part::Param(i) => !seen_params.insert(*i),
        Part::Text(_) => false,
    });

    struct Ctx<'a> {
        params: Vec<Option<&'a str>>,
        has_repeated: bool,
        failed: std::collections::HashSet<(usize, usize)>,
        steps: usize,
    }

    fn try_end<'a>(
        parts: &[Part],
        text: &'a str,
        ctx: &mut Ctx<'a>,
        i: usize,
        part_idx: usize,
        offset: usize,
        rel_end: usize,
    ) -> bool {
        ctx.params[i] = Some(&text[offset..offset + rel_end]);
        if go(parts, text, ctx, part_idx + 1, offset + rel_end) {
            return true;
        }
        ctx.params[i] = None;
        false
    }

    fn go<'a>(
        parts: &[Part],
        text: &'a str,
        ctx: &mut Ctx<'a>,
        part_idx: usize,
        offset: usize,
    ) -> bool {
        if ctx.steps >= MAX_STEPS {
            return false;
        }
        ctx.steps += 1;
        if !ctx.has_repeated && ctx.failed.contains(&(part_idx, offset)) {
            return false;
        }
        let Some(part) = parts.get(part_idx) else {
            return offset == text.len();
        };
        let rest_text = &text[offset..];
        let matched = match part {
            Part::Text(t) => rest_text
                .strip_prefix(t.as_str())
                .is_some_and(|_| go(parts, text, ctx, part_idx + 1, offset + t.len())),
            Part::Param(i) => {
                let i = *i;
                if ctx.params.len() <= i {
                    ctx.params.resize(i + 1, None);
                }
                let fixed = ctx.params[i];
                if let Some(expected) = fixed {
                    rest_text.strip_prefix(expected).is_some_and(|_| {
                        go(parts, text, ctx, part_idx + 1, offset + expected.len())
                    })
                } else {
                    match parts.get(part_idx + 1) {
                        None => try_end(parts, text, ctx, i, part_idx, offset, rest_text.len()),
                        Some(Part::Text(lit)) if lit.is_empty() && part_idx + 2 == parts.len() => {
                            try_end(parts, text, ctx, i, part_idx, offset, rest_text.len())
                        }
                        Some(Part::Text(lit)) if !lit.is_empty() => {
                            let mut ok = false;
                            for (rel_end, _) in rest_text.match_indices(lit.as_str()) {
                                if try_end(parts, text, ctx, i, part_idx, offset, rel_end) {
                                    ok = true;
                                    break;
                                }
                                if ctx.steps >= MAX_STEPS {
                                    break;
                                }
                            }
                            ok
                        }
                        _ => {
                            let mut ok = false;
                            for rel_end in rest_text
                                .char_indices()
                                .map(|(at, _)| at)
                                .chain(std::iter::once(rest_text.len()))
                            {
                                if try_end(parts, text, ctx, i, part_idx, offset, rel_end) {
                                    ok = true;
                                    break;
                                }
                                if ctx.steps >= MAX_STEPS {
                                    break;
                                }
                            }
                            ok
                        }
                    }
                }
            }
        };
        if !matched && !ctx.has_repeated {
            ctx.failed.insert((part_idx, offset));
        }
        matched
    }

    let mut ctx = Ctx {
        params: Vec::new(),
        has_repeated,
        failed: std::collections::HashSet::new(),
        steps: 0,
    };
    go(&parsed, text, &mut ctx, 0, 0).then(|| {
        ctx.params
            .into_iter()
            .map(|p| p.map(str::to_owned))
            .collect()
    })
}

/// i18nsupport.js _substituteParameters, then `''` -> `'`
fn render(template: &str, params: &[Option<String>]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let close = rest[open..].find('}').map(|c| open + c);
        let value = close.and_then(|c| {
            let n = &rest[open + 1..c];
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then(|| n.parse::<usize>().ok())
                .flatten()
                .and_then(|i| params.get(i).cloned().flatten())
        });
        match (close, value) {
            (Some(close), Some(value)) => {
                out.push_str(&rest[..open]);
                out.push_str(&value);
                rest = &rest[close + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = &rest[open + 1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("''", "'")
}

/// `english`, the message `id` rendered in English, in the first of `langs` that has the
/// message. An id named without its plural form is read as either form (translatePlural:
/// the form's template in any language before the plain id's); where both read, the one with
/// more literal text (`... one of {0} choices: {3}` over `... is {3}`).
fn localise(
    langs: &[Language],
    id: &str,
    english: &str,
    default_displays: &[(String, String)],
) -> Option<String> {
    let all = bundles();
    let mut names: Vec<(String, bool)> = if all.contains_key(id) {
        vec![(id.to_owned(), false)]
    } else {
        vec![(format!("{id}_one"), true), (format!("{id}_other"), true)]
    };
    // FHIRsmith renders these pairs with a specialised template while tagging the issue with
    // the base message id (tx/workers/validate.js: Unknown_Code_in_VersionSCT,
    // INACTIVE_CONCEPT_FOUND_ADD). Trying the specialised template alongside the base one lets
    // the longer-literal match pick it automatically when its text shape matches.
    match id {
        "INACTIVE_CONCEPT_FOUND" => names.push(("INACTIVE_CONCEPT_FOUND_ADD".to_owned(), false)),
        "Unknown_Code_in_Version" => names.push(("Unknown_Code_in_Version_SCT".to_owned(), false)),
        _ => {}
    }
    // (literal length, the form's templates, whether a plural form, the parameters read)
    type Reading<'a> = (
        usize,
        &'a HashMap<String, String>,
        bool,
        Vec<Option<String>>,
    );
    let mut best: Option<Reading> = None;
    for (name, plural) in names {
        let Some(templates) = all.get(&name) else {
            continue;
        };
        let Some(en) = templates.get("en") else {
            continue;
        };
        let en = if plural { en.as_str() } else { en.trim() };
        let Some(params) = read(en, english) else {
            continue;
        };
        let literal: usize = parts(en)
            .iter()
            .map(|p| match p {
                Part::Text(t) => t.len(),
                Part::Param(_) => 0,
            })
            .sum();
        if best.as_ref().is_none_or(|b| literal > b.0) {
            best = Some((literal, templates, plural, params));
        }
    }
    let (_, templates, plural, mut params) = best?;
    // In FHIRsmith (tx/workers/validate.js), NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK receives
    // 5 arguments: [c.display, c.system, c.code, langSummary, ds]. The English template uses
    // {0} (c.display), whereas nl/ar/pt/tl use {4} (ds, the default language's preferred display).
    if id == "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK" {
        let ds = default_displays
            .iter()
            .find(|(text, _)| text == english)
            .map(|(_, d)| d.clone())
            .or_else(|| params.first().cloned().flatten());
        if params.len() < 5 {
            params.resize(5, None);
        }
        params[4] = ds;
    }
    let target = find(templates, langs)?;
    let target = if plural { target } else { target.trim() };
    Some(render(target, &params))
}

/// Whether the message table holds `id` (an English template: i18nsupport.js `englishMessage(id)`
/// is not the id itself).
pub(crate) fn has_message(id: &str) -> bool {
    bundles().get(id).is_some_and(|t| t.contains_key("en"))
}

/// The message `id` with `params` filling `{0}`, `{1}`, ... in the first of the HTTP languages
/// (`http_languages`, an Accept-Language value) that has it, English otherwise
/// (i18nsupport.js `translate(id, langs, params)`). None: the table has no such message.
pub(crate) fn translate(http_languages: Option<&str>, id: &str, params: &[&str]) -> Option<String> {
    let templates = bundles().get(id)?;
    let langs = http_languages.map(languages).unwrap_or_default();
    let target = find(templates, &langs)?;
    let params: Vec<Option<String>> = params.iter().map(|p| Some((*p).to_owned())).collect();
    Some(render(target.trim(), &params))
}

/// The messages whose English template reads as `text` with every place filled by one of
/// `names` written in braces (`{code}`): each as (id, the names in place order `{0}`, `{1}`,
/// ...). A message with no place, or with a place left unfilled, does not count.
pub(crate) fn messages_reading(text: &str, names: &[&str]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = bundles()
        .iter()
        .filter_map(|(id, templates)| {
            let en = templates.get("en")?;
            let params = read(en, text)?;
            let named: Option<Vec<String>> = params
                .iter()
                .map(|p| {
                    let p = p.as_deref()?;
                    let name = p.strip_prefix('{')?.strip_suffix('}')?;
                    names.contains(&name).then(|| name.to_owned())
                })
                .collect();
            let named = named.filter(|n| !n.is_empty())?;
            let refs: Vec<String> = named.iter().map(|n| format!("{{{n}}}")).collect();
            let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
            (translate(None, id, &refs).as_deref() == Some(text)).then(|| (id.clone(), named))
        })
        .collect();
    out.sort();
    out
}

/// JavaScript's default sort order (UTF-16 code units)
fn js_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn requested_languages(params: &Value) -> Option<Vec<Language>> {
    let header = arg(params, "__Accept-Language")
        .or_else(|| arg(params, "__Content-Language"))
        .and_then(Value::as_str)?;
    let langs = languages(header);
    // nothing to do where no language has a bundle other than English's
    let known = non_english_bundle_languages();
    let any = langs
        .iter()
        .any(|l| known.contains(l.code.as_str()) || known.contains(l.language.as_str()));
    any.then_some(langs)
}

/// Localises an English message for `id` according to an HTTP `Accept-Language` header,
/// matching FHIRsmith's `requestMessage(req.get('Accept-Language'), messageId, params)`.
/// Returns `None` when no non-English translation applies or the template does not match.
pub(crate) fn localise_header(accept_language: &str, id: &str, english: &str) -> Option<String> {
    let langs = languages(accept_language);
    let known = non_english_bundle_languages();
    if !langs
        .iter()
        .any(|l| known.contains(l.code.as_str()) || known.contains(l.language.as_str()))
    {
        return None;
    }
    localise(&langs, id, english, &[])
}

/// Puts an operation error's message (and any attached issues) into the request's language,
/// matching FHIRsmith's `i18n.translate(..., HTTPLanguages, ...)` on thrown `Issue` errors.
pub(super) fn localise_error(err: &mut crate::TxError, params: &Value) {
    let Some(langs) = requested_languages(params) else {
        return;
    };
    if let Some(id) = err.message_id()
        && let Some(local) = localise(&langs, id, &err.message, &[])
        && local != err.message
    {
        err.message = local;
    }
    if let Some(issues) = err.extra_issues_mut() {
        for issue in issues {
            let id = list(issue, "extension")
                .iter()
                .find(|e| {
                    field(e, "url")
                        == Some(
                            "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                        )
                })
                .and_then(|e| field(e, "valueString"))
                .map(str::to_owned);
            if let (Some(id), Some(text)) = (id, issue["details"]["text"].as_str())
                && let Some(local) = localise(&langs, &id, text, &[])
                && local != text
            {
                issue["details"]["text"] = local.into();
            }
        }
    }
}

/// Directly renders a localized message from `(id, args)` without round-trip English
/// template parsing. Returns `None` when no non-English translation applies or `id` is
/// not present as a non-plural template in the bundle.
pub(super) fn localise_with_args(
    params: &Value,
    id: &str,
    args: &[Option<String>],
) -> Option<String> {
    let langs = requested_languages(params)?;
    let templates = bundles().get(id)?;
    let target = find(templates, &langs)?;
    Some(render(target.trim(), args))
}

/// Localizes an English message text for `id` in the request's language, returning `None`
/// when no non-English translation applies or the template does not match.
pub(super) fn localise_text(
    params: &Value,
    id: &str,
    english: &str,
    default_displays: &[(String, String)],
) -> Option<String> {
    let langs = requested_languages(params)?;
    localise(&langs, id, english, default_displays)
}

/// Localizes pre-rendered `OperationOutcome.issue` JSON values in place (e.g. request-level
/// supplement warnings attached after typed diagnostic localization).
pub(super) fn localise_issues(issues: &mut [Value], params: &Value) {
    let Some(langs) = requested_languages(params) else {
        return;
    };
    for issue in issues {
        let id = list(issue, "extension")
            .iter()
            .find(|e| {
                field(e, "url")
                    == Some("http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id")
            })
            .and_then(|e| field(e, "valueString"))
            .map(str::to_owned);
        if let (Some(id), Some(text)) = (id, issue["details"]["text"].as_str())
            && let Some(local) = localise(&langs, &id, text, &[])
            && local != text
        {
            issue["details"]["text"] = local.into();
        }
    }
}

/// Puts a validation result's issue texts and its `message` into the request's language. The
/// issues with an id of `english_only` stay in English. The message is the error texts joined
/// with `; `; where they were in sorted order (checkCodeableConcept sorts them) the
/// translations are sorted again.
pub(super) fn localise_result(
    result: &mut Params,
    params: &Value,
    english_only: &[&str],
    default_displays: &[(String, String)],
) {
    let Some(langs) = requested_languages(params) else {
        return;
    };
    let parameters = &mut result.parameter;
    let mut done: Vec<(String, String)> = Vec::new();
    for p in parameters.iter_mut().filter(|p| p.name == "issues") {
        let Some(issues) = p.resource_mut().and_then(|r| r["issue"].as_array_mut()) else {
            continue;
        };
        for issue in issues {
            let id = list(issue, "extension")
                .iter()
                .find(|e| {
                    field(e, "url")
                        == Some(
                            "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                        )
                })
                .and_then(|e| field(e, "valueString"))
                .map(str::to_owned);
            let (Some(id), Some(text)) = (id, issue["details"]["text"].as_str()) else {
                continue;
            };
            if english_only.contains(&id.as_str()) {
                continue;
            }
            if let Some(local) = localise(&langs, &id, text, default_displays)
                && local != text
            {
                done.push((text.to_owned(), local.clone()));
                issue["details"]["text"] = local.into();
            }
        }
    }
    if done.is_empty() {
        return;
    }
    for p in parameters.iter_mut().filter(|p| p.name == "message") {
        let Some(message) = p
            .typed()
            .filter(|(kind, _)| *kind == "valueString")
            .and_then(|(_, value)| value.as_str())
        else {
            continue;
        };
        let segments: Vec<&str> = message.split("; ").collect();
        let local = if done.iter().all(|(e, _)| segments.contains(&e.as_str())) {
            // the message is whole texts: translate each, and keep the order they were in
            let sorted = segments.windows(2).all(|w| js_order(w[0], w[1]).is_le());
            let mut out: Vec<String> = segments
                .iter()
                .map(|s| {
                    done.iter()
                        .find(|(e, _)| e == s)
                        .map_or_else(|| (*s).to_owned(), |(_, l)| l.clone())
                })
                .collect();
            if sorted {
                out.sort_by(|a, b| js_order(a, b));
            }
            out.join("; ")
        } else {
            let mut done = done.clone();
            done.sort_by_key(|d| std::cmp::Reverse(d.0.len()));
            let mut message = message.to_owned();
            for (english, local) in &done {
                message = message.replace(english.as_str(), local);
            }
            message
        };
        p.set_value(local.into());
    }
}

#[cfg(test)]
mod tests {
    use super::super::answer::{Param, Res};
    use super::*;

    fn langs(h: &str) -> Vec<Language> {
        languages(h)
    }

    #[test]
    fn a_template_reads_back_its_parameters() {
        let p = read(
            "Unknown code ''{0}'' in the CodeSystem ''{1}'' version ''{2}''",
            "Unknown code 'nope' in the CodeSystem 'http://x' version '1'",
        )
        .unwrap();
        assert_eq!(
            p,
            vec![
                Some("nope".into()),
                Some("http://x".into()),
                Some("1".into())
            ]
        );
        assert!(read("Unknown code ''{0}''", "Something else").is_none());
        // a place used twice must read the same both times
        assert!(read("{0} and {0}", "a and b").is_none());
        assert_eq!(
            read("{0} and {0}", "a and a").unwrap(),
            vec![Some("a".into())]
        );
    }

    #[test]
    fn display_languages_are_echoed_in_their_order() {
        assert_eq!(as_parameter("fr;q=0.4,de;q=0.9"), "de;q=0.9,fr;q=0.4");
        assert_eq!(as_parameter("de, fr;q=0.5"), "de,fr;q=0.5");
        assert_eq!(as_parameter("de;q=1.0,nl;q=0.80x"), "de,nl;q=0.8");
        assert_eq!(as_parameter("nl;q=x"), "nl");
        assert_eq!(crate::indexed::js_parse_float(" .5e1z"), Some(5.0));
        assert_eq!(crate::indexed::js_parse_float("abc"), None);
    }

    #[test]
    fn rendering_collapses_doubled_quotes_after_substitution() {
        // Messages_de.properties Display_Name_for__should_be_one_of__instead_of_one: {3} is
        // the quoted display list, so the quotes double up as they do in FHIRsmith
        assert_eq!(
            render(
                "sollte einer von ''{3}'' anstelle von ''{4}'' sein.",
                &[
                    None,
                    None,
                    None,
                    Some("'Female'".into()),
                    Some("Weiblich".into())
                ]
            ),
            "sollte einer von ''Female'' anstelle von 'Weiblich' sein."
        );
    }

    #[test]
    fn languages_go_by_quality_then_whole_tag_then_language() {
        let templates: HashMap<String, String> = [("en", "E"), ("de", "D"), ("nl", "N")]
            .into_iter()
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .collect();
        assert_eq!(find(&templates, &langs("de")), Some("D"));
        assert_eq!(find(&templates, &langs("de-CH,en;q=0.5")), Some("D"));
        assert_eq!(find(&templates, &langs("fr;q=0.9, nl;q=0.8")), Some("N"));
        assert_eq!(find(&templates, &langs("fr;q=0.2, nl;q=0.8")), Some("N"));
        // a quality of 0 still counts; case is kept (no bundle `DE`)
        assert_eq!(find(&templates, &langs("de;q=0")), Some("D"));
        assert_eq!(find(&templates, &langs("DE")), Some("E"));
        assert_eq!(find(&templates, &langs("*")), Some("E"));
    }

    #[test]
    fn a_validation_result_is_put_into_the_language_asked() {
        let english = "Unknown code 'nope' in the CodeSystem 'http://hl7.org/fhir/administrative-gender' version '4.0.1'";
        let outcome = serde_json::json!({"resourceType":"OperationOutcome","issue":[{"severity":"error","code":"code-invalid",
              "details":{"text":english},
              "extension":[{"url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id","valueString":"Unknown_Code_in_Version"}]}]});
        let mut result = Params::new(vec![
            Param::value("result", "valueBoolean", false),
            Param::value("message", "valueString", format!("{english}; other")),
            Param::resource("issues", Res::Json(std::borrow::Cow::Owned(outcome))),
        ]);
        let params = serde_json::json!({"resourceType":"Parameters","parameter":[{"name":"__Accept-Language","valueCode":"de"}]});
        localise_result(&mut result, &params, &[], &[]);
        let result: Value = serde_json::from_str(result.text().get()).unwrap();
        let german =
            "Unbekannter Code nope in http://hl7.org/fhir/administrative-gender Version 4.0.1";
        // (sorted again: "Unbekannter" before "other")
        assert_eq!(
            result["parameter"][1]["valueString"],
            format!("{german}; other")
        );
        assert_eq!(
            result["parameter"][2]["resource"]["issue"][0]["details"]["text"],
            german
        );
    }

    #[test]
    fn no_valid_display_none_for_lang_ok_substitutes_param_4_in_dutch() {
        let english = "There are no valid display names found for the code http://snomed.info/sct#1179527004 for language(s) 'nl'. The display is 'Lidocaine synonym' which is a valid display for the default language";
        let default_display = "Lidocaine preferred default";
        let outcome = serde_json::json!({"resourceType":"OperationOutcome","issue":[{"severity":"information","code":"invalid",
              "details":{"text":english},
              "extension":[{"url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id","valueString":"NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK"}]}]});
        let mut result = Params::new(vec![
            Param::value("result", "valueBoolean", true),
            Param::value("message", "valueString", english),
            Param::resource("issues", Res::Json(std::borrow::Cow::Owned(outcome))),
        ]);
        let params = serde_json::json!({"resourceType":"Parameters","parameter":[{"name":"__Accept-Language","valueCode":"nl-NL, nl;q=0.9"}]});
        localise_result(
            &mut result,
            &params,
            &[],
            &[(english.to_owned(), default_display.to_owned())],
        );
        let result: Value = serde_json::from_str(result.text().get()).unwrap();
        let expected = format!(
            "Er zijn geen geldige weergavenamen gevonden voor de code http://snomed.info/sct#1179527004 voor taal/talen 'nl'. De weergavenaam '{default_display}' is de standaard weergavenaam"
        );
        assert_eq!(result["parameter"][1]["valueString"], expected);
        assert_eq!(
            result["parameter"][2]["resource"]["issue"][0]["details"]["text"],
            expected
        );
        assert!(!expected.contains("{4}"));
    }
}
